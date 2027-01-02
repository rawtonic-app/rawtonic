//! Library thumbnails: cache, generation workers and queue.
//! Part of `file_management`, split by concern (ADR 0009).
use super::enqueue_metadata;
use super::is_cloud_placeholder;
use super::parse_virtual_path;
use super::read_file_mapped;
use super::tile_folders::{self, TileFolders};
use super::tile_tickets::TileWatch;
use crate::AppSettings;
use crate::formats::is_raw_file;
use crate::gpu_processing;
use crate::image_loader;
use crate::image_processing::Crop;
use crate::image_processing::GpuContext;
use crate::image_processing::ImageMetadata;
use crate::image_processing::apply_coarse_rotation;
use crate::image_processing::apply_cpu_default_raw_processing;
use crate::image_processing::apply_crop;
use crate::image_processing::apply_flip;
use crate::image_processing::apply_geometry_warp;
use crate::image_processing::apply_rotation;
use crate::image_processing::get_all_adjustments_from_json;
use crate::mask_generation::ParametricMaskSource;
use crate::mask_generation::prepare_parametric_mask_source;
use crate::mask_generation::{MaskBitmap, MaskDefinition};
use crate::state::develop::DevelopSession;
use crate::state::lock::lock_recover;
use crate::state::thumbnails::{ThumbnailJob, ThumbnailQueue, ThumbnailState, ThumbnailWork};
use anyhow::Result;
use image::DynamicImage;
use image::GenericImageView;
use image::codecs::jpeg::JpegEncoder;
use rawtonic_catalog::layout::LibraryLayout;
use rawtonic_recipe::effects;
use rawtonic_recipe::geometry;
use rawtonic_recipe::lens;
use rawtonic_recipe::masks;
use rawtonic_recipe::tone;
use std::borrow::Cow;
use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::io::Cursor;
use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, LazyLock, Mutex};
use tauri::AppHandle;
use tauri::{Emitter, Manager};

pub(crate) fn resolve_thumbnail_cache_dir(
    app_handle: &AppHandle,
) -> std::result::Result<PathBuf, String> {
    let cache_dir = app_handle
        .path()
        .app_cache_dir()
        .map_err(|e| e.to_string())?;
    let thumb_cache_dir = cache_dir.join("thumbnails");
    if !thumb_cache_dir.exists() {
        fs::create_dir_all(&thumb_cache_dir).map_err(|e| e.to_string())?;
    }
    Ok(thumb_cache_dir)
}

pub(crate) fn emit_thumbnail_cache_setup_error(app_handle: &AppHandle, path: &str, reason: &str) {
    let _ = app_handle.emit(
        "thumbnail-generation-error",
        serde_json::json!({ "path": path, "reason": reason }),
    );
}

/// Runs `f` as one tile job: each sidecar file and each library recipe is
/// read once for the lookup, the proxy checks and the render of the tile
/// (`with_own_sidecars_kept`, `with_own_recipes_kept`), never from another
/// tile this thread is in the middle of. The library itself is opened
/// once for a lookup batch (`with_libraries_kept`); a render does not hold
/// it, so a long decode never blocks a session move's exclusive probe.
fn with_tile_job<R>(f: impl FnOnce() -> R) -> R {
    crate::session_bridge::with_own_recipes_kept(|| {
        rawtonic_export::sidecars::with_own_sidecars_kept(f)
    })
}

/// The editor state for `source`'s thumbnail: its sidecar file, or for an
/// offline photograph (its file and maybe its sidecar are gone) the
/// library's.
/// Lens parameters saved while the photo could not be read are resolved here
/// once it can be, and Lightroom items imported before their photo's
/// orientation was recorded get it, so the render and its persistent cache
/// key both change.
fn thumbnail_metadata(source: &Path, sidecar: &Path) -> Option<ImageMetadata> {
    // The library's recipe first, as Develop and export read it
    // (`load_sidecar`): a sidecar write that was refused (read-only folder,
    // denied ACL) leaves the file missing or older than the edit (G53).
    let from_library: Option<ImageMetadata> = crate::session_bridge::read_editor_sidecar(sidecar)
        .and_then(|state| serde_json::from_value(state).ok());
    let from_file: Option<ImageMetadata> = rawtonic_export::sidecars::read_sidecar_text(sidecar)
        .map(|content| serde_json::from_str(&content).ok())
        .unwrap_or(None);
    // A library that differs only in metadata (a colorLabel) from the same
    // edit keeps the file's tile key, so cached tiles of offline originals
    // stay reachable.
    let same_edit = |a: &ImageMetadata, b: &ImageMetadata| {
        let strip = |m: &ImageMetadata| {
            let mut adjustments = m.adjustments.clone();
            if let Some(map) = adjustments.as_object_mut() {
                map.remove("colorLabel");
            }
            adjustments
        };
        strip(a) == strip(b)
    };
    let mut metadata: ImageMetadata = match (from_library, from_file) {
        (Some(library), Some(file)) if same_edit(&library, &file) => file,
        (Some(library), _) => library,
        (None, Some(file)) => file,
        (None, None) => return None,
    };
    let _ = rawtonic_export::exif_processing::resolve_unresolved_lens(
        &mut metadata.adjustments,
        source,
    );
    rawtonic_export::exif_processing::record_lightroom_orientation(
        &mut metadata.adjustments,
        source,
    );
    // A camera TIFF's edit made on its embedded thumbnail, on the full
    // frame as the editor and exports show it (`recipe_frame`); the moved
    // recipe is also what the cache hash reads, so its old tile is replaced.
    rawtonic_engine::recipe_frame::conform(&mut metadata.adjustments, source);
    Some(metadata)
}

/// The modification time of `source` in seconds; for an offline photograph
/// the one the library registered (its cached thumbnails stay valid).
fn source_mtime(source: &Path) -> Option<u64> {
    match fs::metadata(source) {
        Ok(meta) => meta
            .modified()
            .ok()?
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .map(|d| d.as_secs()),
        Err(_) => crate::session_bridge::registered_mtime(source),
    }
}

/// Whether the recipe or one of its mask layers sets Contrast, Shadows,
/// Whites or Blacks.
fn uses_tone_sliders(adjustments: &serde_json::Value) -> bool {
    let sets = |values: &serde_json::Value| {
        [tone::CONTRAST, tone::SHADOWS, tone::WHITES, tone::BLACKS]
            .iter()
            .any(|key| {
                values
                    .get(key.name())
                    .and_then(serde_json::Value::as_f64)
                    .is_some_and(|v| v != 0.0)
            })
    };
    sets(adjustments)
        || adjustments
            .get(masks::MASKS.name())
            .and_then(serde_json::Value::as_array)
            .is_some_and(|masks| {
                masks
                    .iter()
                    .any(|mask| mask.get("adjustments").is_some_and(&sets))
            })
}

/// How the thumbnail cache names the photograph `path_str` (its source file
/// `source`): inside a session or catalog folder by that library's id and
/// its path in the folder, so a whole-session move, its undo and redo (and
/// another spelling of the same folder) find the thumbnails made at the old
/// place instead of developing every photograph again (SMV1, notes:
/// parity-gaps/G40-file-operations.md); elsewhere by its absolute path.
/// Two copies of one session folder share an id: their photographs at one
/// path are the same file then, and a changed one has another time stamp.
fn cache_label(path_str: &str, source: &Path) -> String {
    label_in(library_holding(source).as_ref(), path_str)
}

fn label_in(library: Option<&LibraryLayout>, path_str: &str) -> String {
    #[cfg(test)]
    LABEL_READS.with(|reads| reads.set(reads.get() + 1));
    #[derive(serde::Deserialize)]
    struct Id {
        id: String,
    }
    library
        .and_then(|library| {
            let id = serde_json::from_slice::<Id>(&fs::read(library.manifest()).ok()?)
                .ok()?
                .id;
            let relative = Path::new(path_str).strip_prefix(library.directory()).ok()?;
            let relative = relative.to_string_lossy();
            let relative = if OLD_SPELLING.get() {
                relative.replace('/', &separator().to_string())
            } else {
                relative.replace(separator(), "/")
            };
            Some(format!("library\0{id}\0{relative}"))
        })
        .unwrap_or_else(|| path_str.to_string())
}

thread_local! {
    /// Keys name a photograph in a library with `/` on every system, so a
    /// library taken from Windows to a Mac or back finds its tiles. Before
    /// THUMB1 they had the system's separator: inside `with_old_spelling`
    /// they still do.
    static OLD_SPELLING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(not(test))]
const fn separator() -> char {
    std::path::MAIN_SEPARATOR
}

#[cfg(test)]
thread_local! {
    static SEPARATOR: std::cell::Cell<char> =
        const { std::cell::Cell::new(std::path::MAIN_SEPARATOR) };
}

#[cfg(test)]
fn separator() -> char {
    SEPARATOR.get()
}

/// Runs `f` with the keys tiles had on Windows before THUMB1.
fn with_old_spelling<R>(f: impl FnOnce() -> R) -> R {
    struct Restore(Option<HashMap<String, LookupFacts>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            OLD_SPELLING.set(false);
            LOOKUP_FACTS.with(|facts| *facts.borrow_mut() = self.0.take());
        }
    }
    // The labels read so far have the new spelling.
    let _restore = Restore(LOOKUP_FACTS.with(|facts| {
        let mut facts = facts.borrow_mut();
        let new = facts.take();
        *facts = new.as_ref().map(|_| HashMap::new());
        new
    }));
    OLD_SPELLING.set(true);
    f()
}

#[cfg(test)]
thread_local! {
    /// How often this thread asked `cache_label` (it stats a library's
    /// manifests beside the photo).
    static LABEL_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The library folder holding `source`, asked once per `with_lookup_facts`
/// scope (its manifests are looked for in every folder above the photo).
fn library_holding(source: &Path) -> Option<LibraryLayout> {
    let known = LOOKUP_LIBRARIES.with(|kept| {
        kept.borrow()
            .as_ref()
            .and_then(|kept| kept.get(source).cloned())
    });
    if let Some(known) = known {
        return known;
    }
    let library = LibraryLayout::holding(source);
    LOOKUP_LIBRARIES.with(|kept| {
        if let Some(kept) = kept.borrow_mut().as_mut() {
            kept.insert(source.to_path_buf(), library.clone());
        }
    });
    library
}

/// Where the tiles of `path_str` are kept (`tile_folders`), with the app's
/// folder `app`; the webview may load them from there.
fn folders_of(path_str: &str, app: &Path, app_handle: &AppHandle) -> TileFolders {
    let (source, _) = parse_virtual_path(path_str);
    let library = library_holding(&source);
    let folders = TileFolders::new(library.as_ref().map(LibraryLayout::directory), app);
    if let Some(library) = folders.of_the_library() {
        tile_folders::serve_from(app_handle, library);
    }
    folders
}

/// A photo's cache label and source time (`label_and_mtime`).
type LookupFacts = (String, Option<u64>);

thread_local! {
    /// Inside `with_lookup_facts`: each photo's cache label and source
    /// time, asked once for all the keys of one lookup.
    static LOOKUP_FACTS: std::cell::RefCell<Option<HashMap<String, LookupFacts>>> =
        const { std::cell::RefCell::new(None) };
    /// Inside `with_lookup_facts`: the library holding each photo.
    static LOOKUP_LIBRARIES: std::cell::RefCell<Option<HashMap<PathBuf, Option<LibraryLayout>>>> =
        const { std::cell::RefCell::new(None) };
}

/// Runs `f` with the cache label and source time of each photo read once:
/// a lookup computes up to seven keys of one photo, and each asked again
/// stats the original and looks for a library's manifests beside it (GRD2,
/// a never-edited RAW on a share: 8 stats of the original and 71 of
/// manifests per lookup, 2 and 46 with this; each a round trip when the
/// share's attribute cache is cold).
fn with_lookup_facts<R>(f: impl FnOnce() -> R) -> R {
    struct Scope(bool);
    impl Drop for Scope {
        fn drop(&mut self) {
            if self.0 {
                LOOKUP_FACTS.with(|facts| facts.borrow_mut().take());
                LOOKUP_LIBRARIES.with(|kept| kept.borrow_mut().take());
            }
        }
    }
    // The outermost scope owns the facts and drops them at its end.
    let _scope = Scope(LOOKUP_FACTS.with(|facts| {
        let mut facts = facts.borrow_mut();
        let outermost = facts.is_none();
        if outermost {
            *facts = Some(HashMap::new());
            LOOKUP_LIBRARIES.with(|kept| *kept.borrow_mut() = Some(HashMap::new()));
        }
        outermost
    }));
    f()
}

/// `cache_label` and `source_mtime` of `path_str`, once per
/// `with_lookup_facts` scope.
fn label_and_mtime(path_str: &str, source: &Path) -> LookupFacts {
    let known = LOOKUP_FACTS.with(|facts| {
        facts
            .borrow()
            .as_ref()
            .and_then(|facts| facts.get(path_str).cloned())
    });
    if let Some(known) = known {
        return known;
    }
    let facts = (cache_label(path_str, source), source_mtime(source));
    LOOKUP_FACTS.with(|kept| {
        if let Some(kept) = kept.borrow_mut().as_mut() {
            kept.insert(path_str.to_string(), facts.clone());
        }
    });
    facts
}

/// Whether a tile of `source` is developed from a Standard proxy that still
/// holds the clamp (`preview_proxy::DISPLAY_COPY`): until the proxy is
/// renewed its tile keeps its old key. Online, a copy that develops another
/// decode variant or effective frame can renew its tile from the RAW.
fn display_copy_clamps(source: &Path, recipe: &serde_json::Value) -> bool {
    crate::preview_proxy::standard_display_copy_is_stale(source, recipe)
}

pub(crate) fn compute_thumbnail_cache_hash(
    path_str: &str,
    adjustments_bytes: &[u8],
) -> Option<String> {
    thumbnail_hash_before_bright_colour(path_str, adjustments_bytes)
        .map(|key| with_bright_colour_key(path_str, adjustments_bytes, key))
}

/// Very bright coloured light keeps its colour since 2027-01-02, in saved
/// edits too: developed RAW tiles are made again once.
fn with_bright_colour_key(path_str: &str, adjustments_bytes: &[u8], key: String) -> String {
    if develops_raw_tile(path_str, adjustments_bytes) {
        with_bright_colour_tag(&key)
    } else {
        key
    }
}

fn with_bright_colour_tag(key: &str) -> String {
    tile_key_with_tag(key, b"\0bright-colour-v1")
}

/// Whether the tile of `path_str` is developed from a RAW: with an edit, the
/// user's develop defaults or a preview proxy. Any other RAW shows the
/// camera's preview.
fn develops_raw_tile(path_str: &str, adjustments_bytes: &[u8]) -> bool {
    use rawtonic_engine::develop_defaults;
    let (source, _) = parse_virtual_path(path_str);
    let recipe = serde_json::from_slice::<serde_json::Value>(adjustments_bytes).unwrap_or_default();
    is_raw_file(&source)
        && (!recipe.is_null()
            || (develop_defaults::fingerprint().is_some()
                && develop_defaults::follows_defaults(&recipe))
            || crate::preview_proxy::proxy_path(&source).is_some_and(|proxy| proxy.is_file()))
}

/// The key a tile was cached under before very bright coloured light kept its
/// colour (`bright-colour-v1`), for an original that is unavailable.
fn thumbnail_hash_before_bright_colour(path_str: &str, adjustments_bytes: &[u8]) -> Option<String> {
    thumbnail_hash_for_engine(
        path_str,
        adjustments_bytes,
        crate::preview_proxy::ENGINE_VERSION,
    )
    .map(|key| with_saved_recipe_keys(path_str, adjustments_bytes, key))
}

fn with_saved_recipe_keys(path_str: &str, adjustments_bytes: &[u8], key: String) -> String {
    let Ok(recipe) = serde_json::from_slice::<serde_json::Value>(adjustments_bytes) else {
        return key;
    };
    let key = with_preset_lens_key(path_str, &recipe, key);
    // Reading an older edit changes its response without rewriting its
    // bytes. Even an exposure-only edit can have a different white tail.
    if translated_tile(&recipe) {
        return tile_key_with_tag(&key, b"\0tone-translate-v1");
    }
    key
}

/// Today's key with the display copy renewed or still held, whatever the
/// proxy says now: while the original and the master's sidecar are away the
/// lookup cannot tell, and a tile made since may be under either.
fn thumbnail_hash_for_display_copy(
    path_str: &str,
    adjustments_bytes: &[u8],
    held: bool,
) -> Option<String> {
    thumbnail_hash_with(
        path_str,
        adjustments_bytes,
        crate::preview_proxy::ENGINE_VERSION,
        true,
        Some(held),
        true,
        true,
        true,
        true,
        true,
        true,
        true,
        true,
        true,
        true,
    )
    .map(|key| with_saved_recipe_keys(path_str, adjustments_bytes, key))
    .map(|key| with_bright_colour_key(path_str, adjustments_bytes, key))
}

fn translated_tile(recipe: &serde_json::Value) -> bool {
    use rawtonic_engine::image_processing::{TONE_VERSION, TONE_VERSION_KEY, is_new_recipe};
    !is_new_recipe(recipe) && recipe[TONE_VERSION_KEY].as_u64().unwrap_or(1) < TONE_VERSION
}

fn tile_key_with_tag(key: &str, tag: &[u8]) -> String {
    let mut hasher = blake3::Hasher::new();
    hasher.update(key.as_bytes());
    hasher.update(tag);
    hasher.finalize().to_hex().to_string()
}

fn with_preset_lens_key(path_str: &str, recipe: &serde_json::Value, key: String) -> String {
    if is_raw_file(&parse_virtual_path(path_str).0) && saved_without_lens_mode(recipe) {
        tile_key_with_tag(&key, b"\0preset-lens-default-v1")
    } else {
        key
    }
}

fn saved_without_lens_mode(recipe: &serde_json::Value) -> bool {
    !crate::image_processing::is_new_recipe(recipe)
        && recipe.get(lens::CORRECTION_MODE.name()).is_none()
}

std::thread_local! {
    /// The `source_facts` version a never-edited tile's key names, while
    /// looking up an older tile or developing from an offline preview.
    static KEY_FACTS_VERSION: std::cell::Cell<u32> =
        const { std::cell::Cell::new(rawtonic_engine::source_facts::VERSION) };
}

/// The `source_facts::VERSION` of the oldest release whose never-edited
/// tiles may still be cached (0.1.0-beta.1).
const OLDEST_RELEASED_FACTS_VERSION: u32 = 24;

/// The keys a never-edited RAW's tile (no lens mode) was cached under by
/// earlier `source_facts::VERSION`s back to the oldest release's (LCOMP1
/// raised it to 25 for the compacts' lensfun default, LENSK1F to 26 for the
/// PowerShots' framing), newest first: their current form otherwise, so a
/// tile whose original is unavailable is found after an upgrade from any of
/// them. Empty where the key does not name the facts version.
fn thumbnail_hashes_before_facts(
    path_str: &str,
    adjustments_bytes: &[u8],
    engine: u32,
) -> Vec<String> {
    let Some(now) = thumbnail_hash_for_engine(path_str, adjustments_bytes, engine) else {
        return Vec::new();
    };
    (OLDEST_RELEASED_FACTS_VERSION..rawtonic_engine::source_facts::VERSION)
        .rev()
        .filter_map(|version| {
            thumbnail_hash_for_facts(path_str, adjustments_bytes, engine, version)
        })
        .filter(|before| *before != now)
        .collect()
}

fn thumbnail_hash_for_facts(
    path_str: &str,
    adjustments_bytes: &[u8],
    engine: u32,
    version: u32,
) -> Option<String> {
    KEY_FACTS_VERSION.with(|v| {
        let previous = v.replace(version);
        let hash = thumbnail_hash_for_engine(path_str, adjustments_bytes, engine);
        v.set(previous);
        hash
    })
}

fn thumbnail_hash_for_engine(
    path_str: &str,
    adjustments_bytes: &[u8],
    engine: u32,
) -> Option<String> {
    thumbnail_hash_with(
        path_str,
        adjustments_bytes,
        engine,
        true,
        None,
        true,
        true,
        true,
        true,
        true,
        true,
        true,
        true,
        true,
        true,
    )
}

/// The key a tile was cached under before the LUT file stamp joined it
/// (G28LUT1), for an original that is unavailable. `None` where the key
/// did not change.
fn thumbnail_hash_before_lut_stamp(
    path_str: &str,
    adjustments_bytes: &[u8],
    engine: u32,
) -> Option<String> {
    let before = thumbnail_hash_with(
        path_str,
        adjustments_bytes,
        engine,
        true,
        None,
        true,
        true,
        true,
        true,
        true,
        true,
        true,
        true,
        true,
        false,
    )?;
    (Some(&before) != thumbnail_hash_for_engine(path_str, adjustments_bytes, engine).as_ref())
        .then_some(before)
}

/// The frame version that stretches non-square photosites
/// (`rawdecode::pixel_aspect`).
const PIXEL_ASPECT_FRAME: u32 = 4;

/// The key a tile was cached under before frame version 4 stretched
/// non-square photosites (2026-11-30), exactly as the release before
/// computed it: without the `frame-v4` tag. While the original is
/// unavailable, that tile is better than none. `None` where the key did
/// not change.
fn thumbnail_hash_before_pixel_aspect(
    path_str: &str,
    adjustments_bytes: &[u8],
    engine: u32,
) -> Option<String> {
    let before = thumbnail_hash_with(
        path_str,
        adjustments_bytes,
        engine,
        true,
        None,
        true,
        true,
        true,
        true,
        true,
        true,
        true,
        true,
        false,
        false,
    )?;
    (Some(&before) != thumbnail_hash_for_engine(path_str, adjustments_bytes, engine).as_ref())
        .then_some(before)
}

/// The key a tile was cached under before renderVersion 22 gave the
/// neutral RAW look its base colour table (2026-11-28), exactly as the
/// release before (0.1.0-alpha.22) computed it: a RAW tile of a new edit
/// without the `base-colour-v1` tag (nor `colour-noise-v12`, which came
/// later the same day), and 21 as the never-edited defaults' render
/// version. While the original is unavailable, that tile is better than
/// none. `None` where the key did not change.
fn thumbnail_hash_before_base_colour(
    path_str: &str,
    adjustments_bytes: &[u8],
    engine: u32,
) -> Option<String> {
    let before = thumbnail_hash_with(
        path_str,
        adjustments_bytes,
        engine,
        true,
        None,
        true,
        true,
        true,
        true,
        false,
        false,
        false,
        false,
        false,
        false,
    )?;
    (Some(&before) != thumbnail_hash_for_engine(path_str, adjustments_bytes, engine).as_ref())
        .then_some(before)
}

/// The key a tile was cached under before renderVersion 26 restored RAW
/// shadows' means over 13 × 13 blocks (2026-11-29), exactly as the release
/// before computed it: 25 as the never-edited defaults' render version (a
/// Reset's recipe too). While the original is unavailable (a cloud file
/// macOS evicted), that tile is better than none. `None` where the key did
/// not change.
fn thumbnail_hash_before_wide_black(
    path_str: &str,
    adjustments_bytes: &[u8],
    engine: u32,
) -> Option<String> {
    let before = thumbnail_hash_with(
        path_str,
        adjustments_bytes,
        engine,
        true,
        None,
        true,
        true,
        true,
        true,
        true,
        true,
        true,
        false,
        false,
        false,
    )?;
    (Some(&before) != thumbnail_hash_for_engine(path_str, adjustments_bytes, engine).as_ref())
        .then_some(before)
}

/// The key a tile was cached under before renderVersion 25 gave the
/// neutral RAW look its path to white (2026-11-29), exactly as the release
/// before computed it: a RAW tile of a new edit without the
/// `path-to-white-v1` tag, and 24 as the never-edited defaults' render
/// version. While the original is unavailable, that tile is better than
/// none. `None` where the key did not change.
fn thumbnail_hash_before_path_to_white(
    path_str: &str,
    adjustments_bytes: &[u8],
    engine: u32,
) -> Option<String> {
    let before = thumbnail_hash_with(
        path_str,
        adjustments_bytes,
        engine,
        true,
        None,
        true,
        true,
        true,
        true,
        true,
        true,
        false,
        false,
        false,
        false,
    )?;
    (Some(&before) != thumbnail_hash_for_engine(path_str, adjustments_bytes, engine).as_ref())
        .then_some(before)
}

/// The key a developed RAW tile that leaves the colour noise reduction to
/// its default was cached under before `colorNoiseVersion` 12 (2026-11-28),
/// exactly as the release before computed it (without the
/// `colour-noise-v12` tag). While the original is unavailable, that tile is
/// better than none. `None` where the key did not change.
fn thumbnail_hash_before_colour_noise(
    path_str: &str,
    adjustments_bytes: &[u8],
    engine: u32,
) -> Option<String> {
    let before = thumbnail_hash_with(
        path_str,
        adjustments_bytes,
        engine,
        true,
        None,
        true,
        true,
        true,
        true,
        true,
        false,
        true,
        true,
        false,
        false,
    )?;
    (Some(&before) != thumbnail_hash_for_engine(path_str, adjustments_bytes, engine).as_ref())
        .then_some(before)
}

/// The key a non-RAW tile following the develop defaults (or a Reset's
/// recipe) was cached under before renderVersion 21 kept its colours on
/// the edge of its space (2026-11-27): while the original is unavailable,
/// that tile is better than none. `None` where the key did not change.
fn thumbnail_hash_before_source_gamut(
    path_str: &str,
    adjustments_bytes: &[u8],
    engine: u32,
) -> Option<String> {
    let before = thumbnail_hash_with(
        path_str,
        adjustments_bytes,
        engine,
        true,
        None,
        true,
        true,
        true,
        false,
        true,
        true,
        true,
        true,
        false,
        false,
    )?;
    (Some(&before) != thumbnail_hash_for_engine(path_str, adjustments_bytes, engine).as_ref())
        .then_some(before)
}

/// The key a tile was cached under before a photo's camera matched its
/// Develop defaults' entries by the camera's one name (2026-11-23): while
/// the original is unavailable, that tile is better than none.
fn thumbnail_hash_before_camera_identity(
    path_str: &str,
    adjustments_bytes: &[u8],
    engine: u32,
) -> Option<String> {
    thumbnail_hash_with(
        path_str,
        adjustments_bytes,
        engine,
        true,
        None,
        false,
        false,
        false,
        false,
        true,
        true,
        true,
        true,
        false,
        false,
    )
}

/// The key a tile was cached under while its copy's preview proxy still held
/// the clamp but the other refreshes were done (a retouched copy of another
/// decode variant, before it was made again at once).
fn thumbnail_hash_with_display_copy_held(
    path_str: &str,
    adjustments_bytes: &[u8],
    engine: u32,
) -> Option<String> {
    thumbnail_hash_with(
        path_str,
        adjustments_bytes,
        engine,
        true,
        Some(true),
        false,
        false,
        false,
        false,
        true,
        true,
        true,
        true,
        true,
        false,
    )
}

/// The key of a tile whose display copy was renewed (what the lookup asks
/// for once the master's proxy is renewed or the copy's variant is known to
/// differ), whatever the proxy says now: while offline and the master's
/// sidecar is evicted the lookup cannot tell, and the tile may be there.
fn thumbnail_hash_with_display_copy_renewed(
    path_str: &str,
    adjustments_bytes: &[u8],
    engine: u32,
) -> Option<String> {
    thumbnail_hash_with(
        path_str,
        adjustments_bytes,
        engine,
        true,
        Some(false),
        false,
        false,
        false,
        false,
        true,
        true,
        true,
        true,
        true,
        false,
    )
}

/// The key a thumbnail was cached under before face retouch tiles and RAW
/// tiles reduced with a clamp were made again (2026-11-21): while the
/// original is unavailable, a tile cached then is better than none
/// (`ThumbnailCacheEntry::of`).
fn thumbnail_hash_before_refreshes(
    path_str: &str,
    adjustments_bytes: &[u8],
    engine: u32,
) -> Option<String> {
    thumbnail_hash_with(
        path_str,
        adjustments_bytes,
        engine,
        false,
        None,
        false,
        false,
        false,
        false,
        true,
        true,
        true,
        true,
        false,
        false,
    )
}

/// The key a never-edited ORF's tile was developed under before its maker
/// note's preview was read (2026-11-24): while the original is unavailable,
/// that tile is better than none.
fn thumbnail_hash_before_orf_preview(
    path_str: &str,
    adjustments_bytes: &[u8],
    engine: u32,
) -> Option<String> {
    thumbnail_hash_with(
        path_str,
        adjustments_bytes,
        engine,
        true,
        None,
        true,
        false,
        false,
        false,
        true,
        true,
        true,
        true,
        false,
        false,
    )
}

/// The key a HEIF or AVIF tile was cached under before PQ/HLG highlights
/// rolled off (2026-11-25): while the original is unavailable, that tile is
/// better than none.
fn thumbnail_hash_before_hdr_rolloff(
    path_str: &str,
    adjustments_bytes: &[u8],
    engine: u32,
) -> Option<String> {
    let (source_path, _) = parse_virtual_path(path_str);
    if is_raw_file(&source_path)
        || !rawtonic_engine::hdr_source::may_be_hdr_file(&source_path.to_string_lossy())
    {
        return None;
    }
    thumbnail_hash_with(
        path_str,
        adjustments_bytes,
        engine,
        true,
        None,
        true,
        true,
        false,
        false,
        true,
        true,
        true,
        true,
        false,
        false,
    )
}

/// Whether a RAW recipe develops with the newest colour noise filter
/// because it leaves the filter to its default (`ColorNoiseVersion::of`).
fn takes_default_colour_noise(adjustments: Option<&serde_json::Value>) -> bool {
    let recipe = adjustments.unwrap_or(&serde_json::Value::Null);
    recipe
        .get(rawtonic_engine::color_noise::VERSION_KEY)
        .is_none()
        && rawtonic_engine::color_noise::version(recipe, true)
            == rawtonic_engine::color_noise::VERSION
}

#[allow(clippy::too_many_arguments)]
fn thumbnail_hash_with(
    path_str: &str,
    adjustments_bytes: &[u8],
    engine: u32,
    refreshed: bool,
    display_copy: Option<bool>,
    camera_identity: bool,
    orf_preview: bool,
    hdr_rolloff: bool,
    source_gamut: bool,
    base_colour: bool,
    colour_noise_v12: bool,
    path_to_white: bool,
    wide_black: bool,
    frame_v4: bool,
    lut_stamp: bool,
) -> Option<String> {
    let (source_path, _) = parse_virtual_path(path_str);

    let (label, img_mod_time) = label_and_mtime(path_str, &source_path);
    let img_mod_time = img_mod_time?;

    let mut hasher = blake3::Hasher::new();
    hasher.update(label.as_bytes());
    hasher.update(&img_mod_time.to_le_bytes());
    hasher.update(adjustments_bytes);
    let adjustments = serde_json::from_slice::<serde_json::Value>(adjustments_bytes).ok();
    if adjustments
        .as_ref()
        .is_some_and(|adjustments| !adjustments["relightDepth"].is_null())
    {
        hasher.update(b"\0relight-face-reflection-v7");
    }
    // A photograph without an edit renders with the user's develop defaults
    // (`rawtonic_engine::develop_defaults`): new ones make new thumbnails.
    let mut with_defaults = false;
    if let Some(defaults) = rawtonic_engine::develop_defaults::fingerprint()
        && rawtonic_engine::develop_defaults::follows_defaults(
            adjustments.as_ref().unwrap_or(&serde_json::Value::Null),
        )
    {
        with_defaults = true;
        hasher.update(b"\0develop-defaults\0");
        hasher.update(&defaults);
        // The same defaults may give a photo another camera entry since its
        // camera is matched by its one name for all its files.
        if camera_identity {
            hasher.update(b"\0camera-identity-v1");
        }
    }
    // Absent light fields now render with a new light's values.
    if adjustments
        .as_ref()
        .and_then(|adjustments| adjustments["relightLights"].as_array())
        .is_some_and(|lights| !lights.is_empty())
    {
        hasher.update(b"\0relight-defaults-v1");
    }
    // A recipe whose LUT file did not load rendered black until 2026-11-22:
    // tiles of recipes with a LUT are made again once. Tiles made while the
    // LUT does not load are kept under a key of their own
    // (`ThumbnailCacheEntry::save`), so no file is probed here.
    if refreshed
        && adjustments
            .as_ref()
            .is_some_and(|adjustments| adjustments[effects::LUT_PATH.into_name()].is_string())
    {
        hasher.update(b"\0lut-renders-when-missing-v1\0");
    }
    // A LUT file replaced or edited in place gives a new tile: the key holds
    // the stamp Develop and export read it by (`LutCache`). A LUT that is
    // missing or unreadable adds nothing, so its key stays stable. The LUTs
    // of the develop defaults count too (a never-edited photo renders with
    // them); every older key (`lut_stamp` off) stays findable.
    if lut_stamp {
        let mut luts: Vec<String> = Vec::new();
        if let Some(path) = adjustments
            .as_ref()
            .and_then(|a| a[effects::LUT_PATH.into_name()].as_str())
        {
            luts.push(path.to_string());
        }
        if with_defaults
            && (is_raw_file(&source_path) || !rawtonic_engine::develop_defaults::current().raw_only)
        {
            let defaults = rawtonic_engine::develop_defaults::current();
            let levels = defaults
                .global
                .iter()
                .map(|d| &d.settings)
                .chain(defaults.cameras.iter().map(|c| &c.settings));
            for settings in levels {
                if let Some(path) = settings
                    .get(effects::LUT_PATH.into_name())
                    .and_then(|v| v.as_str())
                {
                    luts.push(path.to_string());
                }
            }
        }
        for path in luts {
            if let Some(stamp) = crate::lut_processing::file_stamp_bytes(&path) {
                hasher.update(b"\0lut-file-stamp-v1\0");
                hasher.update(path.as_bytes());
                hasher.update(&stamp);
            }
        }
    }
    // PQ/HLG highlights clipped at diffuse white in every tile until
    // 2026-11-25 (renderVersion 20, rawtonic_engine::hdr_source): HEIF and
    // AVIF tiles are made again once.
    // Decided by the name alone (HEIF and AVIF; SDR ones too), so the key
    // never reads the original (cloud placeholders, offline photos).
    if hdr_rolloff
        && !is_raw_file(&source_path)
        && rawtonic_engine::hdr_source::may_be_hdr_file(&source_path.to_string_lossy())
    {
        hasher.update(b"\0hdr-rolloff-v1");
    }
    // A rendered photo's new edit (no recipe but the user's develop
    // defaults when they are not for RAWs only, or a Reset's recipe)
    // develops at the newest render
    // version, which from 21 keeps its colours on the edge of its space
    // (`image_processing::SOURCE_GAMUT_RENDER_VERSION`; 12–20 eased them
    // inwards): such tiles are made again once. Without a recipe or
    // defaults the tile shows the file's own pixels and keeps its key.
    if source_gamut
        && !is_raw_file(&source_path)
        && adjustments
            .as_ref()
            .is_none_or(rawtonic_engine::image_processing::is_new_recipe)
        && ((with_defaults && !rawtonic_engine::develop_defaults::current().raw_only)
            || adjustments.as_ref().is_some_and(|a| !a.is_null()))
    {
        hasher.update(b"\0source-gamut-v1");
    }
    // A RAW tile of a new edit (a Reset's recipe, develop defaults) gets
    // the base colour table of renderVersion 22 (`base_colour`): such
    // tiles are made again once. A never-edited RAW without defaults shows
    // the camera's preview and keeps its key.
    if base_colour
        && is_raw_file(&source_path)
        && adjustments
            .as_ref()
            .is_none_or(rawtonic_engine::image_processing::is_new_recipe)
        && (with_defaults || adjustments.as_ref().is_some_and(|a| !a.is_null()))
    {
        hasher.update(b"\0base-colour-v1");
    }
    // A developed RAW tile whose recipe takes the newest colour noise
    // filter by default (none or a Reset's, with develop defaults or a
    // preview proxy to develop from) renders with it: from
    // `colorNoiseVersion` 12 (2026-11-28) it builds the filtered colour on
    // the luminance exactly, so such tiles are made again once. A
    // never-edited RAW without defaults or a proxy shows the camera's
    // preview and keeps its key.
    if colour_noise_v12
        && is_raw_file(&source_path)
        && takes_default_colour_noise(adjustments.as_ref())
        && (with_defaults
            || adjustments.as_ref().is_some_and(|a| !a.is_null())
            || crate::preview_proxy::proxy_path(&source_path).is_some_and(|p| p.is_file()))
    {
        hasher.update(b"\0colour-noise-v12");
    }
    // A RAW tile of a new edit gets the path to white of renderVersion 25
    // (`path_to_white`) after the base colour table: made again once more.
    if path_to_white
        && is_raw_file(&source_path)
        && adjustments
            .as_ref()
            .is_none_or(rawtonic_engine::image_processing::is_new_recipe)
        && (with_defaults || adjustments.as_ref().is_some_and(|a| !a.is_null()))
    {
        hasher.update(b"\0path-to-white-v1");
    }
    // A RAW whose format frame version 4 can change (non-square
    // photosites stretched to square pixels: NEF, DNG, KDC) develops that
    // frame where its recipe asks for it (a never-edited photo, a new
    // edit): such tiles are made again once, so a squashed tile of a D1X
    // never stays. Decided by the name and the recipe alone, so the key
    // never reads the original.
    if frame_v4
        && is_raw_file(&source_path)
        && rawtonic_engine::source_frame::requested(
            adjustments.as_ref().unwrap_or(&serde_json::Value::Null),
        ) >= PIXEL_ASPECT_FRAME
        && rawtonic_rawdecode::source_frame::changes(
            PIXEL_ASPECT_FRAME,
            &rawtonic_engine::source_frame::extension_of(&source_path.to_string_lossy()),
        )
    {
        hasher.update(b"\0frame-v4");
    }
    if is_raw_file(&source_path) {
        // A never-edited Olympus / OM System RAW's tile was developed from
        // the sensor data until 2026-11-24; it now shows the camera's preview
        // from the maker note (`image_loader::orf_embedded_jpeg`) like other
        // cameras' RAWs: such tiles are made again once.
        if orf_preview
            && adjustments.as_ref().is_none_or(serde_json::Value::is_null)
            && source_path
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("orf"))
        {
            hasher.update(b"\0orf-maker-note-preview-v1");
        }
        // Old embedded RAW previews could omit camera orientation for non-TIFF
        // containers (notably RAF). Their pixels must not survive this fix.
        hasher.update(b"\0embedded-raw-orientation-v1");
        // Developed RAW pixels change with the decode engine (e.g. highlight
        // reconstruction), so thumbnails follow its version.
        hasher.update(format!("\0raw-engine-{engine}").as_bytes());
        // With a preview proxy the thumbnail is developed from it (not the
        // camera JPEG), so a new proxy makes a new thumbnail.
        if crate::preview_proxy::proxy_path(&source_path).is_some_and(|p| p.is_file()) {
            hasher.update(b"\0developed-from-proxy-v1");
        }
        // Reductions clamped colours beyond sRGB until 2026-11-21 (the
        // display copy, `preview_proxy::DISPLAY_COPY`): tiles are made again.
        // A tile developed from a preview proxy that still holds the clamp
        // shows it, so it keeps its key until the proxy is renewed.
        if refreshed
            && !display_copy.unwrap_or_else(|| {
                display_copy_clamps(
                    &source_path,
                    adjustments.as_ref().unwrap_or(&serde_json::Value::Null),
                )
            })
        {
            hasher.update(b"\0display-copy-keeps-beyond-srgb-v1\0");
        }
        // A face retouch drawn on a reduced base (a preview proxy or a fast
        // decode) was placed with full-size positions until 2026-11-21.
        if refreshed
            && adjustments
                .as_ref()
                .is_some_and(rawtonic_engine::face_retouch::is_active)
        {
            hasher.update(b"\0face-retouch-on-reduced-base-v1\0");
        }
        // A never-edited RAW renders with the defaults of its time
        // (`embedded_lens::apply_default`: lens profile, render version).
        if adjustments
            .as_ref()
            .is_none_or(|adjustments| adjustments.get(lens::CORRECTION_MODE.name()).is_none())
        {
            // The key of a tile from before renderVersion 22's base colour
            // hashed 21 here (`thumbnail_hash_before_base_colour`).
            // Before renderVersion 25's path to white, 24; before 26's
            // wide shadow means, 25.
            let render_version = if wide_black {
                rawtonic_engine::image_processing::RENDER_VERSION
            } else if path_to_white {
                rawtonic_engine::image_processing::RENDER_VERSION
                    .min(rawtonic_engine::image_loader::WIDE_BLACK_RENDER_VERSION - 1)
            } else if base_colour {
                rawtonic_engine::image_processing::RENDER_VERSION
                    .min(rawtonic_engine::path_to_white::PATH_TO_WHITE_RENDER_VERSION - 1)
            } else {
                rawtonic_engine::image_processing::RENDER_VERSION
                    .min(rawtonic_engine::base_colour::BASE_COLOUR_RENDER_VERSION - 1)
            };
            hasher.update(
                format!(
                    "\0never-edited-defaults-{}-{}",
                    KEY_FACTS_VERSION.with(std::cell::Cell::get),
                    render_version
                )
                .as_bytes(),
            );
        }
        // A new recipe (none, or a Reset's) renders with the tool responses
        // of the editor's new edit since 2026-11-05 (`normalize`: the
        // luminance noise reduction's speck removal).
        if adjustments
            .as_ref()
            .is_none_or(rawtonic_engine::image_processing::is_new_recipe)
        {
            hasher.update(b"\0new-edit-responses-v1");
        }
        // Contrast, Shadows, Whites and Blacks keep tones in order since
        // 2026-10-12 (the RAW look's slider gains reversed near black and
        // white). Only thumbnails that use them are rendered again; the
        // decode (preview proxies, ENGINE_VERSION) is unchanged.
        if serde_json::from_slice::<serde_json::Value>(adjustments_bytes)
            .ok()
            .is_some_and(|adjustments| uses_tone_sliders(&adjustments))
        {
            hasher.update(b"\0tone-order-v1");
        }
    } else if serde_json::from_slice::<serde_json::Value>(adjustments_bytes)
        .ok()
        .is_some_and(|adjustments| {
            rawtonic_engine::image_processing::shades_lens_vignetting(
                &rawtonic_engine::image_processing::get_geometry_params_from_json(&adjustments),
            )
        })
    {
        // Lens vignetting on a photograph's encoded values applies in
        // linear light since 2026-10-28 (`GeometryParams::srgb_base`).
        hasher.update(b"\0encoded-vignetting-v1");
    }
    if serde_json::from_slice::<serde_json::Value>(adjustments_bytes)
        .ok()
        .is_some_and(|adjustments| {
            adjustments
                .get(masks::MASKS.name())
                .and_then(serde_json::Value::as_array)
                .is_some_and(|masks| !masks.is_empty())
        })
    {
        // Previously persisted masked previews may contain pixels from another
        // editor source or shifted layer adjustments. Preserve unmasked entries.
        hasher.update(b"\0masked-thumbnail-source-and-alignment-v1");
    }
    // A face retouch found before a later flip, turn, straightening or lens
    // change is placed through its stored frame; it was skipped before
    // (2026-11-21), so thumbnails cached then show it missing.
    if refreshed
        && adjustments
            .as_ref()
            .is_some_and(rawtonic_engine::face_retouch::follows_stored_frame)
    {
        hasher.update(b"\0face-retouch-by-stored-frame\0");
    }
    Some(hasher.finalize().to_hex().to_string())
}

/// The decoded base with the recipe's base retouch, for a source at
/// `scale` (its pixels per full-resolution pixel; below 1 for a preview
/// proxy or a fast decode).
fn retouched_base<'a>(
    pristine_source: &'a DynamicImage,
    adjustments: &serde_json::Value,
    scale: f32,
    is_raw: bool,
) -> anyhow::Result<Cow<'a, DynamicImage>> {
    if scale == 1.0 {
        return rawtonic_engine::image_loader::prepare_render_base(
            pristine_source,
            adjustments,
            is_raw,
        );
    }
    let source = rawtonic_engine::negative::apply_for_recipe(
        Cow::Borrowed(pristine_source),
        adjustments,
        is_raw,
    );
    // A reduced source leaves Lightroom's spots and red eyes not yet placed
    // out, and places patches, spots and faces (in full-resolution pixels)
    // at its scale, as reduced copies do.
    if image_loader::has_base_retouch(adjustments) {
        image_loader::composite_patches_on_scaled_image(&source, adjustments, scale).map(Cow::Owned)
    } else {
        Ok(source)
    }
}

/// A RAW's embedded preview (scaled where possible) and
/// the mapping it was read from, for the steps after it
/// (`embedded_in_camera_crop`) to read the same file through it instead of
/// opening it again. The preview's byte ranges are read ahead of the
/// mapping in a few large reads (`preview_ranges`: a share's mapping waits
/// for the network fault by fault).
fn embedded_raw_preview_and_file(
    source_path: &Path,
    settings: &AppSettings,
) -> Option<(DynamicImage, MappedRaw)> {
    let (mmap, metadata) =
        rawtonic_engine::file_io::read_preview_mapped_with_metadata(source_path).ok()?;
    // The mapped file's own size and time (`camera_crop::crops_in`).
    let stamp = metadata.modified().ok().map(|time| (metadata.len(), time));
    let file: image_loader::SharedBytes = Arc::new(mmap);
    let raw = MappedRaw { file, stamp };
    let path = source_path.to_string_lossy();
    let large = settings.medium_thumbnail_resolution.unwrap_or(1280);
    let small = settings.small_thumbnail_resolution.unwrap_or(480);
    let preview = std::panic::catch_unwind(|| {
        // Zero leaves the corresponding tile at its original size.
        if large == 0 || small == 0 {
            return None;
        }
        scaled_camera_preview(&raw, &path, large.max(small))
    })
    .ok()
    .flatten()
    .or_else(|| image_loader::safe_embedded_preview_fallback_shared(raw.file.clone(), &path))?;
    Some((preview, raw))
}

/// Use the same first camera JPEG and orientation as the full read. If it
/// needs a crop, keep the original pixel grid for the crop's rounding. The
/// ORF helper likewise returns only uncropped maker-note previews.
fn scaled_camera_preview(raw: &MappedRaw, path: &str, size: u32) -> Option<DynamicImage> {
    let bytes: &[u8] = (*raw.file).as_ref();
    let (jpeg, orientation) = if let Some(jpeg) = image_loader::raf_embedded_jpeg(bytes) {
        (jpeg, image_loader::exif_orientation(jpeg))
    } else if let Some(jpeg) = image_loader::tiff_jpeg_previews(bytes).and_then(|mut j| j.next()) {
        (jpeg, image_loader::exif_orientation(bytes))
    } else if let Some(pair) = image_loader::orf_embedded_jpeg(bytes) {
        pair
    } else {
        let (jpeg, orientation) = rawtonic_engine::preview_ranges::mapped_cr3_preview(bytes)?;
        (jpeg, Some(orientation))
    };
    // Keep two samples per output pixel for the final linear-light
    // Lanczos reduction. Keep the old decoder for smaller previews.
    let header = turbojpeg::read_header(jpeg).ok()?;
    let want = size.checked_mul(2)?;
    if header.width.max(header.height) <= want as usize {
        return None;
    }
    let crops = rawtonic_engine::camera_crop::crops_in(path, &raw.file, raw.stamp);
    if rawtonic_engine::camera_crop::initial_crop(&serde_json::Value::Null, &crops).is_some() {
        return None;
    }
    // Reductions to half size or below lose more colour on fine detail.
    // Keep at least 5/8, the next DCT step, even for a small grid.
    let minimum = (header.width.max(header.height) as u32 * 5).div_ceil(8);
    let image = decode_tile_jpeg(jpeg, &header, want.max(minimum), true)?;
    Some(match orientation {
        Some(o) if o > 1 => rawtonic_rawdecode::orientation::apply_orientation(
            image,
            rawler::Orientation::from_u16(o),
        ),
        _ => image,
    })
}

/// A RAW's mapping and the `camera_crop::FileStamp` of the file mapped.
struct MappedRaw {
    file: image_loader::SharedBytes,
    stamp: Option<rawtonic_engine::camera_crop::FileStamp>,
}

/// What a tile just made shows, and so under which key it may be kept.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum TileShows {
    /// The photograph as the app develops it.
    #[default]
    Developed,
    /// The camera's picture, the tile of a RAW without an edit.
    CameraPicture,
    /// Not all of the edit (no graphics device, or its render failed): shown
    /// for now and never kept as the photograph's tile (`stopgap_hash`).
    Stopgap,
}

/// Whether a tile of `source` made without a graphics device lacks something
/// of `recipe` (the tile's own, `tile_recipe`). Tone, colour, crop and masks
/// are applied by the graphics; what is left is right only for a photograph
/// without an edit.
fn lacks_graphics(source: &Path, recipe: &serde_json::Value, settings: &AppSettings) -> bool {
    let is_raw = is_raw_file(source);
    if recipe.is_null() {
        // A never-edited RAW with a preview proxy is developed from it (RAW
        // defaults, lens data), not shown as the camera's picture.
        return is_raw
            && crate::preview_proxy::standard_header_is_current(source, settings, recipe);
    }
    let tonemapper = crate::image_processing::resolve_tonemapper_override(settings, is_raw);
    // `is_image_edited` takes a crop at the corner for none.
    is_raw
        || tonemapper == Some(1)
        || recipe
            .get(geometry::CROP.name())
            .is_some_and(|crop| !crop.is_null())
        || crate::image_processing::is_image_edited(recipe, is_raw, tonemapper)
}

/// A preloaded full-resolution decode reused by a thumbnail render, together
/// with whether that decode is a RAW camera-RGB transmission decode (`Some(true)`),
/// a normal white-balanced RAW decode (`Some(false)`), or non-RAW / unknown (`None`).
#[derive(Clone, Copy)]
pub(crate) struct PreloadedThumbnailSource<'a> {
    pub image: &'a DynamicImage,
    pub raw_transmission: Option<bool>,
}

/// Whether a preloaded decode matches the recipe snapshot being rendered for a
/// thumbnail (prevents a queued open-photo thumbnail job from applying an old
/// RAW decode variant after Negative was toggled or pasted).
pub(crate) fn preloaded_source_matches_snapshot(
    is_raw: bool,
    raw_transmission: Option<bool>,
    negative_active: bool,
) -> bool {
    !is_raw || raw_transmission == Some(negative_active)
}

pub fn generate_thumbnail_data(
    path_str: &str,
    gpu_context: Option<&GpuContext>,
    preloaded_image: Option<&DynamicImage>,
    app_handle: &AppHandle,
) -> anyhow::Result<DynamicImage> {
    let preloaded = preloaded_image.map(|image| PreloadedThumbnailSource {
        image,
        raw_transmission: None,
    });
    generate_thumbnail_with_source(
        path_str,
        gpu_context,
        preloaded,
        app_handle,
        &mut TileShows::default(),
    )
}

fn generate_thumbnail_with_source(
    path_str: &str,
    gpu_context: Option<&GpuContext>,
    preloaded_image: Option<PreloadedThumbnailSource<'_>>,
    app_handle: &AppHandle,
    shows: &mut TileShows,
) -> anyhow::Result<DynamicImage> {
    let (source_path, sidecar_path) = parse_virtual_path(path_str);
    let metadata: Option<ImageMetadata> = if is_cloud_placeholder(&sidecar_path) {
        enqueue_metadata(
            app_handle,
            path_str.to_string(),
            source_path.clone(),
            sidecar_path.clone(),
        );
        None
    } else {
        thumbnail_metadata(&source_path, &sidecar_path)
    };
    develop_thumbnail_with_source(
        path_str,
        path_str,
        metadata,
        gpu_context,
        preloaded_image,
        app_handle,
        shows,
    )
}

/// The long side of a quick tile: what the grid's tiles are shown at.
pub(super) const QUICK_EDGE: u32 = 480;

/// A quick tile of `path_str` as its recipe is now (`quick_tiles`), as the
/// data URL of a JPEG: from the base its exact tile is made from, which is
/// kept for that one; of a photograph without a recipe (a paste undone) the
/// camera's picture, as its exact tile. In the colours the Library's tiles
/// are served in. Stored nowhere. None for one whose original or sidecar is
/// only in the cloud, one that does not render, and unless `may_decode` one
/// that would have to be decoded.
pub(super) fn quick_tile(
    path_str: &str,
    gpu_context: &GpuContext,
    may_decode: bool,
    app_handle: &AppHandle,
) -> Option<String> {
    use base64::Engine;
    #[cfg(feature = "performance-profiling")]
    let started = std::time::Instant::now();
    let jpeg = with_tile_job(|| {
        let (source_path, sidecar_path) = parse_virtual_path(path_str);
        if is_cloud_placeholder(&source_path) || is_cloud_placeholder(&sidecar_path) {
            return None;
        }
        let metadata = thumbnail_metadata(&source_path, &sidecar_path);
        let edge = crate::state::settings::current(app_handle)
            .small_thumbnail_resolution
            .unwrap_or(QUICK_EDGE)
            .min(QUICK_EDGE);
        develop_thumbnail_with_options(
            path_str,
            path_str,
            metadata,
            Some(gpu_context),
            None,
            app_handle,
            &mut TileShows::default(),
            DevelopOptions {
                quick_edge: Some(edge),
                never_decode: !may_decode,
                ..DevelopOptions::default()
            },
        )
        .and_then(|image| {
            // The camera's picture comes in its own size.
            encode_tile(&crate::image_processing::resample_display_image(
                &image, edge, edge,
            ))
        })
        .inspect_err(|e| log::info!("Quick tile of {path_str} not made: {e:#}"))
        .ok()
    })?;
    let jpeg = crate::browser_colour::uncached_thumbnail(jpeg);
    #[cfg(feature = "performance-profiling")]
    crate::performance::record_stage(
        "quick_tile",
        started,
        serde_json::json!({"path": path_str, "bytes": jpeg.len()}),
    );
    let jpeg = base64::engine::general_purpose::STANDARD.encode(jpeg);
    Some(format!("data:image/jpeg;base64,{jpeg}"))
}

/// The open photograph's colour noise render input its thumbnail renders
/// from (with the stored preview proxy, in place of the full decode), when
/// one was built for `adjustments` (`color_noise_view::for_thumbnail`).
fn colour_noise_input(
    path_str: &str,
    adjustments: &serde_json::Value,
    is_raw: bool,
    settings: &AppSettings,
    app_handle: &AppHandle,
) -> Option<Arc<image::Rgb32FImage>> {
    (is_raw && !adjustments.is_null() && image_loader::ai_denoise_settings(adjustments).is_none())
        .then(|| {
            let tm = crate::image_processing::resolve_tonemapper_override(settings, is_raw);
            crate::color_noise_view::for_thumbnail(
                &app_handle.state::<DevelopSession>().color_noise_view,
                path_str,
                &get_all_adjustments_from_json(adjustments, is_raw, tm),
                adjustments,
                is_raw,
            )
        })
        .flatten()
}

/// Whether a thumbnail base cached for a photo (`entry`) serves a render of
/// the recipe whose base hash is `base_hash`: the same base, enough
/// resolution for its crop at `target_res`, and the mask source when the
/// recipe's masks need one.
fn base_reusable(
    entry: &crate::state::thumbnails::ThumbnailGeometryEntry,
    base_hash: u64,
    crop: Option<&Crop>,
    target_res: u32,
    needs_mask_source: bool,
) -> bool {
    let (cached_hash, _, scale, mask_source, _) = entry;
    let sufficient_resolution = crop
        .filter(|c| c.width > 0.0 && c.height > 0.0)
        .is_none_or(|c| {
            (c.width as f32 * *scale).max(c.height as f32 * *scale) >= target_res as f32 * 0.95
        });
    *cached_hash == base_hash
        && sufficient_resolution
        && (!needs_mask_source || mask_source.is_some())
}

/// The pixels of the base the saved thumbnail of the open photo `path_str`
/// will render from when its last render cached one it can reuse (a save
/// that changed no part of the base: an exposure or colour edit), instead
/// of the full decode (its retouched copy and warp at full resolution,
/// `memory_broker::THUMBNAIL_BYTES_PER_PIXEL`). The four such renders in
/// WBRK5 grew the app by 0 MB (G74/BRK6, review r1); the render still
/// flips, straightens and crops that base, which a tight crop keeps at up
/// to full resolution (review r3), so the caller counts it by its own
/// pixels. None, and the render counts its full estimate, for a recipe
/// that a new recipe's defaults complete or without a reusable base; also
/// for a render from the colour noise view's input, which reads the stored
/// preview proxy first (review r3).
pub(crate) fn open_photo_thumbnail_cached_base(
    path_str: &str,
    app_handle: &AppHandle,
) -> Option<u64> {
    let (source_path, sidecar_path) = parse_virtual_path(path_str);
    let metadata = thumbnail_metadata(&source_path, &sidecar_path)?;
    let adjustments = &metadata.adjustments;
    if adjustments.is_null() || crate::image_processing::is_new_recipe(adjustments) {
        return None;
    }
    let settings = crate::state::settings::current(app_handle);
    if colour_noise_input(
        path_str,
        adjustments,
        is_raw_file(&source_path),
        &settings,
        app_handle,
    )
    .is_some()
    {
        return None;
    }
    let target_res = settings.medium_thumbnail_resolution.unwrap_or(1280);
    let crop: Option<Crop> =
        serde_json::from_value(adjustments[geometry::CROP.name()].clone()).ok();
    let needs_mask_source = adjustments
        .get(masks::MASKS.name())
        .and_then(|m| serde_json::from_value::<Vec<MaskDefinition>>(m.clone()).ok())
        .unwrap_or_default()
        .iter()
        .any(MaskDefinition::requires_warped_image);
    let base_hash = crate::cache_utils::calculate_thumbnail_base_hash(adjustments);
    lock_recover(&app_handle.state::<ThumbnailState>().geometry_cache)
        .get(path_str, |entry| {
            base_reusable(
                entry,
                base_hash,
                crop.as_ref(),
                target_res,
                needs_mask_source,
            )
        })
        .map(|(_, base, ..)| u64::from(base.width()) * u64::from(base.height()))
}

/// The stored Standard proxy of the RAW `source` when it stands for a
/// photograph shown with `adjustments` in its own effective frame.
fn stored_proxy(
    source: &Path,
    adjustments: &serde_json::Value,
    settings: &crate::app_settings::AppSettings,
) -> Option<crate::preview_proxy::Proxy> {
    crate::preview_proxy::read_kind(
        source,
        crate::preview_proxy::ProxyKind::Standard,
        settings,
        Some(adjustments),
    )
}

/// A new recipe's plain decode (never edited, or a Reset's) cut to the
/// camera's crop of the frame the recipe asks for
/// (`camera_crop::initial_crop`, the rule of the GPU render), as its export
/// frames it. The crop is centred in the developed frame, so its share of
/// each side carries over to a reduced decode.
fn cut_to_camera_crop(
    image: DynamicImage,
    recipe: &serde_json::Value,
    source: &str,
) -> DynamicImage {
    let Some(crop) = rawtonic_engine::camera_crop::initial_crop(
        recipe,
        &crate::camera_crop::crops(Path::new(source)),
    ) else {
        return image;
    };
    cut_to_camera_frame(image, crop)
}

fn cut_to_camera_frame(
    image: DynamicImage,
    crop: rawtonic_engine::camera_crop::CameraCrop,
) -> DynamicImage {
    let share = |part: u32, margin: u32| part as f64 / (2 * margin + part) as f64;
    let (width, height) = (image.width(), image.height());
    let cut_width = ((width as f64 * share(crop.width, crop.x)).round() as u32).clamp(1, width);
    let cut_height = ((height as f64 * share(crop.height, crop.y)).round() as u32).clamp(1, height);
    image.crop_imm(
        (width - cut_width) / 2,
        (height - cut_height) / 2,
        cut_width,
        cut_height,
    )
}

/// A never-edited RAW's embedded JPEG framed as its export frames it: cut
/// to the camera's crop where the JPEG shows the whole frame
/// (`camera_crop::shows_crop`: a Fujifilm RAF's 3:2 JPEG of a 16:9 or 5:4
/// photo); Canon's and the EX2F's JPEGs are their crop already. The crops
/// are read through `file`, the mapping the JPEG came from, when given.
fn embedded_in_camera_crop(
    image: DynamicImage,
    source: &str,
    file: Option<&MappedRaw>,
) -> DynamicImage {
    let never_edited = serde_json::Value::Null;
    let crops = match file {
        Some(raw) => rawtonic_engine::camera_crop::crops_in(source, &raw.file, raw.stamp),
        None => crate::camera_crop::crops(Path::new(source)),
    };
    match rawtonic_engine::camera_crop::initial_crop(&never_edited, &crops) {
        Some(crop)
            if !rawtonic_engine::camera_crop::shows_crop(crop, image.width(), image.height()) =>
        {
            cut_to_camera_frame(image, crop)
        }
        _ => image,
    }
}

/// The thumbnail of `path_str` developed with `metadata`'s adjustments
/// (none: as a photograph never edited), as the Library shows it. Its
/// decoded base is cached under `cache_key` (a photograph's own thumbnails
/// use its path). A RAW is decoded for the decode variant of those
/// adjustments (a snapshot's or a virtual copy's may differ from the
/// photograph's), and its preview proxy only used when made for the same.
pub(crate) fn develop_thumbnail(
    path_str: &str,
    cache_key: &str,
    metadata: Option<ImageMetadata>,
    gpu_context: Option<&GpuContext>,
    preloaded_image: Option<PreloadedThumbnailSource<'_>>,
    app_handle: &AppHandle,
) -> anyhow::Result<DynamicImage> {
    develop_thumbnail_with_source(
        path_str,
        cache_key,
        metadata,
        gpu_context,
        preloaded_image,
        app_handle,
        &mut TileShows::default(),
    )
}

/// Extra knobs for [`develop_thumbnail_with_options`]: the defaults match
/// Library thumbnails; scope references ask for scope size, a chosen output
/// space (plus optional soft-proof space), optional AI mosaic denoiser, and a
/// real RAW develop rather than an embedded JPEG.
struct DevelopOptions {
    target_res: Option<u32>,
    output_space: Option<rawtonic_engine::output_color_space::OutputColorSpace>,
    proof_space: Option<rawtonic_engine::output_color_space::OutputColorSpace>,
    proof_warning: bool,
    allow_embedded_raw: bool,
    mosaic_denoise: Option<rawtonic_rawdecode::mosaic_denoise::MosaicDenoise>,
    /// A quick tile (`quick_tile`): rendered with this long side from the
    /// base of the exact one, without noise reduction.
    quick_edge: Option<u32>,
    /// Fail rather than decode the photograph: only from a kept base, the
    /// stored preview or the open photograph's render input. A base made
    /// from those is not kept: the exact tile that follows may have the full
    /// decode, and would take the kept one for its own.
    never_decode: bool,
}

impl Default for DevelopOptions {
    fn default() -> Self {
        Self {
            target_res: None,
            output_space: None,
            proof_space: None,
            proof_warning: false,
            allow_embedded_raw: true,
            mosaic_denoise: None,
            quick_edge: None,
            never_decode: false,
        }
    }
}

/// Develops `path_str` with `adjustments` at scope size (`SCOPE_PROXY_EDGE`)
/// into `space` (with optional `proof_space` and `proof_warning` matching
/// Develop's active Soft Proof transform) for a pinned scope reference (VSC2):
/// never uses an embedded camera JPEG when GPU rendering is available, applies
/// AI Denoise when the recipe uses it (`mosaic_denoise`), never sets clipping
/// warnings, and keeps its own base cache key so it never disturbs Library
/// thumbnails.
pub(crate) fn develop_scope_frame(
    path_str: &str,
    mut adjustments: serde_json::Value,
    space: rawtonic_engine::output_color_space::OutputColorSpace,
    proof_space: Option<rawtonic_engine::output_color_space::OutputColorSpace>,
    proof_warning: bool,
    mosaic_denoise: Option<rawtonic_rawdecode::mosaic_denoise::MosaicDenoise>,
    app_handle: &AppHandle,
) -> anyhow::Result<DynamicImage> {
    let gpu = crate::gpu_processing::get_or_init_gpu_context(
        &app_handle.state::<crate::state::gpu::GpuState>(),
        app_handle,
    )
    .ok();
    let (source, _) = parse_virtual_path(path_str);
    if adjustments.is_null() {
        adjustments = serde_json::json!({});
    }
    rawtonic_engine::recipe_frame::conform(&mut adjustments, &source);
    let _ = rawtonic_export::exif_processing::resolve_unresolved_lens(&mut adjustments, &source);
    let variant = crate::image_loader::decode_variant(&adjustments, &source.to_string_lossy());
    let ai_tag = rawtonic_engine::image_loader::ai_denoise_settings(&adjustments)
        .filter(|_| mosaic_denoise.is_some())
        .map(|ai| {
            format!(
                "\0ai:{}:{}:{}:{}",
                ai.version,
                ai.blend.to_bits(),
                ai.noise_scale.to_bits(),
                ai.fast
            )
        })
        .unwrap_or_default();
    let metadata = ImageMetadata {
        adjustments,
        ..Default::default()
    };
    let image = develop_thumbnail_with_options(
        path_str,
        &format!("{path_str}\0scope-ref\0{variant:?}{ai_tag}"),
        Some(metadata),
        gpu.as_ref(),
        None,
        app_handle,
        &mut TileShows::default(),
        DevelopOptions {
            target_res: Some(crate::scope_analytics::SCOPE_PROXY_EDGE),
            output_space: Some(space),
            proof_space,
            proof_warning,
            allow_embedded_raw: false,
            mosaic_denoise,
            quick_edge: None,
            never_decode: false,
        },
    )?;
    // CPU fallback (no GPU) may return a full-size sRGB image: cap to scope
    // size and carry into `space` (through `proof_space` when active).
    let (w, h) = crate::scope_analytics::proxy_size(image.width(), image.height());
    let image = if (w, h) != (image.width(), image.height()) {
        DynamicImage::ImageRgba8(image::imageops::resize(
            &image.to_rgba8(),
            w,
            h,
            image::imageops::FilterType::Triangle,
        ))
    } else {
        image
    };
    if gpu.is_none() {
        let srgb = rawtonic_engine::output_color_space::OutputColorSpace::Srgb;
        let proofed = match proof_space {
            Some(proof) if proof != srgb => {
                rawtonic_engine::scopes::convert_scope_frame(&image, srgb, proof)
            }
            _ => image,
        };
        let from = proof_space.unwrap_or(srgb);
        if from != space {
            Ok(rawtonic_engine::scopes::convert_scope_frame(
                &proofed, from, space,
            ))
        } else {
            Ok(proofed)
        }
    } else {
        Ok(image)
    }
}

#[allow(clippy::too_many_arguments)]
fn develop_thumbnail_with_source(
    path_str: &str,
    cache_key: &str,
    metadata: Option<ImageMetadata>,
    gpu_context: Option<&GpuContext>,
    preloaded_image: Option<PreloadedThumbnailSource<'_>>,
    app_handle: &AppHandle,
    shows: &mut TileShows,
) -> anyhow::Result<DynamicImage> {
    develop_thumbnail_with_options(
        path_str,
        cache_key,
        metadata,
        gpu_context,
        preloaded_image,
        app_handle,
        shows,
        DevelopOptions::default(),
    )
}

fn tile_recipe(
    source_path: &Path,
    is_raw: bool,
    has_proxy: bool,
    adjustments: &serde_json::Value,
) -> Option<serde_json::Value> {
    // A Library preset can be a saved edit without a lens mode. Use the
    // export's lens default with the edit's pinned versions, even without a proxy.
    if is_raw && saved_without_lens_mode(adjustments) {
        let mut recipe = adjustments.clone();
        let _ = rawtonic_export::exif_processing::prepare_recipe_lens(&mut recipe, source_path);
        return Some(recipe);
    }
    // Without a recipe, a proxy or user defaults, keep the embedded JPEG path.
    if crate::image_processing::is_new_recipe(adjustments)
        && (!adjustments.is_null()
            || (is_raw && has_proxy)
            || (rawtonic_engine::develop_defaults::follows_defaults(adjustments)
                && rawtonic_engine::develop_defaults::for_path(source_path).is_some()))
    {
        let mut recipe = if adjustments.is_null() {
            serde_json::json!({})
        } else {
            adjustments.clone()
        };
        let _ = rawtonic_export::normalize::normalize(
            &mut recipe,
            &rawtonic_export::normalize::RecipeSource::file(source_path),
            rawtonic_export::normalize::Bitmaps::None,
            rawtonic_export::normalize::Defaults::NewEdit(crate::camera_crop::apply_default),
        );
        return Some(recipe);
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn develop_thumbnail_with_options(
    path_str: &str,
    cache_key: &str,
    metadata: Option<ImageMetadata>,
    gpu_context: Option<&GpuContext>,
    preloaded_source: Option<PreloadedThumbnailSource<'_>>,
    app_handle: &AppHandle,
    shows: &mut TileShows,
    options: DevelopOptions,
) -> anyhow::Result<DynamicImage> {
    let gpu = app_handle.state::<crate::state::gpu::GpuState>();
    let (source_path, _) = parse_virtual_path(path_str);
    let source_path_str = source_path.to_string_lossy().to_string();
    let is_raw = is_raw_file(&source_path_str);

    let adjustments = metadata
        .as_ref()
        .map_or(serde_json::Value::Null, |m| m.adjustments.clone());
    // Where the render below cannot crop (no GPU): the cut to the camera's
    // crop of a new recipe's frame.
    let new_recipe = (is_raw && crate::image_processing::is_new_recipe(&adjustments))
        .then(|| adjustments.clone());

    let settings = crate::state::settings::current(app_handle);
    let always_decode_raw = settings.always_decode_raw_thumbnails.unwrap_or(false);

    // A preview proxy (preview_proxy.rs) develops the thumbnail like the
    // editor does, also for never-edited RAWs (RAW defaults and the camera's
    // lens data), so the Library and the placeholder show the edited look.
    // A film negative converts the full-resolution decode, as the editor and
    // the export do (the conversion is not linear: a reduced proxy or fast
    // decode would average transmittance before converting).
    let negative = rawtonic_engine::negative::is_active(&adjustments);
    // Validate any preloaded open-photo decode against the exact recipe
    // snapshot being rendered and keyed (a newer save may have toggled
    // Negative while this thumbnail job was queued).
    let preloaded_image = preloaded_source
        .filter(|src| preloaded_source_matches_snapshot(is_raw, src.raw_transmission, negative))
        .map(|src| src.image);
    // Skip the undenoised proxy when AI mosaic denoising is requested.
    let mut mosaic_denoise = options.mosaic_denoise;
    let use_ai_denoise = mosaic_denoise.is_some();
    let proxy = (is_raw
        && !negative
        && preloaded_image.is_none()
        && gpu_context.is_some()
        && !use_ai_denoise)
        .then(|| stored_proxy(&source_path, &adjustments, &settings))
        .flatten();
    let (metadata, adjustments) =
        if let Some(recipe) = tile_recipe(&source_path, is_raw, proxy.is_some(), &adjustments) {
            let mut meta = metadata.unwrap_or_default();
            meta.adjustments = recipe.clone();
            (Some(meta), recipe)
        } else {
            (metadata, adjustments)
        };
    // The open photograph's render input (`color_noise_view`: the export's
    // warp, edge-fringe pass and colour noise reduction at full resolution,
    // reduced): its thumbnail renders from it at Color 0 in place of the
    // warped preview proxy, as the Develop fit view. Not with AI Denoise:
    // the input was made from the denoised decode, the proxy stands for the
    // photograph without it.
    let color_noise = (gpu_context.is_some())
        .then(|| colour_noise_input(path_str, &adjustments, is_raw, &settings, app_handle))
        .flatten();
    let (proxy, color_noise) = match (proxy, color_noise) {
        (None, Some(input)) => match stored_proxy(&source_path, &adjustments, &settings) {
            Some(proxy) => (Some(proxy), Some(input)),
            None => (None, None),
        },
        (proxy, input) => (proxy, input),
    };
    let preloaded_image = preloaded_image.filter(|_| color_noise.is_none());
    // Read from the proxy that supplies the pixels, not from the file again
    // (a build may replace it meanwhile).
    let proxy_clamps = proxy.as_ref().is_some_and(|proxy| proxy.clamped);
    if options.allow_embedded_raw
        && is_raw
        && adjustments.is_null()
        && preloaded_image.is_none()
        && !always_decode_raw
        && let Some((preview, file)) = embedded_raw_preview_and_file(&source_path, &settings)
    {
        // With a preview proxy the tile is developed, not the camera's.
        *shows = if gpu_context.is_none() && lacks_graphics(&source_path, &adjustments, &settings) {
            TileShows::Stopgap
        } else {
            TileShows::CameraPicture
        };
        return Ok(embedded_in_camera_crop(
            preview,
            &source_path_str,
            Some(&file),
        ));
    }

    if let (Some(context), Some(meta)) = (gpu_context, metadata)
        && !meta.adjustments.is_null()
    {
        let luts = app_handle.state::<crate::state::luts::LutState>();
        let develop = app_handle.state::<DevelopSession>();
        let thumbnails = app_handle.state::<ThumbnailState>();
        let target_res = options
            .target_res
            .unwrap_or_else(|| settings.medium_thumbnail_resolution.unwrap_or(1280));

        let base_cache_hash = crate::cache_utils::calculate_thumbnail_base_hash(&meta.adjustments);
        // The base a proxy that clamps made is not the one its renewal makes.
        let base_cache_hash = if proxy_clamps {
            let mut hasher = DefaultHasher::new();
            base_cache_hash.hash(&mut hasher);
            "display-copy-clamps".hash(&mut hasher);
            hasher.finish()
        } else {
            base_cache_hash
        };
        let base_cache_hash = match &color_noise {
            Some(input) => {
                let mut hasher = DefaultHasher::new();
                base_cache_hash.hash(&mut hasher);
                (Arc::as_ptr(input) as usize).hash(&mut hasher);
                hasher.finish()
            }
            None => base_cache_hash,
        };

        let crop_data: Option<Crop> =
            serde_json::from_value(meta.adjustments[geometry::CROP.name()].clone()).ok();

        let mask_definitions: Vec<MaskDefinition> = meta
            .adjustments
            .get(masks::MASKS.name())
            .and_then(|m| serde_json::from_value(m.clone()).ok())
            .unwrap_or_default();
        let needs_mask_source = mask_definitions
            .iter()
            .any(MaskDefinition::requires_warped_image);

        #[allow(clippy::type_complexity)]
        let cached_base: Option<(
            Arc<DynamicImage>,
            f32,
            Option<ParametricMaskSource>,
            Option<(u32, u32)>,
        )> = {
            let mut cache = lock_recover(&thumbnails.geometry_cache);
            cache
                .get(cache_key, |entry| {
                    base_reusable(
                        entry,
                        base_cache_hash,
                        crop_data.as_ref(),
                        target_res,
                        needs_mask_source,
                    )
                })
                .map(|(_, img, scale, mask_source, decoded_size)| {
                    (Arc::clone(img), *scale, mask_source.clone(), *decoded_size)
                })
        };

        let (processing_base_arc, total_scale, mask_source, decoded_size) = if let Some(cached) =
            cached_base
        {
            cached
        } else {
            let mut raw_scale_factor = 1.0f32;

            let pristine_source = if let Some(img) = preloaded_image {
                Cow::Borrowed(img)
            } else if let Some(proxy) = &proxy {
                raw_scale_factor = proxy.image.width() as f32 / proxy.full_width.max(1) as f32;
                Cow::Borrowed(&proxy.image)
            } else if options.never_decode {
                anyhow::bail!("no base without a decode");
            } else {
                let vec_guard;
                let mapped = rawtonic_engine::file_io::read_file_mapped_with_metadata(&source_path)
                    .map(|(mmap, metadata)| {
                        let bytes: image_loader::SharedBytes = Arc::new(mmap);
                        (bytes, rawtonic_fs::FileStamp::from_metadata(&metadata))
                    });

                let file_slice: &[u8] = match &mapped {
                    Ok((mmap, _)) => (**mmap).as_ref(),
                    Err(e) => {
                        if preloaded_image.is_none() {
                            log::warn!("Fallback read for {}: {}", source_path_str, e);
                        }
                        let bytes = fs::read(&source_path).map_err(|io_err| {
                            anyhow::anyhow!(
                                "Fallback read failed for {}: {}",
                                source_path_str,
                                io_err
                            )
                        })?;
                        vec_guard = Some(bytes);
                        vec_guard.as_ref().unwrap()
                    }
                };

                let fast_dev = !use_ai_denoise && !negative;
                let denoise = mosaic_denoise.take();
                let decode = || {
                    image_loader::load_base_image_for_recipe(
                        file_slice,
                        &source_path_str,
                        fast_dev,
                        &settings,
                        None,
                        denoise,
                        &adjustments,
                    )
                };
                // The base look applied below reads the decode's mapping.
                let img = match &mapped {
                    Ok((mmap, stamp)) if is_raw => crate::baseline_exposure::decode_with_base_look(
                        &source_path_str,
                        mmap.clone(),
                        *stamp,
                        decode,
                    ),
                    _ => decode(),
                }?;

                if is_raw && fast_dev {
                    raw_scale_factor = crate::raw_processing::get_fast_demosaic_scale_factor(
                        file_slice,
                        img.width(),
                        img.height(),
                        rawtonic_engine::source_frame::effective(
                            &source_path_str,
                            rawtonic_engine::source_frame::requested(&adjustments),
                        ),
                    );
                }
                Cow::Owned(img)
            };

            let composite_image =
                retouched_base(&pristine_source, &adjustments, raw_scale_factor, is_raw)?;
            // A full decode's size places Lightroom masks still in their
            // imported form, as for exports (`lightroom_masks`).
            let decoded_size = (raw_scale_factor == 1.0).then(|| pristine_source.dimensions());

            // The scale of the warped image to the photograph.
            let mut warped_scale_factor = raw_scale_factor;
            let warped_image = match (&color_noise, &proxy) {
                (Some(input), Some(proxy)) => {
                    warped_scale_factor = input.width() as f32 / proxy.full_width.max(1) as f32;
                    Cow::Owned(DynamicImage::ImageRgb32F((**input).clone()))
                }
                _ => apply_geometry_warp(
                    composite_image,
                    &rawtonic_engine::negative::converted_base_recipe(&meta.adjustments),
                    is_raw,
                )
                .map_err(anyhow::Error::msg)?,
            };

            let blurred_image = crate::lens_blur::apply_lens_blur(warped_image, &meta.adjustments);

            let orientation_steps = meta.adjustments[geometry::ORIENTATION_STEPS.name()]
                .as_u64()
                .unwrap_or(0) as u8;
            let coarse_rotated_image = apply_coarse_rotation(blurred_image, orientation_steps);

            let (full_w, full_h) = coarse_rotated_image.dimensions();

            let mut processing_dim = target_res;
            if let Some(c) = &crop_data
                && c.width > 0.0
                && c.height > 0.0
            {
                let crop_max_dim_loaded = c.width.max(c.height) * warped_scale_factor as f64;
                let full_max_dim = full_w.max(full_h) as f64;
                if crop_max_dim_loaded > 0.0 {
                    processing_dim = ((target_res as f64 * full_max_dim / crop_max_dim_loaded)
                        .round() as u32)
                        .min(full_w.max(full_h));
                }
            }

            let (base, gpu_scale) = if full_w > processing_dim || full_h > processing_dim {
                let base = crate::image_processing::resample_f32_image(
                    &coarse_rotated_image,
                    processing_dim,
                    processing_dim,
                );
                let scale = if full_w > 0 {
                    base.width() as f32 / full_w as f32
                } else {
                    1.0
                };
                (base, scale)
            } else {
                (coarse_rotated_image.into_owned(), 1.0)
            };

            let total_scale = gpu_scale * warped_scale_factor;

            // Keep a separate sampling source before orientation/flip/crop and
            // lens blur. Its scale maps saved full-resolution picker coordinates
            // into this target file's reduced pixels, never the editor image.
            let mask_source = if needs_mask_source {
                let mut source = prepare_parametric_mask_source(
                    &pristine_source,
                    is_raw,
                    raw_scale_factor,
                    &meta.adjustments,
                )
                .map_err(anyhow::Error::msg)?;
                if source.image.width().max(source.image.height()) > target_res {
                    let reduced = crate::image_processing::downscale_f32_image_signed(
                        &source.image,
                        target_res,
                        target_res,
                    );
                    source = source.with_resized_image(reduced);
                }
                Some(source)
            } else {
                None
            };
            let base_arc = Arc::new(base);
            if !options.never_decode {
                let headroom = crate::memory_pressure::work_headroom().unwrap_or(0);
                let mut cache = lock_recover(&thumbnails.geometry_cache);
                let limit = crate::state::thumbnails::bases_limit(
                    crate::memory_pressure::total_memory(),
                    headroom,
                    cache.bytes(),
                );
                cache.insert(
                    cache_key.to_string(),
                    (
                        base_cache_hash,
                        Arc::clone(&base_arc),
                        total_scale,
                        mask_source.clone(),
                        decoded_size,
                    ),
                    limit,
                );
            }

            (base_arc, total_scale, mask_source, decoded_size)
        };

        let rotation_degrees = meta.adjustments[geometry::ROTATION.name()]
            .as_f64()
            .unwrap_or(0.0) as f32;
        let flip_horizontal = meta.adjustments[geometry::FLIP_HORIZONTAL.name()]
            .as_bool()
            .unwrap_or(false);
        let flip_vertical = meta.adjustments[geometry::FLIP_VERTICAL.name()]
            .as_bool()
            .unwrap_or(false);

        let keeps_negative =
            rawtonic_engine::recipe_versions::RenderVersion::of(&meta.adjustments).keeps_negative();
        // A quick tile's picture is reduced from the frame once and kept with
        // the base: reducing 31 at once slows the renders beside it.
        let small_frame = options.quick_edge.map(|edge| {
            let mut hasher = DefaultHasher::new();
            (edge, base_cache_hash, flip_horizontal, flip_vertical).hash(&mut hasher);
            (rotation_degrees.to_bits(), keeps_negative).hash(&mut hasher);
            meta.adjustments[geometry::CROP.name()]
                .to_string()
                .hash(&mut hasher);
            (edge, hasher.finish())
        });
        let kept_small = small_frame.and_then(|(_, frame)| {
            lock_recover(&thumbnails.geometry_cache).small(cache_key, frame)
        });
        // The rendered pixels and their scale to the photograph.
        let (cropped_preview, render_scale) = if let Some((_, small, scale)) = &kept_small {
            (Cow::Borrowed(&**small), *scale)
        } else {
            let flipped_image = apply_flip(
                Cow::Borrowed(&*processing_base_arc),
                flip_horizontal,
                flip_vertical,
            );
            let rotated_image = apply_rotation(flipped_image, rotation_degrees, keeps_negative);

            let scaled_crop_json = if let Some(c) = &crop_data {
                serde_json::to_value(Crop {
                    x: c.x * total_scale as f64,
                    y: c.y * total_scale as f64,
                    width: c.width * total_scale as f64,
                    height: c.height * total_scale as f64,
                })
                .unwrap_or(serde_json::Value::Null)
            } else {
                serde_json::Value::Null
            };

            let cropped = apply_crop(rotated_image, &scaled_crop_json);
            match small_frame {
                Some((edge, frame)) => {
                    let long = cropped.width().max(cropped.height());
                    let small = Arc::new(crate::image_processing::resample_f32_image(
                        cropped.as_ref(),
                        edge,
                        edge,
                    ));
                    let scale =
                        total_scale * small.width().max(small.height()) as f32 / long.max(1) as f32;
                    lock_recover(&thumbnails.geometry_cache).keep_small(
                        cache_key,
                        &processing_base_arc,
                        (frame, Arc::clone(&small), scale),
                    );
                    (Cow::Owned(Arc::unwrap_or_clone(small)), scale)
                }
                None => (cropped, total_scale),
            }
        };
        let (preview_w, preview_h) = cropped_preview.dimensions();
        let unscaled_crop_offset = crop_data.map_or((0.0, 0.0), |c| (c.x as f32, c.y as f32));

        // The photo's own size, from the oriented base at its scale.
        let (base_w, base_h) = processing_base_arc.dimensions();
        let (base_w, base_h) = if meta.adjustments[geometry::ORIENTATION_STEPS.name()]
            .as_u64()
            .unwrap_or(0)
            % 2
            == 1
        {
            (base_h, base_w)
        } else {
            (base_w, base_h)
        };
        let mask_geometry =
            crate::mask_generation::PhotoGeometry::from_adjustments(&meta.adjustments);
        let mask_geometry = match decoded_size {
            Some((width, height)) => mask_geometry.with_decoded_size(width, height),
            None => mask_geometry.with_photo_size(
                base_w as f64 / total_scale as f64,
                base_h as f64 / total_scale as f64,
            ),
        };
        let mask_bitmaps: Vec<Arc<MaskBitmap>> = mask_definitions
            .iter()
            .filter_map(|def| {
                crate::mask_generation::get_cached_or_generate_mask(
                    &develop,
                    def,
                    preview_w,
                    preview_h,
                    render_scale,
                    (
                        unscaled_crop_offset.0 * render_scale,
                        unscaled_crop_offset.1 * render_scale,
                    ),
                    &mask_geometry,
                    mask_source.as_ref(),
                )
                .transpose()
            })
            .collect::<std::result::Result<_, _>>()
            .map_err(anyhow::Error::msg)?;

        let tm_override = crate::image_processing::resolve_tonemapper_override(&settings, is_raw);
        let mut gpu_adjustments =
            get_all_adjustments_from_json(&meta.adjustments, is_raw, tm_override);
        // A film negative's measures belong to the converted positive (already
        // cropped in `cropped_preview`), not the scan. Otherwise: a preview's
        // decode measures, or a fast development's last full decode's.
        let positive_measures = negative.then(|| {
            rawtonic_engine::negative::positive_measures_of_frame(&cropped_preview, is_raw)
        });
        let measures =
            positive_measures.or_else(|| proxy.as_ref().and_then(|proxy| proxy.measures));
        crate::baseline_exposure::apply_base_look(
            &mut gpu_adjustments.global,
            &source_path_str,
            measures.as_ref(),
            crate::photo_library::library_of_str(&source_path_str).as_deref(),
        );
        gpu_adjustments.global.detail_scale = render_scale;
        if options.quick_edge.is_some() {
            // It works in pixels of the small picture and takes real colour
            // with it: without it the quick tile is nearer to the export
            // (notes: benchmark-results/copytile1-2026-12-26/PART4.md).
            gpu_adjustments.global.luma_noise_reduction = 0.0;
            gpu_adjustments.global.color_noise_reduction = 0.0;
        }
        if color_noise.is_some() {
            gpu_adjustments.global.color_noise_reduction = 0.0;
        }
        if let Some(space) = options.output_space {
            let (proof_code, proof_matrix, proof_inverse) = match options.proof_space {
                Some(proof) => {
                    let inv =
                        rawtonic_engine::output_color_space::invert(&proof.from_linear_srgb());
                    (
                        proof.shader_code() + 1,
                        rawtonic_engine::image_processing::gpu_mat3_from_rows(
                            proof.from_linear_srgb_f32(),
                        ),
                        rawtonic_engine::image_processing::gpu_mat3_from_rows(std::array::from_fn(
                            |r| std::array::from_fn(|c| inv[r][c] as f32),
                        )),
                    )
                }
                None => (
                    0,
                    rawtonic_engine::image_processing::GpuMat3::default(),
                    rawtonic_engine::image_processing::GpuMat3::default(),
                ),
            };
            let warning_code = u32::from(options.proof_space.is_some() && options.proof_warning);
            gpu_adjustments.global.output_space =
                [space.shader_code(), proof_code, warning_code, 0];
            gpu_adjustments.global.output_matrix =
                rawtonic_engine::image_processing::gpu_mat3_from_rows(space.from_linear_srgb_f32());
            gpu_adjustments.global.proof_matrix = proof_matrix;
            gpu_adjustments.global.proof_inverse = proof_inverse;
            gpu_adjustments.global.show_clipping = 0;
        }
        let lut_path = meta.adjustments[effects::LUT_PATH.into_name()].as_str();
        let lut = lut_path.and_then(|p| crate::lut_processing::get_or_load_lut(&luts, p).ok());

        let mut hasher = DefaultHasher::new();
        cache_key.hash(&mut hasher);
        meta.adjustments.to_string().hash(&mut hasher);
        options.output_space.hash(&mut hasher);
        options.proof_space.hash(&mut hasher);
        options.proof_warning.hash(&mut hasher);
        options.quick_edge.hash(&mut hasher);
        let unique_hash = hasher.finish();

        // Thumbnails follow every edit and share the editor's GPU lock. The
        // display variants keep many-layer recipes fast; exports stay exact.
        let render = |adjustments, check: Option<&gpu_processing::PreviewCheck>| {
            gpu_processing::process_and_get_dynamic_image_with_display_shader(
                context,
                &gpu,
                &develop,
                cropped_preview.as_ref(),
                unique_hash,
                gpu_processing::RenderRequest {
                    adjustments,
                    mask_bitmaps: &mask_bitmaps,
                    lut: lut.clone(),
                    roi: None,
                },
                gpu_processing::THUMBNAIL_CALLER,
                check,
            )
        };
        if options.quick_edge.is_some() {
            return render(gpu_adjustments, None).map_err(anyhow::Error::msg);
        }
        // A save may race the asynchronous scope check. Verify these
        // pixels before the cache sees them, including a save from a proxy.
        if options.output_space.is_none()
            && (preloaded_source.is_some()
                || color_noise.is_some()
                || lock_recover(
                    &app_handle
                        .state::<crate::app_state::AppState>()
                        .source
                        .original_image,
                )
                .as_ref()
                .is_some_and(|open| open.path == path_str))
        {
            return gpu
                .preview_recovery
                .thumbnail(
                    path_str,
                    Arc::new(meta.adjustments),
                    &gpu_adjustments,
                    |check| render(gpu_adjustments.clone(), Some(check)),
                )
                .map_err(anyhow::Error::msg);
        }
        return match render(gpu_adjustments, None) {
            Ok(processed_image) => Ok(processed_image),
            // Without its tone and colour the tile would be kept as the
            // edit's; it is made again on the next device.
            Err(error) if error.contains(rawtonic_runtime::gpu_memory::GPU_DEVICE_LOST) => {
                Err(anyhow::Error::msg(error))
            }
            // The same for any other failed render, shown until it works.
            Err(error) => {
                log::warn!("Thumbnail of {path_str} shown without its tone and colour: {error}");
                *shows = TileShows::Stopgap;
                Ok(cropped_preview.into_owned())
            }
        };
    }

    // Nothing of this decode would be kept for the exact tile, which needs no
    // render after it. Measured on 31 RAWs (Always Decode RAW, a paste undone):
    // decoding here as well showed the last one up to 1 s sooner at best, and
    // had the exact tiles 2.5 s later.
    if options.never_decode || (options.quick_edge.is_some() && is_raw) {
        anyhow::bail!("no camera picture without a decode");
    }
    if gpu_context.is_none() && lacks_graphics(&source_path, &adjustments, &settings) {
        *shows = TileShows::Stopgap;
    }
    let mut final_image = if let Some(img) = preloaded_image {
        rawtonic_engine::image_loader::composite_patches_on_source(img, &adjustments, is_raw)?
    } else {
        match read_file_mapped(&source_path) {
            Ok(mmap) => image_loader::load_and_composite(
                &mmap,
                &source_path_str,
                &adjustments,
                !negative,
                &settings,
                None,
            )?,
            Err(e) => {
                log::warn!("Fallback read for {}: {}", source_path_str, e);
                let bytes = fs::read(&source_path)?;
                image_loader::load_and_composite(
                    &bytes,
                    &source_path_str,
                    &adjustments,
                    !negative,
                    &settings,
                    None,
                )?
            }
        }
    };

    if adjustments.is_null() {
        let tm_override = crate::image_processing::resolve_tonemapper_override(&settings, is_raw);
        let use_agx = tm_override == Some(1);

        if use_agx {
            if !is_raw {
                final_image = crate::image_processing::apply_srgb_to_linear(final_image);
            }
            crate::image_processing::apply_cpu_agx_tonemap(&mut final_image);
        } else if is_raw {
            apply_cpu_default_raw_processing(&mut final_image);
        }
    }
    // Never edited (no recipe, or one normalized to the newest render
    // version above when no GPU renders it): PQ/HLG highlights roll off as
    // Develop and the export show them. Not under the AgX look, which
    // compresses them itself.
    let agx = crate::image_processing::resolve_tonemapper_override(&settings, is_raw) == Some(1);
    if !is_raw
        && !agx
        && (adjustments.is_null()
            || rawtonic_engine::recipe_versions::RenderVersion::of(&adjustments).hdr_rolloff())
        && let Some(headroom) = rawtonic_engine::hdr_source::headroom(&source_path_str)
    {
        rawtonic_engine::hdr_source::rolloff_image(&mut final_image, headroom);
    }
    if let Some(recipe) = new_recipe {
        final_image = cut_to_camera_crop(final_image, &recipe, &source_path_str);
    }

    let fallback_orientation_steps = adjustments[geometry::ORIENTATION_STEPS.name()]
        .as_u64()
        .unwrap_or(0) as u8;
    Ok(apply_coarse_rotation(Cow::Owned(final_image), fallback_orientation_steps).into_owned())
}

/// A small JPEG (at most `size` pixels on its long side) of a photograph that
/// is not in the library yet, for the import dialog's previews: a RAW's
/// smallest embedded camera preview that is at least `size / 2` pixels on its
/// short side, else its small TIFF thumbnail (no RAW decode); other images
/// decoded and scaled. Only a file without any of these is developed (fast
/// mode, as the library's thumbnails). Reads the file only: the JPEG of a
/// RAF, TIFF-based RAW, CR3, RW2 or ORF from its byte ranges alone
/// (`import_tile_image`),
/// anything else memory-mapped, or read into memory on a card
/// (`read_import_source`); never writes or caches anything. `None` when
/// nothing could be read, and for cloud placeholders (no download).
pub(crate) fn source_preview_jpeg(path: &Path, size: u32) -> Option<Vec<u8>> {
    let image = import_tile_image(path, size).or_else(|| source_preview_image(path, size))?;
    encode_thumbnail(&image, size).ok()
}

/// `source_preview_image` of a RAW whose tile JPEG the file's structure
/// gives (`preview_ranges::tile_preview`), or its small TIFF thumbnail
/// on a DNG. The range reader works on cards without mapping the file.
/// Libjpeg-turbo decodes JPEG tiles at the smallest DCT scale (k/8)
/// that still covers a `size` × `size` tile. An ORF's maker-note JPEG is decoded
/// and cut to the frame set in the camera as the full read does it, from
/// the bytes before its sensor data alone (`preview_ranges::orf_head`:
/// 1.6 of 18 MB, impv2-2026-12-06). `None` where the structure does not
/// give it or the JPEG does not decode; the caller reads as before.
fn import_tile_image(path: &Path, size: u32) -> Option<DynamicImage> {
    use rawtonic_engine::preview_ranges::{TilePixels, tile_preview};

    let (file, len) = open_import_raw(path)?;
    let (image, orientation) = match tile_preview(&file, len, size) {
        Some(tile) => {
            let image = match tile.pixels {
                TilePixels::Jpeg(jpeg) => decode_jpeg_covering(&jpeg, size)?,
                TilePixels::Tiff(image) => image,
            };
            (image, tile.orientation)
        }
        None => {
            let head = rawtonic_engine::preview_ranges::orf_head(&file, len)?;
            // rawler-free, but the slice parsers stay guarded as in the
            // full read (`catch_preview_panic`).
            std::panic::catch_unwind(|| image_loader::orf_embedded_image(&head.bytes))
                .ok()
                .flatten()?
        }
    };
    Some(match orientation {
        Some(o) if o > 1 => rawtonic_rawdecode::orientation::apply_orientation(
            image,
            rawler::Orientation::from_u16(o),
        ),
        _ => image,
    })
}

/// The most pixels a tile's JPEG may have for `decode_jpeg_covering`: the
/// `image` decoder's default limit of 512 MiB decoded (RGB), which the full
/// read decodes such a JPEG under.
const MAX_TILE_JPEG_PIXELS: usize = (512 << 20) / 3;

/// Whether `decode_jpeg_covering` decodes a JPEG of `header`: a baseline
/// (sequential) JPEG in RGB or grey of at most `MAX_TILE_JPEG_PIXELS`, as a
/// camera writes its previews. Anything else (lossless, CMYK, progressive:
/// libjpeg keeps a progressive JPEG's coefficients at full size whatever the
/// scale, and has no scan limit by default) is left to the full read and
/// its decoder's limits, so a crafted RAW in a folder opened for import cannot
/// make the grid allocate more than before.
fn decodes_as_tile(header: &turbojpeg::DecompressHeader) -> bool {
    !header.is_lossless
        && !header.is_progressive
        && header.width > 0
        && header.height > 0
        && header
            .width
            .checked_mul(header.height)
            .is_some_and(|pixels| pixels <= MAX_TILE_JPEG_PIXELS)
        && !matches!(
            header.colorspace,
            turbojpeg::Colorspace::CMYK | turbojpeg::Colorspace::YCCK
        )
}

/// Whether `jpeg` holds one scan (one SOS marker after its header
/// segments), as a camera's baseline preview does. libjpeg keeps the
/// coefficients of a JPEG written in several scans (progressive, or
/// sequential with its components in separate scans) at full size whatever
/// the decode's scale; such JPEGs are left to the full read.
fn single_scan(jpeg: &[u8]) -> bool {
    if !jpeg.starts_with(&[0xFF, 0xD8]) {
        return false;
    }
    // Header segments up to the first scan, by their lengths (an EXIF
    // thumbnail inside APP1 is skipped with it).
    let mut at = 2;
    loop {
        match jpeg.get(at..at + 4) {
            Some([0xFF, 0xFF, ..]) => at += 1,
            Some([0xFF, 0xDA, high, low]) => {
                at += 2 + usize::from(u16::from_be_bytes([*high, *low]));
                break;
            }
            Some([0xFF, marker, high, low]) if !matches!(marker, 0xD8 | 0xD9) => {
                at += 2 + usize::from(u16::from_be_bytes([*high, *low]));
            }
            _ => return false,
        }
    }
    // In entropy-coded data 0xFF is followed by 0x00 (stuffed) or a
    // restart marker; any other marker before the end is another scan's
    // tables or the scan itself.
    let mut data = jpeg.get(at..).unwrap_or_default().iter();
    while let Some(&byte) = data.next() {
        if byte != 0xFF {
            continue;
        }
        match data.as_slice().first() {
            Some(0x00 | 0xD0..=0xD7 | 0xFF) => {}
            Some(0xD9) | None => return true,
            Some(_) => return false,
        }
    }
    true
}

/// `jpeg` decoded to RGB by libjpeg-turbo at the smallest DCT scale (k/8)
/// whose image still covers its fit into a `size` × `size` square (at full
/// size when that is smaller); `None` for a JPEG it does not decode
/// (`decodes_as_tile`, `single_scan`).
fn decode_jpeg_covering(jpeg: &[u8], size: u32) -> Option<DynamicImage> {
    let header = turbojpeg::read_header(jpeg).ok()?;
    decode_tile_jpeg(jpeg, &header, size, false)
}

fn decode_tile_jpeg(
    jpeg: &[u8],
    header: &turbojpeg::DecompressHeader,
    size: u32,
    exact_aspect: bool,
) -> Option<DynamicImage> {
    if !decodes_as_tile(header) || !single_scan(jpeg) {
        return None;
    }
    let (width, height) = (header.width as f64, header.height as f64);
    let fit = (f64::from(size) / width).min(f64::from(size) / height);
    let want = ((width * fit).ceil() as u32, (height * fit).ceil() as u32);
    let factor =
        crate::embedded_still::decode_scale((header.width as u32, header.height as u32), want);
    let scaled = header.scaled(factor);
    // Rounding a partial DCT block up can change the final tile by one
    // pixel. Library cache entries must keep their original dimensions.
    if exact_aspect && scaled.width * header.height != scaled.height * header.width {
        return None;
    }
    let mut decompressor = turbojpeg::Decompressor::new().ok()?;
    decompressor.set_scaling_factor(factor).ok()?;
    let mut pixels = vec![0u8; 3 * scaled.width * scaled.height];
    decompressor
        .decompress(
            jpeg,
            turbojpeg::Image {
                pixels: &mut pixels[..],
                width: scaled.width,
                pitch: 3 * scaled.width,
                height: scaled.height,
                format: turbojpeg::PixelFormat::RGB,
            },
        )
        .ok()?;
    image::RgbImage::from_raw(scaled.width as u32, scaled.height as u32, pixels)
        .map(DynamicImage::ImageRgb8)
}

/// A photograph to import, as the import dialog's previews read it.
enum ImportSource {
    /// Memory-mapped: only the parts a preview needs are read.
    Mapped(memmap2::Mmap),
    /// Read into memory.
    Read(Vec<u8>),
}

impl ImportSource {
    /// The file as a buffer rawler reads in place
    /// (`RawSource::new_from_shared`): mapped, only the parts a step looks at
    /// are read from the disk or share, not a copy of every byte.
    fn into_shared(self) -> image_loader::SharedBytes {
        match self {
            Self::Mapped(map) => std::sync::Arc::new(map),
            Self::Read(bytes) => std::sync::Arc::new(bytes),
        }
    }
}

impl std::ops::Deref for ImportSource {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        match self {
            Self::Mapped(map) => map,
            Self::Read(bytes) => bytes,
        }
    }
}

/// Whether a photograph to import is read into memory rather than mapped:
/// on a memory card or other removable medium (`Medium::Card`) a card
/// pulled while a memory map of it is read raises SIGBUS and kills the app,
/// where a read only fails. Costs a full read of the file per preview there.
fn read_import_into_memory(path: &Path) -> bool {
    rawtonic_ingest::batch::source_medium(path) == rawtonic_ingest::batch::Medium::Card
}

/// Reads the photograph at `path` ahead of a decode that reads all of it
/// (`file_io::prefetch`: over a share faster than the mapping's page
/// faults), except on a card, whose files are read into memory or mapped
/// as they are decoded. Stops once `cancel` (the decode's) is cancelled or
/// the returned guard is dropped (the decode is over, done or failed).
#[must_use = "the read-ahead stops when the guard is dropped"]
pub(crate) fn read_ahead_for_decode(
    path: &Path,
    cancel: Option<rawtonic_runtime::CancelToken>,
) -> ReadAhead {
    let over = Arc::new(std::sync::atomic::AtomicBool::new(false));
    if !read_import_into_memory(path) {
        let done = over.clone();
        rawtonic_engine::file_io::prefetch_until(path, move || {
            done.load(Ordering::Relaxed)
                || cancel.as_ref().is_some_and(|cancel| cancel.is_cancelled())
        });
    }
    ReadAhead(over)
}

/// Ends `read_ahead_for_decode`'s reads when dropped.
pub(crate) struct ReadAhead(Arc<std::sync::atomic::AtomicBool>);

impl Drop for ReadAhead {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// A photograph to import for `source_preview_jpeg`, `source_large_preview_jpeg`
/// and `source_capture_info`: read into memory on a card, mapped elsewhere
/// (as `read_file_mapped`: refusing missing, empty or locked files).
fn read_import_source(path: &Path) -> Option<ImportSource> {
    if !read_import_into_memory(path) {
        return read_file_mapped(path).ok().map(ImportSource::Mapped);
    }
    let file = fs::File::open(path).ok()?;
    if !file.metadata().ok()?.is_file() || file.try_lock_shared().is_err() {
        return None;
    }
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut &file, &mut bytes).ok()?;
    (!bytes.is_empty()).then_some(ImportSource::Read(bytes))
}

/// `source_preview_jpeg`'s image before scaling.
fn source_preview_image(path: &Path, size: u32) -> Option<DynamicImage> {
    if !path.is_file() || is_cloud_placeholder(path) {
        return None;
    }
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let file = read_import_source(path)?.into_shared();
        quick_source_preview(&file, path, size).or_else(|| {
            let path_str = path.to_string_lossy();
            // Developed: every byte is read, ahead of the mapping's faults,
            // and the decode's facts read the same buffer.
            let _read_ahead = read_ahead_for_decode(path, None);
            let mut image =
                rawtonic_rawdecode::capture_info::with_held_source(&path_str, file.clone(), || {
                    image_loader::load_and_composite(
                        (*file).as_ref(),
                        &path_str,
                        &serde_json::Value::Null,
                        true,
                        &AppSettings::default(),
                        None,
                    )
                })
                .ok()?;
            if is_raw_file(path) {
                apply_cpu_default_raw_processing(&mut image);
            }
            Some(image)
        })
    }))
    .ok()
    .flatten()
}

/// Open a local RAW for the bounded, read-only import preview probes.
fn open_import_raw(path: &Path) -> Option<(fs::File, u64)> {
    if !path.is_file() || is_cloud_placeholder(path) || !is_raw_file(path) {
        return None;
    }
    let file = fs::File::open(path).ok()?;
    let len = file.metadata().ok().filter(|m| m.is_file())?.len();
    // Refused like `read_file_mapped`: empty or locked files.
    if len == 0 || file.try_lock_shared().is_err() {
        return None;
    }
    Some((file, len))
}

const MIN_VIEWABLE_PREVIEW_LONG_SIDE: u32 = 1280;

/// The fitted import loupe prefers the camera JPEG read directly from its
/// container. Small, unusable or unlocated previews take the full-read path.
pub(crate) fn source_loupe_jpeg(path: &Path, max_size: u32) -> Option<Vec<u8>> {
    open_import_raw(path)
        .and_then(|(file, len)| {
            rawtonic_engine::preview_ranges::loupe_preview(
                &file,
                len,
                max_size.min(MIN_VIEWABLE_PREVIEW_LONG_SIDE),
            )
        })
        .map(|preview| preview.jpeg)
        .or_else(|| source_large_preview_jpeg(path, max_size))
}

/// Full-source large preview, also used by the face analysis. A RAW's
/// viewable camera JPEG is passed through with orientation stored in EXIF.
/// JPEG files are passed through as well. Other previews are decoded and
/// scaled to at most `max_size` pixels on the long side. Reads the file only.
pub(crate) fn source_large_preview_jpeg(path: &Path, max_size: u32) -> Option<Vec<u8>> {
    if !path.is_file() || is_cloud_placeholder(path) {
        return None;
    }
    // Below this an embedded JPEG is a thumbnail, not a viewable preview.
    let viewable = max_size.min(MIN_VIEWABLE_PREVIEW_LONG_SIDE);
    let passthrough = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let bytes = read_import_source(path)?;
        let jpeg = if is_raw_file(path) {
            image_loader::priority_embedded_jpeg(&bytes)?
        } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
            bytes.to_vec()
        } else {
            return None;
        };
        let (width, height) =
            image::ImageReader::with_format(Cursor::new(&jpeg), image::ImageFormat::Jpeg)
                .into_dimensions()
                .ok()?;
        (width.max(height) >= viewable).then_some(jpeg)
    }))
    .ok()
    .flatten();
    passthrough.or_else(|| {
        let image = source_preview_image(path, max_size)?;
        // Scaled down to the view, never up.
        encode_thumbnail(&image, max_size.min(image.width().max(image.height()))).ok()
    })
}

/// How the import dialog's 100 % view of a photograph was made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum FullSizeSource {
    /// The camera's embedded JPEG: it has (nearly) the sensor's size.
    Embedded,
    /// The RAW rendered at its full size as the app shows it unedited
    /// (`render`): the camera's JPEG is smaller.
    Decoded,
    /// A JPEG or other image file: its own pixels.
    File,
}

/// An embedded JPEG counts as full size from this share of the sensor's
/// long side: below it a 100 % view would be an upscale, not a focus check.
pub(crate) const FULL_SIZE_SHARE: f64 = 0.95;

/// Whether an embedded JPEG `jpeg_long` pixels long is a full-size view of
/// a sensor `sensor_long` pixels long (`FULL_SIZE_SHARE`); with no sensor
/// size known it is not.
pub(crate) fn embedded_is_full_size(jpeg_long: u32, sensor_long: Option<u32>) -> bool {
    sensor_long.is_some_and(|sensor| f64::from(jpeg_long) >= f64::from(sensor) * FULL_SIZE_SHARE)
}

/// The import dialog's 100 % view of a photograph not in the library yet,
/// as a JPEG and how it was made: a RAW's largest embedded JPEG when it is
/// full size (`embedded_is_full_size`), else the RAW rendered at full size
/// by `render` (from the bytes read here; the app's render of an unedited
/// photograph); a JPEG file's own bytes; another image decoded. Reads the
/// file only; nothing is written or cached.
pub(crate) fn source_full_size_jpeg(
    path: &Path,
    render: &dyn Fn(&[u8]) -> Option<DynamicImage>,
) -> Option<(Vec<u8>, FullSizeSource)> {
    let embedded = std::panic::catch_unwind(|| {
        let ext = path.extension()?;
        let nef = ext.eq_ignore_ascii_case("nef");
        if !nef && !ext.eq_ignore_ascii_case("cr3") {
            return None;
        }
        let (mut file, len) = open_import_raw(path)?;
        if nef {
            return rawtonic_engine::preview_ranges::nef_full_size_preview(
                &file,
                len,
                |jpeg, sensor| embedded_is_full_size(jpeg, Some(sensor)),
            );
        }
        rawtonic_engine::file_io::set_read_ahead(&file, false);
        let header = rawtonic_ingest::capture::canon_header(&mut file, len, true)?;
        let header: image_loader::SharedBytes = Arc::new(header);
        full_size_embedded(&header)
    })
    .ok()
    .flatten();
    embedded
        .map(|jpeg| (jpeg, FullSizeSource::Embedded))
        .or_else(|| source_full_size_jpeg_whole(path, render))
}

fn source_full_size_jpeg_whole(
    path: &Path,
    render: &dyn Fn(&[u8]) -> Option<DynamicImage>,
) -> Option<(Vec<u8>, FullSizeSource)> {
    if !path.is_file() || is_cloud_placeholder(path) {
        return None;
    }
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let file = read_import_source(path)?.into_shared();
        let bytes: &[u8] = (*file).as_ref();
        if !is_raw_file(path) {
            if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
                return Some((bytes.to_vec(), FullSizeSource::File));
            }
            let image = quick_source_preview(&file, path, u32::MAX)?;
            return Some((encode_full_size(&image)?, FullSizeSource::File));
        }
        if let Some(jpeg) = full_size_embedded(&file) {
            return Some((jpeg, FullSizeSource::Embedded));
        }
        // The render reads all of the file: from a network share, ahead of
        // the mapping's page faults (`file_io::prefetch`). A card's file is
        // in memory already. The base look's by-path facts read the same
        // buffer instead of the file again.
        if !read_import_into_memory(path) {
            rawtonic_engine::file_io::prefetch(path);
        }
        let started = std::time::Instant::now();
        let held = path.to_string_lossy();
        let image =
            rawtonic_rawdecode::capture_info::with_held_source(&held, file.clone(), || {
                render(bytes)
            })?;
        let rendered = started.elapsed();
        let jpeg = encode_full_size(&image)?;
        log::info!(
            "Import 100 % view of {}: rendered in {} ms, encoded in {} ms",
            path.display(),
            rendered.as_millis(),
            (started.elapsed() - rendered).as_millis()
        );
        Some((jpeg, FullSizeSource::Decoded))
    }))
    .ok()
    .flatten()
}

fn full_size_embedded(file: &image_loader::SharedBytes) -> Option<Vec<u8>> {
    let bytes: &[u8] = (**file).as_ref();
    let source = rawler::rawsource::RawSource::new_from_shared(file.clone());
    let params = rawler::decoders::RawDecodeParams::default();
    let decoder = rawler::get_decoder(&source).ok();
    // The sensor's size and orientation, from the RAW's header only.
    let raw = decoder
        .as_ref()
        .and_then(|decoder| decoder.raw_image(&source, &params, true).ok());
    let sensor_long = raw.as_ref().map(|raw| {
        let (w, h) = raw
            .crop_area
            .map_or((raw.width, raw.height), |area| (area.d.w, area.d.h));
        u32::try_from(w.max(h)).unwrap_or(u32::MAX)
    });
    if let Some(jpeg) = image_loader::priority_embedded_jpeg(bytes)
        && let Ok((w, h)) =
            image::ImageReader::with_format(Cursor::new(&jpeg), image::ImageFormat::Jpeg)
                .into_dimensions()
        && embedded_is_full_size(w.max(h), sensor_long)
    {
        return Some(jpeg);
    }
    // A full-size JPEG the file format keeps apart (CR3's first track):
    // decoded, turned upright as the RAW and encoded again.
    if let (Some(decoder), Some(raw)) = (&decoder, &raw)
        && let Ok(Some(image)) = decoder.full_image(&source, &params)
        && embedded_is_full_size(image.width().max(image.height()), sensor_long)
    {
        let image = rawtonic_rawdecode::orientation::apply_orientation(image, raw.orientation);
        return encode_full_size(&image);
    }
    None
}

/// The width and height of a photograph from its file (read in place), if
/// it tells.
pub(crate) type SizeOfBytes<'a> = dyn Fn(&image_loader::SharedBytes) -> Option<(u32, u32)> + 'a;

/// The size of a RAW's import 100 % view (`source_full_size_jpeg`), from
/// its header and embedded JPEG only, without decoding it: a full-size
/// embedded JPEG's size, else `render_size` (the size the RAW renders at,
/// `export_processing::unedited_size`; a CR3's full-size track has the
/// camera's framing too). What the large view enlarges its preview to while
/// those pixels are made, so they replace it in place. None for other files
/// (their 100 % view is their own pixels, shown at once) or unreadable ones.
pub(crate) fn source_full_size_dimensions(
    path: &Path,
    render_size: &SizeOfBytes,
) -> Option<(u32, u32)> {
    if !is_raw_file(path) || !path.is_file() || is_cloud_placeholder(path) {
        return None;
    }
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let file = read_import_source(path)?.into_shared();
        let source = rawler::rawsource::RawSource::new_from_shared(file.clone());
        let params = rawler::decoders::RawDecodeParams::default();
        let sensor_long = rawler::get_decoder(&source)
            .ok()
            .and_then(|decoder| decoder.raw_image(&source, &params, true).ok())
            .map(|raw| {
                let (w, h) = raw
                    .crop_area
                    .map_or((raw.width, raw.height), |area| (area.d.w, area.d.h));
                u32::try_from(w.max(h)).unwrap_or(u32::MAX)
            });
        if let Some(jpeg) = image_loader::priority_embedded_jpeg((*file).as_ref())
            && let Ok((w, h)) =
                image::ImageReader::with_format(Cursor::new(&jpeg), image::ImageFormat::Jpeg)
                    .into_dimensions()
            && embedded_is_full_size(w.max(h), sensor_long)
        {
            return Some((w, h));
        }
        render_size(&file)
    }))
    .ok()
    .flatten()
}

/// A full-size view as a JPEG of high quality (a focus check must not show
/// compression blocks; full chroma, so colour edges stay as rendered).
/// libjpeg-turbo: about 2–2.5× faster than the `image` crate's encoder at
/// 24–81 MP (notes: benchmark-results/impd3-import-100-2026-11-08).
pub(crate) fn encode_full_size(image: &DynamicImage) -> Option<Vec<u8>> {
    let rgb = image.to_rgb8();
    let mut compressor = turbojpeg::Compressor::new().ok()?;
    compressor.set_quality(92).ok()?;
    compressor.set_subsamp(turbojpeg::Subsamp::None).ok()?;
    compressor
        .compress_to_vec(turbojpeg::Image {
            pixels: rgb.as_raw().as_slice(),
            width: rgb.width() as usize,
            pitch: rgb.width() as usize * 3,
            height: rgb.height() as usize,
            format: turbojpeg::PixelFormat::RGB,
        })
        .ok()
}

/// What the import dialog's large view shows under a photograph: ISO,
/// shutter speed, aperture and focal length as the camera wrote them. Read
/// from the file only (nothing is cached beside it); empty fields when the
/// file has no such metadata.
#[derive(Debug, Default, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceCaptureInfo {
    pub iso: Option<String>,
    pub exposure: Option<String>,
    pub aperture: Option<String>,
    pub focal_length: Option<String>,
}

pub(crate) fn source_capture_info(path: &Path) -> SourceCaptureInfo {
    let exif = std::panic::catch_unwind(|| {
        let (mut file, len) = open_import_raw(path)?;
        rawtonic_export::exif_processing::import_header_exif(&file, len).or_else(|| {
            rawtonic_engine::file_io::set_read_ahead(&file, false);
            let header = rawtonic_ingest::capture::canon_header(&mut file, len, false)?;
            let exif = crate::exif_processing::read_exif_data_from_shared(
                &path.to_string_lossy(),
                Arc::new(header),
            );
            (!exif.is_empty()).then_some(exif)
        })
    })
    .ok()
    .flatten();
    exif.map_or_else(
        || source_capture_info_whole(path),
        format_source_capture_info,
    )
}

fn source_capture_info_whole(path: &Path) -> SourceCaptureInfo {
    if !path.is_file() || is_cloud_placeholder(path) {
        return SourceCaptureInfo::default();
    }
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let file = read_import_source(path)?.into_shared();
        let exif =
            crate::exif_processing::read_exif_data_from_shared(&path.to_string_lossy(), file);
        Some(format_source_capture_info(exif))
    }))
    .ok()
    .flatten()
    .unwrap_or_default()
}

fn format_source_capture_info(
    exif: std::collections::HashMap<String, String>,
) -> SourceCaptureInfo {
    let field = |keys: &[&str]| {
        keys.iter()
            .filter_map(|key| exif.get(*key))
            .map(|value| value.trim().trim_matches('"').trim().to_string())
            .find(|value| !value.is_empty() && value != "0")
    };
    let number = |value: String| {
        value
            .split(|c: char| !(c.is_ascii_digit() || c == '.'))
            .find(|part| !part.is_empty())
            .and_then(|part| part.parse::<f64>().ok())
            .filter(|v| *v > 0.0)
    };
    let trim = |v: f64| {
        let text = format!("{:.1}", v);
        text.trim_end_matches(".0").to_string()
    };
    SourceCaptureInfo {
        iso: field(&["PhotographicSensitivity", "ISOSpeed", "ISOSpeedRatings"])
            .and_then(number)
            .map(|v| format!("ISO {}", v.round())),
        exposure: field(&["ExposureTime"]).map(|value| {
            let value = value.trim_end_matches(" s").trim_end_matches("s").trim();
            format!("{value} s")
        }),
        aperture: field(&["FNumber", "ApertureValue"])
            .and_then(number)
            .map(|v| format!("f/{}", trim(v))),
        focal_length: field(&["FocalLength"])
            .and_then(number)
            .map(|v| format!("{} mm", trim(v))),
    }
}

/// `source_preview_jpeg`'s previews that need no develop.
fn quick_source_preview(
    file: &image_loader::SharedBytes,
    path: &Path,
    size: u32,
) -> Option<DynamicImage> {
    let bytes: &[u8] = (**file).as_ref();
    let orient = |image: DynamicImage, orientation: Option<u16>| match orientation {
        Some(o) if o > 1 => rawtonic_rawdecode::orientation::apply_orientation(
            image,
            rawler::Orientation::from_u16(o),
        ),
        _ => image,
    };
    let jpeg =
        |data: &[u8]| image::load_from_memory_with_format(data, image::ImageFormat::Jpeg).ok();
    if rawtonic_engine::heif::is_heif(bytes) {
        // The OS decoder's embedded thumbnail or scaled decode, oriented.
        return rawtonic_engine::heif::preview(bytes, size);
    }
    if !is_raw_file(path) {
        let image = image::ImageReader::new(Cursor::new(bytes))
            .with_guessed_format()
            .ok()?
            .decode()
            .ok()?;
        return Some(orient(image, image_loader::exif_orientation(bytes)));
    }
    let small_enough = |data: &&[u8]| {
        image::ImageReader::with_format(Cursor::new(*data), image::ImageFormat::Jpeg)
            .into_dimensions()
            .is_ok_and(|(w, h)| w.min(h) >= size / 2)
    };
    // Candidates come largest first: take the smallest that suffices.
    if let Some(image) = image_loader::tiff_jpeg_previews(bytes)
        .and_then(|mut previews| previews.rfind(small_enough))
        .and_then(jpeg)
    {
        return Some(orient(image, image_loader::exif_orientation(bytes)));
    }
    if let Some(data) = image_loader::raf_embedded_jpeg(bytes)
        && let Some(image) = jpeg(data)
    {
        return Some(orient(image, image_loader::exif_orientation(data)));
    }
    // A DNG without a JPEG preview (DNG Converter's "None") still has its
    // small uncompressed thumbnail as the first image.
    let small_tiff = image::ImageReader::with_format(Cursor::new(bytes), image::ImageFormat::Tiff)
        .into_dimensions()
        .is_ok_and(|(w, h)| w.max(h) <= 1024);
    if small_tiff
        && let Ok(image) = image::load_from_memory_with_format(bytes, image::ImageFormat::Tiff)
    {
        return Some(orient(image, image_loader::exif_orientation(bytes)));
    }
    image_loader::safe_embedded_preview_fallback_shared(file.clone(), &path.to_string_lossy())
}

pub(crate) fn encode_thumbnail(image: &DynamicImage, target_width: u32) -> Result<Vec<u8>> {
    encode_tile(&crate::image_processing::resample_display_image(
        image,
        target_width,
        target_width,
    ))
}

/// The grid's small and medium tiles of `image` as JPEGs (the small one
/// reduced from the medium one, `resample_display_pair`).
fn encode_tiles(image: &DynamicImage, settings: &AppSettings) -> Result<(Vec<u8>, Vec<u8>)> {
    let (medium, small) = crate::image_processing::resample_display_pair(
        image,
        settings.medium_thumbnail_resolution.unwrap_or(1280),
        settings.small_thumbnail_resolution.unwrap_or(480),
    );
    Ok((encode_tile(&small)?, encode_tile(&medium)?))
}

fn encode_tile(thumbnail: &DynamicImage) -> Result<Vec<u8>> {
    let mut buf = Cursor::new(Vec::new());
    let mut encoder = JpegEncoder::new_with_quality(&mut buf, 75);
    encoder.encode_image(&thumbnail.to_rgb8())?;
    Ok(buf.into_inner())
}

fn cache_thumbnail(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut writer = rawtonic_fs::AtomicWriter::new(path)?;
    writer.write_all(bytes)?;
    writer.commit_regenerable_cache()
}

/// Camera pixels depend on the source and orientation decoder, not the RAW
/// renderer. This key is written only after an embedded preview was decoded.
/// Bump `embedded-raw-orientation-v1` when preview extraction or orientation
/// changes: RAW ENGINE_VERSION intentionally does not invalidate these pixels.
fn embedded_thumbnail_hash(path_str: &str) -> Option<String> {
    let (source, _) = parse_virtual_path(path_str);
    if !is_raw_file(&source) {
        return None;
    }
    let (label, mtime) = label_and_mtime(path_str, &source);
    let mut hash = blake3::Hasher::new();
    hash.update(label.as_bytes());
    hash.update(&mtime?.to_le_bytes());
    hash.update(b"embedded-raw-orientation-v1");
    // Cut to the camera's crop where the JPEG shows the whole frame
    // (`embedded_in_camera_crop`; Fujifilm aspect ratios, 2026-11-19).
    hash.update(b"\0embedded-camera-crop-v1");
    Some(hash.finalize().to_hex().to_string())
}

fn preferred_thumbnail_hash<'a>(
    directory: &Path,
    developed: &'a str,
    embedded: Option<&'a str>,
    allowed: bool,
) -> &'a str {
    embedded
        .filter(|hash| {
            allowed
                && directory.join(format!("{hash}_small.jpg")).is_file()
                && directory.join(format!("{hash}_medium.jpg")).is_file()
        })
        .unwrap_or(developed)
}

/// The keys a tile of `path_str` may have been cached under, newest
/// first: before bright light kept its colour, before renderVersion 25's path to white, before colorNoiseVersion 12, before renderVersion 22's base colour, before renderVersion 21's source gamut, before the PQ/HLG roll-off, before ORF maker-note previews, before camera identities, with its display copy renewed (the lookup cannot tell), while its proxy still clamped, then before any.
fn older_tile_keys(path_str: &str, adjustments_bytes: &[u8]) -> Vec<String> {
    let engine = crate::preview_proxy::ENGINE_VERSION;
    let mut keys = older_tile_keys_of_engine(path_str, adjustments_bytes, engine);
    // An unavailable original may have only its last saved tile. Include
    // both the pre-translation key and, for presets, the pre-lens key.
    if let Ok(recipe) = serde_json::from_slice::<serde_json::Value>(adjustments_bytes)
        && !rawtonic_engine::image_processing::is_new_recipe(&recipe)
        && let Some(key) = thumbnail_hash_for_engine(path_str, adjustments_bytes, engine)
    {
        let before = with_preset_lens_key(path_str, &recipe, key.clone());
        if key != before {
            keys.insert(0, key);
        }
        if translated_tile(&recipe) {
            keys.insert(0, before);
        }
    }
    if develops_raw_tile(path_str, adjustments_bytes)
        && let Some(key) = thumbnail_hash_before_bright_colour(path_str, adjustments_bytes)
    {
        let now = with_bright_colour_tag(&key);
        keys.insert(0, key);
        let of_copy = |held| {
            Some(thumbnail_hash_for_display_copy(
                path_str,
                adjustments_bytes,
                held,
            )?)
            .filter(|key| *key != now)
        };
        // Both are tiles of today, the renewed copy's first: before every
        // tile of clamped colours. Without a preview proxy nothing says a
        // tile was made while one clamped: that key then comes last.
        let proxy = crate::preview_proxy::proxy_path(&parse_virtual_path(path_str).0)
            .is_some_and(|proxy| proxy.is_file());
        let (held, unlikely) = match of_copy(true) {
            held if proxy => (held, None),
            held => (None, held),
        };
        keys.splice(0..0, of_copy(false).into_iter().chain(held));
        keys.extend(unlikely);
    }
    keys
}

/// The keys a tile of `path_str` may have been cached under by the previous
/// `ENGINE_VERSION` (before the last decoder fix), its current form first
/// (`keep_previous_engine_tile`).
fn previous_engine_tile_keys(path_str: &str, adjustments_bytes: &[u8]) -> Vec<String> {
    let Some(previous) = crate::preview_proxy::ENGINE_VERSION.checked_sub(1) else {
        return Vec::new();
    };
    thumbnail_hash_for_engine(path_str, adjustments_bytes, previous)
        .into_iter()
        .chain(older_tile_keys_of_engine(
            path_str,
            adjustments_bytes,
            previous,
        ))
        .collect()
}

fn older_tile_keys_of_engine(path_str: &str, adjustments_bytes: &[u8], engine: u32) -> Vec<String> {
    [
        thumbnail_hash_before_lut_stamp(path_str, adjustments_bytes, engine),
        thumbnail_hash_before_pixel_aspect(path_str, adjustments_bytes, engine),
        thumbnail_hash_before_wide_black(path_str, adjustments_bytes, engine),
        thumbnail_hash_before_path_to_white(path_str, adjustments_bytes, engine),
        thumbnail_hash_before_colour_noise(path_str, adjustments_bytes, engine),
        thumbnail_hash_before_base_colour(path_str, adjustments_bytes, engine),
        thumbnail_hash_before_source_gamut(path_str, adjustments_bytes, engine),
        thumbnail_hash_before_hdr_rolloff(path_str, adjustments_bytes, engine),
        thumbnail_hash_before_orf_preview(path_str, adjustments_bytes, engine),
        thumbnail_hash_before_camera_identity(path_str, adjustments_bytes, engine),
        thumbnail_hash_with_display_copy_renewed(path_str, adjustments_bytes, engine),
        thumbnail_hash_with_display_copy_held(path_str, adjustments_bytes, engine),
        thumbnail_hash_before_refreshes(path_str, adjustments_bytes, engine),
    ]
    .into_iter()
    .flatten()
    .chain(thumbnail_hashes_before_facts(
        path_str,
        adjustments_bytes,
        engine,
    ))
    .collect()
}

/// A face retouch tile is made again (a new key). A disconnected original
/// without a preview proxy cannot be developed again, so the tile cached
/// under `old` stays until the original is back (a blank grid is worse).
fn keep_tile_of_unavailable_original(
    directory: &Path,
    source: &Path,
    recipe: &serde_json::Value,
    new: String,
    old: impl FnOnce() -> Vec<String>,
) -> String {
    // The cached tiles first: they are local, and asking whether the
    // original is available opens it (GRD1/GRD2: 7–25 ms per tile on a
    // Wi-Fi share). Without an old tile to keep the answer is `new` either
    // way, so the original is only asked about when one is there.
    if thumbnail_files_exist(directory, &new) {
        return new;
    }
    let Some(old) = old()
        .into_iter()
        .find(|old| *old != new && thumbnail_files_exist(directory, old))
    else {
        return new;
    };
    // A proxy of another variant or frame cannot show this recipe, and none
    // is developed for an evicted cloud original (`get_or_generate`
    // develops nothing without downloading it): its old tile stays.
    if crate::preview_proxy::source_available(source)
        || (!is_cloud_placeholder(source)
            && !proxy_lacks_camera_defaults(&rawtonic_engine::develop_defaults::current(), recipe)
            && crate::preview_proxy::stands_for_by_recipe(source, recipe) == Some(true))
    {
        return new;
    }
    old
}

/// A tile the previous engine developed stays while the original is
/// unavailable (a blank grid is worse) and is made again once it is back.
/// Unlike `keep_tile_of_unavailable_original`, a preview proxy does not
/// replace it: the proxy was decoded by the previous engine too, and a tile
/// rendered from it under the new key would keep the old pixels after the
/// original returns.
fn keep_previous_engine_tile(
    directory: &Path,
    source: &Path,
    new: String,
    old: impl FnOnce() -> Vec<String>,
) -> String {
    if thumbnail_files_exist(directory, &new) {
        return new;
    }
    let Some(old) = old()
        .into_iter()
        .find(|old| *old != new && thumbnail_files_exist(directory, old))
    else {
        return new;
    };
    if crate::preview_proxy::source_available(source) {
        return new;
    }
    old
}

/// A tile keyed for frame version 4 (`frame-v4`: non-square photosites
/// stretched) is made only from the original. While it is unavailable the
/// tile keeps the key from before the tag (`before`): a preview proxy or an
/// earlier tile shows the frame it was made in, and a tile rendered from it
/// under the new key would keep the squashed frame once the original is
/// back. The original is asked about (an open) only for a missing tile
/// whose key the tag changed and that an earlier tile or a proxy could
/// show; without either there is nothing to show while it is away.
fn frame_tile_while_offline(
    directory: &Path,
    source: &Path,
    new: String,
    before: impl FnOnce() -> Option<String>,
) -> String {
    if thumbnail_files_exist(directory, &new) {
        return new;
    }
    let Some(before) = before().filter(|before| *before != new) else {
        return new;
    };
    let stands_in = thumbnail_files_exist(directory, &before)
        || crate::preview_proxy::proxy_path(source).is_some_and(|proxy| proxy.is_file());
    if !stands_in || crate::preview_proxy::source_available(source) {
        return new;
    }
    before
}

/// A never-edited ORF whose original is unavailable keeps the tile an
/// earlier version developed (`before`) until it can be made again from the
/// camera's preview: a Standard preview may stand for the recipe
/// (`keep_tile_of_unavailable_original`) yet be refused by the renderer when
/// it was built with other decode preferences, and a blank tile is worse.
fn orf_tile_while_offline(
    directory: &Path,
    source: &Path,
    new: String,
    before: impl FnOnce() -> Option<String>,
) -> String {
    // Looked at only for an ORF whose tile is missing (each lookup's cost),
    // and the original (an open) only when the earlier tile is there.
    let orf = source
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("orf"));
    if !orf || thumbnail_files_exist(directory, &new) {
        return new;
    }
    before()
        .filter(|before| *before != new && thumbnail_files_exist(directory, before))
        .filter(|_| !crate::preview_proxy::source_available(source))
        .unwrap_or(new)
}

/// A tile developed from a proxy while the original is unavailable cannot
/// carry a never-edited photo's camera defaults (its camera is read from the
/// original), so it does not replace one cached while it was readable.
fn proxy_lacks_camera_defaults(
    defaults: &rawtonic_engine::develop_defaults::DevelopDefaults,
    recipe: &serde_json::Value,
) -> bool {
    !defaults.cameras.is_empty() && rawtonic_engine::develop_defaults::follows_defaults(recipe)
}

fn thumbnail_files_exist(directory: &Path, hash: &str) -> bool {
    directory.join(format!("{hash}_small.jpg")).is_file()
        && directory.join(format!("{hash}_medium.jpg")).is_file()
}

fn embedded_thumbnail_allowed(path_str: &str, adjustments: &[u8], settings: &AppSettings) -> bool {
    let (source, _) = parse_virtual_path(path_str);
    // The header check reads the master's recipe (a virtual copy's too).
    let (_, master_sidecar) = parse_virtual_path(&source.to_string_lossy());
    let header_current = || {
        crate::preview_proxy::standard_header_is_current(
            &source,
            settings,
            &serde_json::Value::Null,
        )
    };
    let defaults_apply = || rawtonic_engine::develop_defaults::for_path(&source).is_some();
    (adjustments.is_empty() || adjustments == b"null")
        && is_raw_file(&source)
        && !settings.always_decode_raw_thumbnails.unwrap_or(false)
        && if is_cloud_placeholder(&master_sidecar) {
            // The header check reads the master sidecar, which would download
            // an evicted one on the lookup worker: the camera first.
            !defaults_apply() && !header_current()
        } else {
            // The local proxy header first: a photo with a current proxy
            // never shows its embedded preview, so its camera is not read
            // (CRD6).
            !header_current() && !defaults_apply()
        }
}

fn is_tile_hash(name: &str) -> bool {
    name.len() == 64 && name.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The file that names `path_str`'s newest developed tile in `directory`, and
/// the digest of its owner.
fn latest_index(directory: &Path, path_str: &str) -> (blake3::Hash, PathBuf) {
    let (source, _) = parse_virtual_path(path_str);
    let digest = blake3::hash(cache_label(path_str, &source).as_bytes());
    (
        digest,
        directory.join(format!("{}.latest", digest.to_hex())),
    )
}

/// Beside `.latest`: which state of the file a tile made here shows
/// (`tile_revision`), which its hashed name does not tell. Written only where
/// the tile is made: a copy made later cannot know it.
fn revision_file(digest: blake3::Hash, directory: &Path) -> PathBuf {
    directory.join(format!("{}.revision.latest", digest.to_hex()))
}

fn tile_revision(hash: &str, modified: Option<u64>) -> Option<String> {
    Some(format!("{hash} {}", modified?))
}

/// The tile in `directory` that stays when a new one would be a stopgap: one
/// of this recipe (`keys`), else the photograph's newest one, which shows the
/// edit before it. That one only while the file is the one it was made from:
/// after another program saved over it, it shows the old picture.
fn tile_to_keep(
    directory: &Path,
    path_str: &str,
    keys: &[String],
    rating: Option<u8>,
    edited: Option<bool>,
) -> Option<CachedThumbnails> {
    let (digest, index) = latest_index(directory, path_str);
    let latest = fs::read_to_string(index)
        .ok()
        .filter(|hash| is_tile_hash(hash))
        .filter(|hash| {
            let (source, _) = parse_virtual_path(path_str);
            let now = tile_revision(hash, source_mtime(&source));
            now.is_some() && fs::read_to_string(revision_file(digest, directory)).ok() == now
        });
    keys.iter().chain(latest.as_ref()).find_map(|hash| {
        cached_pair(
            &directory.join(format!("{hash}_small.jpg")),
            &directory.join(format!("{hash}_medium.jpg")),
            rating,
            edited,
        )
    })
}

/// Track one current developed recipe per photo/copy. Only strict cache file
/// names from our manifest are eligible; anchored eviction refuses links and
/// respects active readers. Originals and embedded previews are never eligible.
fn supersede_thumbnail(directory: &Path, path_str: &str, hash: &str) -> Result<()> {
    // Serialize replacement and eviction for the same manifest, while
    // unrelated owners can publish in parallel.
    static UPDATES: [std::sync::Mutex<()>; 256] = [const { std::sync::Mutex::new(()) }; 256];
    let (digest, index) = latest_index(directory, path_str);
    let _update = lock_recover(&UPDATES[usize::from(digest.as_bytes()[0])]);
    let previous = fs::read_to_string(&index).ok();
    cache_thumbnail(&index, hash.as_bytes())?;
    if let Some(previous) = previous.filter(|old| old != hash && is_tile_hash(old)) {
        let root = directory
            .parent()
            .ok_or_else(|| anyhow::anyhow!("No thumbnail cache root"))?;
        let small = format!("{previous}_small.jpg");
        let medium = format!("{previous}_medium.jpg");
        for name in [small, medium] {
            crate::storage_fs::remove_cache_entry(root, directory, &name)?;
        }
    }
    Ok(())
}

/// Where `path_str`'s thumbnails are cached for its file and recipe as they
/// are now, with the rating and edit state read from its sidecar.
struct ThumbnailCacheEntry {
    developed_hash: String,
    embedded_hash: Option<String>,
    small: PathBuf,
    medium: PathBuf,
    rating: Option<u8>,
    is_edited: Option<bool>,
    /// The LUT the recipe names (`lutPath`).
    lut: Option<String>,
    /// The file's modification time before the tile's pixels are read.
    modified: Option<u64>,
    /// The tile was developed while that LUT did not load: it is saved
    /// under `lut_missing_hash`, which no lookup asks for, so the next
    /// lookup develops it again (with the LUT once it loads).
    lut_missing: bool,
}

/// The key of a tile developed while its recipe's LUT did not load: a hash
/// like every tile key (the webview renews tiles by 64-hex names).
fn lut_missing_hash(developed: &str) -> String {
    let mut hasher = blake3::Hasher::new();
    hasher.update(developed.as_bytes());
    hasher.update(b"\0lut-missing-v1");
    hasher.finalize().to_hex().to_string()
}

/// The key of a tile that does not show all of the edit (`TileShows::Stopgap`):
/// one no lookup asks for, so the next one makes the tile again.
fn stopgap_hash(developed: &str) -> String {
    tile_key_with_tag(developed, b"\0stopgap-v1")
}

/// A photo's cached thumbnails: small path, medium path, rating, edited.
pub(crate) type CachedThumbnails = (String, String, Option<u8>, Option<bool>);

#[derive(Clone)]
struct ThumbnailInputs {
    source_path: PathBuf,
    rating: Option<u8>,
    is_edited: Option<bool>,
    lut: Option<String>,
    adjustments_bytes: Vec<u8>,
}

impl ThumbnailInputs {
    fn read(
        path_str: &str,
        settings: &AppSettings,
        queue_metadata: impl FnOnce(PathBuf, PathBuf),
    ) -> Self {
        let (source_path, sidecar_path) = parse_virtual_path(path_str);

        // Rating and edit state only when a sidecar was read: without one they
        // are unknown here (the listing has them), and an event saying 0 could
        // arrive after the photograph was registered with its rating.
        let mut lut = None;
        let (rating, is_edited, adjustments_bytes) = if is_cloud_placeholder(&sidecar_path) {
            queue_metadata(source_path.clone(), sidecar_path.clone());
            (None, None, Vec::new())
        } else if let Some(meta) = thumbnail_metadata(&source_path, &sidecar_path) {
            {
                lut = meta.adjustments[effects::LUT_PATH.into_name()]
                    .as_str()
                    .map(str::to_string);
                let is_raw = crate::formats::is_raw_file(path_str);
                let tm = crate::image_processing::resolve_tonemapper_override(settings, is_raw);
                (
                    Some(meta.rating),
                    Some(crate::image_processing::is_image_edited(
                        &meta.adjustments,
                        is_raw,
                        tm,
                    )),
                    serde_json::to_vec(&meta.adjustments).unwrap_or_default(),
                )
            }
        } else {
            (None, None, Vec::new())
        };

        Self {
            source_path,
            rating,
            is_edited,
            lut,
            adjustments_bytes,
        }
    }
    // A cached camera preview wins even over an existing developed tile.
    // A read-only hit needs none of the historical developed keys. A save
    // still computes them, since a decode can fall back to developed pixels.
    fn cached(self, path: &str, dir: &Path, settings: &AppSettings) -> Option<CachedThumbnails> {
        if (self.adjustments_bytes.is_empty() || self.adjustments_bytes == b"null")
            && let Some(hash) = embedded_thumbnail_hash(path)
            && thumbnail_files_exist(dir, &hash)
            && embedded_thumbnail_allowed(path, &self.adjustments_bytes, settings)
        {
            return cached_pair(
                &dir.join(format!("{hash}_small.jpg")),
                &dir.join(format!("{hash}_medium.jpg")),
                self.rating,
                self.is_edited,
            );
        }
        ThumbnailCacheEntry::lookup_keys(path, dir, settings, self)?.cached()
    }
}

fn cached_pair(
    small: &Path,
    medium: &Path,
    rating: Option<u8>,
    edited: Option<bool>,
) -> Option<CachedThumbnails> {
    let _small_use = crate::storage_fs::pin_file(small);
    let _medium_use = crate::storage_fs::pin_file(medium);
    if !(small.exists() && medium.exists()) {
        return None;
    }
    crate::storage_fs::mark_used(small);
    crate::storage_fs::mark_used(medium);
    Some((
        small.to_string_lossy().into_owned(),
        medium.to_string_lossy().into_owned(),
        rating,
        edited,
    ))
}

impl ThumbnailCacheEntry {
    fn of(
        path_str: &str,
        thumb_cache_dir: &Path,
        app_handle: &AppHandle,
        settings: &AppSettings,
    ) -> Option<Self> {
        Self::lookup(path_str, thumb_cache_dir, settings, |source, sidecar| {
            enqueue_metadata(app_handle, path_str.to_string(), source, sidecar);
        })
    }

    fn lookup(
        path_str: &str,
        thumb_cache_dir: &Path,
        settings: &AppSettings,
        queue_metadata: impl FnOnce(PathBuf, PathBuf),
    ) -> Option<Self> {
        with_lookup_facts(|| {
            crate::preview_proxy::with_availability_kept(|| {
                Self::lookup_keys(
                    path_str,
                    thumb_cache_dir,
                    settings,
                    ThumbnailInputs::read(path_str, settings, queue_metadata),
                )
            })
        })
    }

    fn lookup_keys(
        path_str: &str,
        thumb_cache_dir: &Path,
        settings: &AppSettings,
        inputs: ThumbnailInputs,
    ) -> Option<Self> {
        let ThumbnailInputs {
            source_path,
            rating,
            is_edited,
            lut,
            adjustments_bytes,
        } = inputs;
        let cache_hash = compute_thumbnail_cache_hash(path_str, &adjustments_bytes)?;
        let recipe: serde_json::Value =
            serde_json::from_slice(&adjustments_bytes).unwrap_or_default();
        // A Standard preview made before the lens defaults changed can
        // still develop a tile offline. Even on a cold cache, never publish
        // those pixels under the key used when the original returns.
        let cache_hash = if is_raw_file(&source_path)
            && recipe.get(lens::CORRECTION_MODE.name()).is_none()
            && !thumbnail_files_exist(thumb_cache_dir, &cache_hash)
            && let Some(version) = crate::preview_proxy::offline_standard_facts_version(
                &source_path,
                settings,
                &recipe,
            )
            && version != rawtonic_engine::source_facts::VERSION
        {
            thumbnail_hash_for_facts(
                path_str,
                &adjustments_bytes,
                crate::preview_proxy::ENGINE_VERSION,
                version,
            )?
        } else {
            cache_hash
        };
        let cache_hash =
            frame_tile_while_offline(thumb_cache_dir, &source_path, cache_hash, || {
                thumbnail_hash_before_pixel_aspect(
                    path_str,
                    &adjustments_bytes,
                    crate::preview_proxy::ENGINE_VERSION,
                )
            });
        let cache_hash = keep_tile_of_unavailable_original(
            thumb_cache_dir,
            &source_path,
            &recipe,
            cache_hash,
            || older_tile_keys(path_str, &adjustments_bytes),
        );
        let cache_hash =
            keep_previous_engine_tile(thumb_cache_dir, &source_path, cache_hash, || {
                previous_engine_tile_keys(path_str, &adjustments_bytes)
            });
        let cache_hash = orf_tile_while_offline(thumb_cache_dir, &source_path, cache_hash, || {
            thumbnail_hash_before_orf_preview(
                path_str,
                &adjustments_bytes,
                crate::preview_proxy::ENGINE_VERSION,
            )
        });
        let embedded_hash = embedded_thumbnail_hash(path_str);
        let selected = preferred_thumbnail_hash(
            thumb_cache_dir,
            &cache_hash,
            embedded_hash.as_deref(),
            embedded_thumbnail_allowed(path_str, &adjustments_bytes, settings),
        );
        Some(Self {
            modified: source_mtime(&source_path),
            developed_hash: cache_hash.clone(),
            embedded_hash: embedded_hash.clone(),
            small: thumb_cache_dir.join(format!("{}_small.jpg", selected)),
            medium: thumb_cache_dir.join(format!("{}_medium.jpg", selected)),
            rating,
            is_edited,
            lut,
            lut_missing: false,
        })
    }

    /// Caches `image` as the tile, in the folder `folders` gives.
    fn save(
        &mut self,
        path_str: &str,
        image: &DynamicImage,
        shows: TileShows,
        settings: &AppSettings,
        folders: &TileFolders,
    ) -> Result<()> {
        self.store(
            path_str,
            &encode_tiles(image, settings)?,
            shows,
            settings,
            folders,
        )
    }

    /// Writes the encoded `(small, medium)` tiles. Only file work, nothing
    /// parallel: it runs while the photograph's publish turn is held
    /// (`publish_tiles`).
    fn store(
        &mut self,
        path_str: &str,
        (small, medium): &(Vec<u8>, Vec<u8>),
        shows: TileShows,
        settings: &AppSettings,
        folders: &TileFolders,
    ) -> Result<()> {
        let embedded = shows == TileShows::CameraPicture;
        let stopgap = shows == TileShows::Stopgap;
        // A key of its own for a tile that is not the photograph's.
        let apart = if stopgap {
            Some(stopgap_hash(&self.developed_hash))
        } else {
            (!embedded && self.lut_missing).then(|| lut_missing_hash(&self.developed_hash))
        };
        let hash = if embedded {
            self.embedded_hash.as_ref().unwrap_or(&self.developed_hash)
        } else {
            apart.as_ref().unwrap_or(&self.developed_hash)
        };
        // If a current-looking proxy could not actually be used (no GPU or
        // damaged payload), lookup may request the developed key. Backfill it
        // from the actual fallback pixels, so subsequent requests still hit.
        let backfill = embedded && !embedded_thumbnail_allowed(path_str, b"null", settings);
        let directory = folders.write(|directory| {
            let write = |hash: &str| -> Result<()> {
                for (size, bytes) in [("small", small), ("medium", medium)] {
                    let file = directory.join(format!("{hash}_{size}.jpg"));
                    let _use = crate::storage_fs::pin_file(&file);
                    cache_thumbnail(&file, bytes)?;
                }
                Ok(())
            };
            write(hash)?;
            if backfill {
                write(&self.developed_hash)?;
            }
            Ok(())
        })?;
        if (!embedded || backfill) && apart.is_none() {
            if let Err(error) = supersede_thumbnail(&directory, path_str, &self.developed_hash) {
                log::warn!("Superseded thumbnail of {path_str} not removed: {error:#}");
            }
            if let Some(revision) = tile_revision(&self.developed_hash, self.modified) {
                let (digest, _) = latest_index(&directory, path_str);
                if let Err(error) =
                    cache_thumbnail(&revision_file(digest, &directory), revision.as_bytes())
                {
                    log::warn!("Thumbnail revision of {path_str} not kept: {error:#}");
                }
            }
        }
        let small = directory.join(format!("{hash}_small.jpg"));
        let medium = directory.join(format!("{hash}_medium.jpg"));
        // No copy for the library: its index would drop the tile before.
        if !stopgap {
            folders.keep_copy(path_str, &small, &medium, true);
        }
        self.small = small;
        self.medium = medium;
        Ok(())
    }

    /// Both files, marked used, if the cache has them.
    fn cached(&self) -> Option<CachedThumbnails> {
        cached_pair(&self.small, &self.medium, self.rating, self.is_edited)
    }

    /// `cached` for `directory`: this entry's own folder, or the other one
    /// (which may hold the photo under another key, `lookup_keys`).
    fn cached_in(
        &self,
        path_str: &str,
        directory: &Path,
        app_handle: &AppHandle,
        settings: &AppSettings,
    ) -> Option<CachedThumbnails> {
        if self.small.parent() == Some(directory) && !OLD_SPELLING.get() {
            return self.cached();
        }
        Self::of(path_str, directory, app_handle, settings)?.cached()
    }

    fn paths(&self) -> CachedThumbnails {
        (
            self.small.to_string_lossy().into_owned(),
            self.medium.to_string_lossy().into_owned(),
            self.rating,
            self.is_edited,
        )
    }
}

/// A tile found in `folders.other` (`found`) brought to `folders.own`: tiles
/// cached before libraries kept their own, or one that came with a library
/// from another computer. Nothing is developed again.
fn adopt_tile(path_str: &str, folders: &TileFolders, found: CachedThumbnails) -> CachedThumbnails {
    let (small, medium) = folders.adopt(Path::new(&found.0), Path::new(&found.1));
    if small.parent() == Some(folders.own.as_path())
        && let Err(error) = index_tile(&folders.own, path_str, &small)
    {
        log::debug!("Adopted thumbnail of {path_str} not indexed: {error:#}");
    }
    (
        small.to_string_lossy().into_owned(),
        medium.to_string_lossy().into_owned(),
        found.2,
        found.3,
    )
}

/// Notes the developed tile `small` brought into `directory` as `path_str`'s
/// current one there, as `save` does: it replaces the one before it, and the
/// next edit's tile replaces it. A camera preview is never replaced.
pub(super) fn index_tile(directory: &Path, path_str: &str, small: &Path) -> Result<()> {
    let hash = small
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_suffix("_small.jpg"));
    match hash {
        Some(hash) if embedded_thumbnail_hash(path_str).as_deref() != Some(hash) => {
            supersede_thumbnail(directory, path_str, hash)
        }
        _ => Ok(()),
    }
}

/// The tile `look` finds in the photo's own folder, else in the other one.
fn in_either_folder(
    path_str: &str,
    folders: &TileFolders,
    look: impl Fn(&Path) -> Option<CachedThumbnails>,
) -> Option<CachedThumbnails> {
    if let Some(found) = look(&folders.own) {
        folders.keep_copy(path_str, Path::new(&found.0), Path::new(&found.1), false);
        return Some(found);
    }
    if let Some(found) = folders.other.as_deref().and_then(&look) {
        return Some(adopt_tile(path_str, folders, found));
    }
    // A tile made on Windows before THUMB1 keeps its name: it is shown, also
    // while the original is offline, until an edit replaces it.
    if separator() == '/' {
        return None;
    }
    if let Some(found) = with_old_spelling(|| look(&folders.own)) {
        return Some(found);
    }
    let found = with_old_spelling(|| look(folders.other.as_deref()?))?;
    Some(adopt_tile(path_str, folders, found))
}

/// `path_str`'s cached thumbnails for its file and recipe as they are now,
/// if both exist; nothing is made. `thumb_cache_dir` is the app's folder.
pub(crate) fn cached_thumbnails(
    path_str: &str,
    thumb_cache_dir: &Path,
    app_handle: &AppHandle,
    settings: &AppSettings,
) -> Option<CachedThumbnails> {
    // One read of each sidecar and library recipe for the whole lookup (CRD6).
    with_tile_job(|| {
        with_lookup_facts(|| {
            crate::preview_proxy::with_availability_kept(|| {
                let folders = folders_of(path_str, thumb_cache_dir, app_handle);
                let inputs = ThumbnailInputs::read(path_str, settings, |source, sidecar| {
                    enqueue_metadata(app_handle, path_str.to_string(), source, sidecar);
                });
                #[cfg(feature = "performance-profiling")]
                let parts = lookup_parts(path_str, &folders.own, &inputs, settings);
                let found = in_either_folder(path_str, &folders, |directory| {
                    inputs.clone().cached(path_str, directory, settings)
                });
                #[cfg(feature = "performance-profiling")]
                log::info!(
                    "[PERF] {}",
                    serde_json::json!({"stage": "thumbnail_lookup", "path": path_str,
                        "epoch_ms": crate::performance::epoch_ms(),
                        "hit": found.as_ref().map(|f| f.0.as_str()), "parts": parts})
                );
                found
            })
        })
    })
}

/// What the key of a photo's tile is made of, for the log: comparing a
/// miss's parts with the last hit's names its cause.
#[cfg(feature = "performance-profiling")]
fn lookup_parts(
    path_str: &str,
    directory: &Path,
    inputs: &ThumbnailInputs,
    settings: &AppSettings,
) -> serde_json::Value {
    let (source, _) = parse_virtual_path(path_str);
    let short = |bytes: &[u8]| blake3::hash(bytes).to_hex()[..12].to_string();
    let (label, mtime) = label_and_mtime(path_str, &source);
    let developed = compute_thumbnail_cache_hash(path_str, &inputs.adjustments_bytes);
    let embedded = embedded_thumbnail_hash(path_str);
    let there = |hash: &Option<String>| {
        hash.as_ref()
            .is_some_and(|hash| thumbnail_files_exist(directory, hash))
    };
    serde_json::json!({
        "label": short(label.as_bytes()), "mtime": mtime,
        "recipe": short(&inputs.adjustments_bytes), "recipe_bytes": inputs.adjustments_bytes.len(),
        "engine": crate::preview_proxy::ENGINE_VERSION,
        "proxy": crate::preview_proxy::proxy_path(&source).is_some_and(|p| p.is_file()),
        "embedded_allowed": embedded_thumbnail_allowed(path_str, &inputs.adjustments_bytes, settings),
        "developed": developed, "developed_there": there(&developed),
        "embedded": embedded, "embedded_there": there(&embedded),
    })
}

/// `path_str`'s tile, from the cache or made and stored there. Not stored
/// (None) when the photo's recipe was written while it was made: that
/// write's own tile follows (`tile_tickets`).
pub(crate) fn generate_single_thumbnail_and_cache(
    path_str: &str,
    thumb_cache_dir: &Path,
    gpu_context: Option<&GpuContext>,
    preloaded_image: Option<PreloadedThumbnailSource<'_>>,
    force_regenerate: bool,
    app_handle: &AppHandle,
    settings: &AppSettings,
) -> Option<CachedThumbnails> {
    let watch = TileWatch::start(path_str);
    generate_single_thumbnail_and_publish(
        path_str,
        thumb_cache_dir,
        gpu_context,
        preloaded_image,
        force_regenerate,
        app_handle,
        settings,
        |save| watch.publish(save),
    )
}

/// Like [`generate_single_thumbnail_and_cache`], but runs the cache write,
/// `.latest` pointer update and caller publication inside `publish`, so an
/// open-photo save can atomically verify its ticket is still newest before
/// writing or announcing tiles.
#[allow(clippy::too_many_arguments)]
pub(crate) fn generate_single_thumbnail_and_publish(
    path_str: &str,
    thumb_cache_dir: &Path,
    gpu_context: Option<&GpuContext>,
    preloaded_image: Option<PreloadedThumbnailSource<'_>>,
    force_regenerate: bool,
    app_handle: &AppHandle,
    settings: &AppSettings,
    publish: impl FnOnce(&mut dyn FnMut() -> Option<CachedThumbnails>) -> Option<CachedThumbnails>,
) -> Option<CachedThumbnails> {
    // One read of each sidecar and library recipe for the lookup and the
    // render (CRD6). No library connection is kept across the render.
    with_tile_job(|| {
        cache_or_make_thumbnail(
            path_str,
            thumb_cache_dir,
            gpu_context,
            preloaded_image,
            force_regenerate,
            app_handle,
            settings,
            publish,
        )
    })
}

#[allow(clippy::too_many_arguments)]
fn cache_or_make_thumbnail(
    path_str: &str,
    thumb_cache_dir: &Path,
    gpu_context: Option<&GpuContext>,
    preloaded_image: Option<PreloadedThumbnailSource<'_>>,
    force_regenerate: bool,
    app_handle: &AppHandle,
    settings: &AppSettings,
    publish: impl FnOnce(&mut dyn FnMut() -> Option<CachedThumbnails>) -> Option<CachedThumbnails>,
) -> Option<CachedThumbnails> {
    // Developing again needs the file; an evicted original is not downloaded
    // for it (and the cache entry itself would open it for its camera).
    if force_regenerate && is_cloud_placeholder(&parse_virtual_path(path_str).0) {
        return None;
    }
    let folders = folders_of(path_str, thumb_cache_dir, app_handle);
    let mut entry = ThumbnailCacheEntry::of(path_str, &folders.own, app_handle, settings)?;

    if !force_regenerate
        && let Some(cached) = in_either_folder(path_str, &folders, |directory| {
            entry.cached_in(path_str, directory, app_handle, settings)
        })
    {
        return Some(cached);
    }

    let (source_path, _) = parse_virtual_path(path_str);
    if is_cloud_placeholder(&source_path) {
        return None;
    }

    let mut shows = TileShows::default();
    let made = generate_thumbnail_with_source(
        path_str,
        gpu_context,
        preloaded_image,
        app_handle,
        &mut shows,
    );
    if made.is_ok() && shows == TileShows::Stopgap {
        if gpu_context.is_none() {
            crate::gpu_recovery::tile_waits_for_graphics(app_handle, path_str);
        }
        let inputs = ThumbnailInputs::read(path_str, settings, |_, _| {});
        let mut keys = vec![entry.developed_hash.clone()];
        keys.extend(older_tile_keys(path_str, &inputs.adjustments_bytes));
        keys.extend(previous_engine_tile_keys(
            path_str,
            &inputs.adjustments_bytes,
        ));
        let mut kept = in_either_folder(path_str, &folders, |directory| {
            tile_to_keep(directory, path_str, &keys, entry.rating, entry.is_edited)
        });
        if kept.is_some() {
            return publish(&mut || kept.take());
        }
    }
    // The render took the recipe's LUT from the same cache.
    entry.lut_missing = entry.lut.as_deref().is_some_and(|lut| {
        crate::lut_processing::get_or_load_lut(
            &app_handle.state::<crate::state::luts::LutState>(),
            lut,
        )
        .is_err()
    });
    publish_tiles(made, settings, publish, |tiles| {
        let made = tiles.and_then(|tiles| entry.store(path_str, &tiles, shows, settings, &folders));
        #[cfg(feature = "performance-profiling")]
        log::info!(
            "[PERF] {}",
            serde_json::json!({"stage": "thumbnail_made", "path": path_str,
                "epoch_ms": crate::performance::epoch_ms(), "forced": force_regenerate,
                "shows": format!("{shows:?}"), "ok": made.is_ok(), "file": entry.small})
        );
        if let Err(error) = made {
            let reason = format!("{error:#}");
            if crate::gpu_recovery::tile_comes_again(app_handle, path_str, &reason) {
                return None;
            }
            emit_thumbnail_cache_setup_error(app_handle, path_str, &reason);
            log::warn!("Thumbnail of {path_str} not made: {error:#}");
            return None;
        }
        Some(entry.paths())
    })
}

/// Encodes the tiles of `made` and hands them to `store` inside `publish`,
/// which holds the photograph's turn (`tile_tickets::publishing`). The
/// encoding comes before: its parallel steps may have this worker take up
/// another tile of its pool while it waits for them, and that tile may need
/// the same turn, which then never came free (COPYTILE1).
fn publish_tiles(
    made: Result<DynamicImage>,
    settings: &AppSettings,
    publish: impl FnOnce(&mut dyn FnMut() -> Option<CachedThumbnails>) -> Option<CachedThumbnails>,
    mut store: impl FnMut(Result<(Vec<u8>, Vec<u8>)>) -> Option<CachedThumbnails>,
) -> Option<CachedThumbnails> {
    let mut tiles = Some(made.and_then(|image| encode_tiles(&image, settings)));
    publish(&mut || {
        store(
            tiles
                .take()
                .expect("thumbnail publish callback invoked once"),
        )
    })
}

/// Makes `path`'s thumbnails again after its preview proxy was written (the
/// thumbnail is then developed from it) and tells the frontend.
pub fn refresh_thumbnail(app_handle: &AppHandle, path: &str) {
    develop_thumbnail_again(app_handle, path, false);
}

/// Develops `path`'s thumbnails again even where they are cached (the
/// open photograph's render input came in,
/// `color_noise_view::for_thumbnail`) and tells the frontend.
pub(crate) fn redevelop_thumbnail(app_handle: &AppHandle, path: &str) {
    develop_thumbnail_again(app_handle, path, true);
}

fn develop_thumbnail_again(app_handle: &AppHandle, path: &str, force: bool) {
    let gpu_context = crate::gpu_processing::get_or_init_gpu_context(
        &app_handle.state::<crate::state::gpu::GpuState>(),
        app_handle,
    )
    .ok();
    let settings = crate::state::settings::current(app_handle);
    let Ok(cache_dir) = get_thumb_cache_dir(app_handle) else {
        return;
    };
    if let Some((small, medium, rating, is_edited)) = generate_single_thumbnail_and_cache(
        path,
        &cache_dir,
        gpu_context.as_ref(),
        None,
        force,
        app_handle,
        &settings,
    ) {
        emit_thumbnail_generated(app_handle, path, &small, &medium, rating, is_edited);
    }
}

pub(crate) fn prefetch_source_file(path_str: &str) {
    let (source_path, _) = parse_virtual_path(path_str);
    if let Ok(mut file) = std::fs::File::open(&source_path) {
        let _ = std::io::copy(&mut file, &mut std::io::sink());
    }
}

/// The next job, or `None` (and the rest of the queue dropped) once
/// thumbnail generation was cancelled.
pub(crate) fn take_next_thumbnail_job(
    queue: &mut ThumbnailQueue,
    work: ThumbnailWork,
    cancelled: &std::sync::atomic::AtomicBool,
) -> Option<ThumbnailJob> {
    if cancelled.load(Ordering::SeqCst) {
        queue.clear();
        return None;
    }
    queue.take(work)
}

// Publish the first result immediately, then amortize IPC over small groups.
// A replaced viewport stops at the next boundary, before scanning its tail.
fn stream_lookups<T>(
    paths: Vec<String>,
    mut lookup: impl FnMut(&str) -> Option<T>,
    mut publish: impl FnMut(&[(String, T)], Vec<String>) -> bool,
) {
    let mut paths = paths.into_iter();
    let mut batch = 1;
    while paths.len() != 0 {
        let mut hits = Vec::new();
        let mut misses = Vec::new();
        for path in paths.by_ref().take(batch) {
            match lookup(&path) {
                Some(hit) => hits.push((path, hit)),
                None => misses.push(path),
            }
        }
        if !publish(&hits, misses) {
            break;
        }
        batch = 8;
    }
}

pub fn start_thumbnail_workers(app_handle: tauri::AppHandle) {
    let manager = app_handle.state::<ThumbnailState>().manager.clone();
    let settings = crate::state::settings::current(&app_handle);
    let thread_count = settings.thumbnail_worker_threads.unwrap_or(4).clamp(1, 16);

    // One thread looks the viewports up in the cache, the others decode.
    let workers = std::iter::once(ThumbnailWork::Lookup).chain(std::iter::repeat_n(
        ThumbnailWork::Decode,
        thread_count as usize,
    ));
    for work in workers {
        let app_clone = app_handle.clone();
        let manager_clone = manager.clone();

        rawtonic_runtime::spawn_render_thread("thumbnails", move || {
            loop {
                let job = {
                    let mut queue = lock_recover(&manager_clone.queue);
                    while !queue.has(work) {
                        queue = manager_clone
                            .cvar
                            .wait(queue)
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                    }
                    let thumbnails = app_clone.state::<ThumbnailState>();
                    let Some(job) =
                        take_next_thumbnail_job(&mut queue, work, &thumbnails.cancelled)
                    else {
                        // Cancelled: the queue is dropped, the progress is already reset.
                        continue;
                    };

                    if let ThumbnailJob::Decode(path) = &job {
                        let mut processing = lock_recover(&manager_clone.processing_now);
                        if processing.contains(path) {
                            increment_thumbnail_progress(&thumbnails, &app_clone);
                            continue;
                        }
                        processing.insert(path.clone());
                    }
                    job
                };
                // A GPU check of an AI model never times the CPU or the GPU
                // beside a thumbnail (rawtonic-onnx `background`).
                rawtonic_onnx::note_activity();

                let current_settings = crate::state::settings::current(&app_clone);
                let cache_dir = get_thumb_cache_dir(&app_clone);

                match job {
                    ThumbnailJob::Lookup { paths, generation } => {
                        let Ok(cache_dir) = cache_dir else { continue };
                        crate::session_bridge::with_libraries_kept(|| {
                            stream_lookups(
                                paths,
                                |path| {
                                    cached_thumbnails(
                                        path,
                                        &cache_dir,
                                        &app_clone,
                                        &current_settings,
                                    )
                                },
                                |found, misses| {
                                    let wake = !misses.is_empty();
                                    let current = lock_recover(&manager_clone.queue)
                                        .queue_misses(generation, misses);
                                    if current && wake {
                                        manager_clone.cvar.notify_all();
                                    }
                                    emit_thumbnails_generated(&app_clone, found);
                                    if current && !found.is_empty() {
                                        complete_thumbnail_progress(
                                            &app_clone.state::<ThumbnailState>(),
                                            found.len(),
                                            &app_clone,
                                        );
                                    }
                                    current
                                },
                            )
                        });
                    }
                    ThumbnailJob::Decode(path_to_process) => {
                        if let Ok(cache_dir) = cache_dir {
                            let gpu_context = crate::gpu_processing::get_or_init_gpu_context(
                                &app_clone.state::<crate::state::gpu::GpuState>(),
                                &app_clone,
                            )
                            .ok();
                            // Only a photo the cache did not have is read
                            // ahead: a cached one costs no read of its file.
                            if manager_clone.rotational_disk.load(Ordering::Relaxed) {
                                let _io_permit = lock_recover(&manager_clone.io_gate);
                                prefetch_source_file(&path_to_process);
                            }

                            let result = generate_single_thumbnail_and_cache(
                                &path_to_process,
                                &cache_dir,
                                gpu_context.as_ref(),
                                None,
                                false,
                                &app_clone,
                                &current_settings,
                            );

                            if let Some((small_path, medium_path, rating, is_edited)) = result {
                                emit_thumbnail_generated(
                                    &app_clone,
                                    &path_to_process,
                                    &small_path,
                                    &medium_path,
                                    rating,
                                    is_edited,
                                );
                            }
                            increment_thumbnail_progress(
                                &app_clone.state::<ThumbnailState>(),
                                &app_clone,
                            );
                        }
                        lock_recover(&manager_clone.processing_now).remove(&path_to_process);
                    }
                }
            }
        });
    }
}

pub(crate) fn visible_thumbnail_paths(
    paths: Vec<String>,
    processing: &std::collections::HashSet<String>,
) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    paths
        .into_iter()
        .filter(|path| !processing.contains(path) && seen.insert(path.clone()))
        .take(500)
        .collect()
}

#[tauri::command]
pub fn update_thumbnail_queue(
    paths: Vec<String>,
    app_handle: tauri::AppHandle,
) -> Result<(), String> {
    let thumbnails = app_handle.state::<ThumbnailState>();
    let manager = &thumbnails.manager;

    let mut queue = lock_recover(&manager.queue);

    if paths.is_empty() {
        queue.clear();
        thumbnails.reset_progress();

        let _ = app_handle.emit(
            "thumbnail-progress",
            serde_json::json!({ "current": 0, "total": 0 }),
        );
        manager.cvar.notify_all();
        return Ok(());
    }

    // A new generation starts: an earlier cancel must not stop it.
    thumbnails.cancelled.store(false, Ordering::SeqCst);

    // This command receives a viewport snapshot, not an accumulating job list.
    // Do not spend CPU decoding images the user has already scrolled past.
    let processing = lock_recover(&manager.processing_now);
    let mut unique_paths = visible_thumbnail_paths(paths, &processing);
    drop(processing);
    if manager.rotational_disk.load(Ordering::Relaxed) {
        unique_paths.sort();
    }
    // Looked up in the cache first, then decoded in this (visible) order.
    queue.replace(unique_paths);

    let queue_len = queue.queued();
    drop(queue);

    let (current, total) = thumbnails.set_queued(queue_len);

    let _ = app_handle.emit(
        "thumbnail-progress",
        serde_json::json!({ "current": current, "total": total }),
    );

    manager.cvar.notify_all();
    Ok(())
}

pub fn add_to_thumbnail_queue(thumbnails: &ThumbnailState, count: usize, app_handle: &AppHandle) {
    let (current, total) = thumbnails.add_to_total(count);

    let _ = app_handle.emit(
        "thumbnail-progress",
        serde_json::json!({ "current": current, "total": total }),
    );
}

pub fn increment_thumbnail_progress(thumbnails: &ThumbnailState, app_handle: &AppHandle) {
    complete_thumbnail_progress(thumbnails, 1, app_handle);
}

/// Counts `count` finished photos with one progress event.
fn complete_thumbnail_progress(thumbnails: &ThumbnailState, count: usize, app_handle: &AppHandle) {
    if let Some((current, total)) = thumbnails.complete(count) {
        let _ = app_handle.emit(
            "thumbnail-progress",
            serde_json::json!({ "current": current, "total": total }),
        );
    } else {
        let _ = app_handle.emit(
            "thumbnail-progress",
            serde_json::json!({ "current": 0, "total": 0 }),
        );
        let _ = app_handle.emit("thumbnail-generation-complete", true);
    }
}

/// The medium thumbnail last announced to the webview for each photograph
/// (what its filmstrip tile shows), so the multi view can show it in a cell
/// without resolving the cache entry again (the recipe read that takes up to
/// ~30 ms per photograph).
static ANNOUNCED_MEDIUM: LazyLock<Mutex<HashMap<String, PathBuf>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Paths kept in [`ANNOUNCED_MEDIUM`] at most (about 2 MB); past it the map
/// starts again from the photographs announced next.
const ANNOUNCED_MEDIUM_LIMIT: usize = 10_000;

fn note_announced_medium(path: &str, medium: &str) {
    if medium.is_empty() {
        return;
    }
    let mut announced = ANNOUNCED_MEDIUM.lock().unwrap_or_else(|e| e.into_inner());
    if announced.len() >= ANNOUNCED_MEDIUM_LIMIT && !announced.contains_key(path) {
        announced.clear();
    }
    announced.insert(path.to_string(), PathBuf::from(medium));
}

/// The medium thumbnail the webview was last told about for `path_str`,
/// while that file is still in the cache: the image its filmstrip tile
/// shows now (it may predate a recipe change whose thumbnail is still being
/// made). Nothing is resolved or generated.
pub(crate) fn announced_medium_thumbnail(path_str: &str) -> Option<PathBuf> {
    let path = ANNOUNCED_MEDIUM
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(path_str)
        .cloned()?;
    let _file_use = crate::storage_fs::pin_file(&path);
    if !path.is_file() {
        return None;
    }
    crate::storage_fs::mark_used(&path);
    Some(path)
}

/// Hands the grid the quick tile of `path` (`quick_tile`). An event of its
/// own: nothing but the grid takes it, and neither its files nor
/// `announced_medium_thumbnail` know of it.
pub(super) fn emit_quick_thumbnail(app_handle: &AppHandle, path: &str, data: &str) {
    let _ = app_handle.emit(
        "thumbnail-quick",
        serde_json::json!({ "path": path, "data": data }),
    );
}

pub(crate) fn emit_thumbnail_generated(
    app_handle: &AppHandle,
    path: &str,
    small_thumbnail_path: &str,
    medium_thumbnail_path: &str,
    rating: Option<u8>,
    is_edited: Option<bool>,
) {
    note_announced_medium(path, medium_thumbnail_path);
    let _ = app_handle.emit(
        "thumbnail-generated",
        serde_json::json!({
            "path": path,
            "thumbnailPath": small_thumbnail_path,
            "previewPath": medium_thumbnail_path,
            "rating": rating,
            "is_edited": is_edited
        }),
    );
}

/// A viewport's cached thumbnails as one event (`thumbnails-generated`, a
/// list of `thumbnail-generated` payloads).
fn emit_thumbnails_generated(app_handle: &AppHandle, found: &[(String, CachedThumbnails)]) {
    if found.is_empty() {
        return;
    }
    let batch: Vec<_> = found
        .iter()
        .map(|(path, (small, medium, rating, is_edited))| {
            note_announced_medium(path, medium);
            serde_json::json!({
                "path": path,
                "thumbnailPath": small,
                "previewPath": medium,
                "rating": rating,
                "is_edited": is_edited
            })
        })
        .collect();
    let _ = app_handle.emit("thumbnails-generated", batch);
}

// Recovery bypasses the viewport generation queue. Admit it before entering
// the blocking pool (`ThumbnailState::restoration_slot`) so a cache-miss
// burst cannot allocate many RAW decodes.
async fn restoration_job<R: Send + 'static>(
    slot: Arc<tokio::sync::Semaphore>,
    work: impl FnOnce() -> R + Send + 'static,
) -> Result<R, String> {
    let permit = slot
        .acquire_owned()
        .await
        .map_err(|error| error.to_string())?;
    super::blocking(move || {
        let _permit = permit;
        work()
    })
    .await
}

/// Rebuilds a missing disk-cache entry without replacing the viewport queue.
#[tauri::command]
pub async fn restore_thumbnail(
    path: String,
    app_handle: AppHandle,
) -> Result<(String, String), String> {
    let slot = app_handle
        .state::<ThumbnailState>()
        .restoration_slot
        .clone();
    restoration_job(slot, move || {
        let gpu = crate::gpu_processing::get_or_init_gpu_context(
            &app_handle.state::<crate::state::gpu::GpuState>(),
            &app_handle,
        )
        .ok();
        let settings = crate::state::settings::current(&app_handle);
        let directory = get_thumb_cache_dir(&app_handle)?;
        generate_single_thumbnail_and_cache(
            &path,
            &directory,
            gpu.as_ref(),
            None,
            false,
            &app_handle,
            &settings,
        )
        .map(|(small, medium, _, _)| (small, medium))
        .ok_or_else(|| "Thumbnail source is unavailable".to_string())
    })
    .await?
}

pub fn get_thumb_cache_dir(app_handle: &AppHandle) -> Result<PathBuf, String> {
    let cache_dir = app_handle
        .path()
        .app_cache_dir()
        .map_err(|e| e.to_string())?;
    let thumb_cache_dir = cache_dir.join("thumbnails");
    if !thumb_cache_dir.exists() {
        fs::create_dir_all(&thumb_cache_dir).map_err(|e| e.to_string())?;
    }
    Ok(thumb_cache_dir)
}

/// The medium thumbnail cached for `path_str` as it is stored now (recipe
/// and file), if there is one; nothing is generated.
pub(crate) fn cached_medium_thumbnail(app_handle: &AppHandle, path_str: &str) -> Option<PathBuf> {
    let settings = crate::state::settings::current(app_handle);
    let app = get_thumb_cache_dir(app_handle).ok()?;
    let folders = folders_of(path_str, &app, app_handle);
    let (_, medium, _, _) = in_either_folder(path_str, &folders, |directory| {
        ThumbnailCacheEntry::of(path_str, directory, app_handle, &settings)?.cached()
    })?;
    Some(medium.into())
}

pub fn get_cached_or_generate_thumbnail_image(
    path_str: &str,
    app_handle: &AppHandle,
    gpu_context: Option<&GpuContext>,
) -> Result<DynamicImage> {
    let thumb_cache_dir = get_thumb_cache_dir(app_handle).map_err(|e| anyhow::anyhow!(e))?;
    let settings = crate::state::settings::current(app_handle);
    let folders = folders_of(path_str, &thumb_cache_dir, app_handle);
    let Some(mut entry) = ThumbnailCacheEntry::of(path_str, &folders.own, app_handle, &settings)
    else {
        return generate_thumbnail_data(path_str, gpu_context, None, app_handle);
    };
    if let Some((_, medium, _, _)) = in_either_folder(path_str, &folders, |directory| {
        entry.cached_in(path_str, directory, app_handle, &settings)
    }) {
        let _medium_use = crate::storage_fs::pin_file(Path::new(&medium));
        if let Ok(image) = image::open(&medium) {
            return Ok(image);
        }
    }
    let mut shows = TileShows::default();
    let image =
        generate_thumbnail_with_source(path_str, gpu_context, None, app_handle, &mut shows)?;
    // A stopgap is not kept: no grid asked for it.
    if shows != TileShows::Stopgap
        && let Err(error) = entry.save(path_str, &image, shows, &settings, &folders)
    {
        log::warn!("Thumbnail of {path_str} not cached: {error:#}");
    }
    let medium = settings.medium_thumbnail_resolution.unwrap_or(1280);
    Ok(as_cached(path_str, image, medium))
}

/// The thumbnail as its cached medium file gives it (`medium` pixels wide,
/// compressed; the same bytes `ThumbnailCacheEntry::save` writes), also when
/// that file could not be written: the photograph is read from the same
/// pixels the first time and every later time, so its content embedding and
/// culling scores do not depend on whether the pass or the grid made its
/// thumbnail (notes: benchmark-results/cul3-2026-11-21/REPORT.md). The
/// `generated` image only if it cannot be encoded.
fn as_cached(path_str: &str, generated: DynamicImage, medium: u32) -> DynamicImage {
    match encode_thumbnail(&generated, medium).and_then(|jpeg| {
        Ok(image::load_from_memory_with_format(
            &jpeg,
            image::ImageFormat::Jpeg,
        )?)
    }) {
        Ok(cached) => cached,
        Err(error) => {
            log::warn!("Thumbnail of {path_str} not read as cached: {error:#}");
            generated
        }
    }
}

#[cfg(test)]
mod kept_sidecar_tests {
    /// One tile job (lookup + render) reads its sidecar once: the tile's
    /// metadata and the proxy checks' master recipe (`load_sidecar`) share
    /// the first read (CRD6: ~22 ms per read on a LAN share).
    #[test]
    fn a_tile_job_reads_its_sidecar_once() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("photo.ARW");
        std::fs::write(&source, b"raw").unwrap();
        let sidecar = temp.path().join("photo.ARW.rrdata");
        let written = crate::image_processing::ImageMetadata {
            rating: 4,
            adjustments: serde_json::json!({ "exposure": 0.5 }),
            ..Default::default()
        };
        std::fs::write(&sidecar, serde_json::to_string(&written).unwrap()).unwrap();
        rawtonic_export::sidecars::with_sidecars_kept(|| {
            let tile = super::thumbnail_metadata(&source, &sidecar).unwrap();
            assert_eq!(tile.rating, 4);
            // Gone after the first read: the job's later reads are that one.
            std::fs::remove_file(&sidecar).unwrap();
            assert_eq!(
                super::thumbnail_metadata(&source, &sidecar).unwrap().rating,
                4
            );
            let master = crate::exif_processing::load_sidecar(&sidecar);
            assert_eq!(master.rating, 4);
            assert_eq!(master.adjustments["exposure"], 0.5);
        });
        // Outside a job, the file as it is.
        assert!(super::thumbnail_metadata(&source, &sidecar).is_none());
    }
}

#[cfg(test)]
mod library_recipe_tile_tests {
    /// G53: a sidecar write the folder refused leaves the sidecar missing or
    /// older than the library's edit; the tile follows the library's recipe
    /// (as Develop and export), not the old file or the unedited photograph.
    #[test]
    fn a_tile_follows_the_library_when_the_sidecar_is_missing_or_older() {
        use rawtonic_catalog::{Library, Mode};
        let temp = tempfile::tempdir().unwrap();
        let lib = Library::create(&temp.path().join("Job"), "Job", Mode::Session).unwrap();
        let source = lib.directory.join("Capture/A.ARW");
        std::fs::write(&source, b"raw").unwrap();
        let asset = lib.add_asset(&source).unwrap();
        let sidecar = lib.directory.join("Capture/A.ARW.rrdata");
        let state = |exposure: f64| {
            serde_json::json!({
                "version": 1, "rating": 3, "tags": [],
                "adjustments": { "exposure": exposure }
            })
        };
        lib.save_editor_state(&asset.id, &state(1.5)).unwrap();
        // Missing sidecar: the edit shows, not None (the unedited photo).
        let tile = super::thumbnail_metadata(&source, &sidecar).unwrap();
        assert_eq!(tile.adjustments["exposure"], 1.5);
        // An older sidecar: the library's recipe wins.
        let old = crate::image_processing::ImageMetadata {
            adjustments: serde_json::json!({ "exposure": 0.25 }),
            ..Default::default()
        };
        std::fs::write(&sidecar, serde_json::to_string(&old).unwrap()).unwrap();
        let tile = super::thumbnail_metadata(&source, &sidecar).unwrap();
        assert_eq!(tile.adjustments["exposure"], 1.5);
        // Only the label differs: the sidecar's recipe (and tile key) stays.
        let labelled = serde_json::json!({
            "version": 1, "rating": 3, "tags": [],
            "adjustments": { "exposure": 0.25, "colorLabel": "red" }
        });
        lib.save_editor_state(&asset.id, &labelled).unwrap();
        let tile = super::thumbnail_metadata(&source, &sidecar).unwrap();
        assert!(tile.adjustments.get("colorLabel").is_none());
        assert_eq!(tile.adjustments["exposure"], 0.25);
    }
}

#[cfg(test)]
mod tile_batch_library_tests {
    use rawtonic_catalog::{Library, Mode};

    /// G53: a viewport batch of managed tiles opens the library once, and
    /// one tile job (lookup + render) takes one recipe snapshot per photo.
    /// The tiles' recipes stay each photo's own.
    #[test]
    fn a_tile_batch_opens_the_library_once_and_reads_one_recipe_per_tile() {
        let temp = tempfile::tempdir().unwrap();
        let lib = Library::create(&temp.path().join("Job"), "Job", Mode::Session).unwrap();
        let mut photos = Vec::new();
        for (index, name) in ["A.ARW", "B.ARW", "C.ARW"].iter().enumerate() {
            let source = lib.directory.join("Capture").join(name);
            std::fs::write(&source, b"raw").unwrap();
            let asset = lib.add_asset(&source).unwrap();
            lib.save_editor_state(
                &asset.id,
                &serde_json::json!({
                    "version": 1, "rating": 1, "tags": [],
                    "adjustments": { "exposure": f64::from(index as u8) + 0.5 }
                }),
            )
            .unwrap();
            let sidecar = lib.directory.join("Capture").join(format!("{name}.rrdata"));
            photos.push((source, sidecar));
        }
        // The last photograph is offline (its original is gone).
        std::fs::remove_file(&photos[2].0).unwrap();
        crate::session_bridge::KEPT_LIBRARY_OPENS.with(|opens| opens.set(0));
        crate::session_bridge::KEPT_RECIPE_READS.with(|reads| reads.set(0));
        crate::session_bridge::with_libraries_kept(|| {
            for (index, (source, sidecar)) in photos.iter().enumerate() {
                // Each tile: its lookup and its render ask twice.
                super::with_tile_job(|| {
                    for _ in 0..2 {
                        let tile = super::thumbnail_metadata(source, sidecar).unwrap();
                        assert_eq!(tile.adjustments["exposure"], f64::from(index as u8) + 0.5);
                        // The cache key's time stamp (an offline photograph's
                        // is the library's) and the proxy checks' master recipe.
                        assert!(super::source_mtime(source).is_some());
                        let master = crate::exif_processing::load_sidecar(sidecar);
                        assert_eq!(master.adjustments["exposure"], f64::from(index as u8) + 0.5);
                    }
                });
            }
        });
        assert_eq!(
            crate::session_bridge::KEPT_LIBRARY_OPENS.with(std::cell::Cell::get),
            1
        );
        assert_eq!(
            crate::session_bridge::KEPT_RECIPE_READS.with(std::cell::Cell::get),
            3
        );
        // Outside a batch each read opens its own again.
        super::thumbnail_metadata(&photos[0].0, &photos[0].1).unwrap();
        assert_eq!(
            crate::session_bridge::KEPT_LIBRARY_OPENS.with(std::cell::Cell::get),
            2
        );
    }

    /// COPYTILE1: a worker in the middle of a paste's tile takes up the tile
    /// of its undo. That one reads the recipe as it is now, from the library
    /// and from the sidecar; the first goes on with the one it began with.
    #[test]
    fn a_tile_taken_up_inside_another_reads_the_recipe_as_it_is_now() {
        let temp = tempfile::tempdir().unwrap();
        let lib = Library::create(&temp.path().join("Job"), "Job", Mode::Session).unwrap();
        let managed = lib.directory.join("Capture/A.ARW");
        std::fs::write(&managed, b"raw").unwrap();
        let asset = lib.add_asset(&managed).unwrap();
        let loose = temp.path().join("B.ARW");
        std::fs::write(&loose, b"raw").unwrap();
        let sidecar = |source: &std::path::Path| {
            std::path::PathBuf::from(format!("{}.rrdata", source.display()))
        };
        let write = |exposure: f64| {
            let state = serde_json::json!({
                "version": 1, "rating": 1, "tags": [],
                "adjustments": { "exposure": exposure }
            });
            lib.save_editor_state(&asset.id, &state).unwrap();
            std::fs::write(sidecar(&loose), state.to_string()).unwrap();
        };
        let exposures = || {
            [&managed, &loose].map(|source| {
                let tile = super::thumbnail_metadata(source, &sidecar(source)).unwrap();
                tile.adjustments["exposure"].as_f64().unwrap()
            })
        };
        write(1.5);
        super::with_tile_job(|| {
            assert_eq!(exposures(), [1.5, 1.5]);
            write(0.25);
            super::with_tile_job(|| assert_eq!(exposures(), [0.25, 0.25]));
            assert_eq!(exposures(), [1.5, 1.5]);
        });
    }
}

#[cfg(test)]
mod share_lookup_tests {

    /// HEIF and AVIF tiles get a new key with the PQ/HLG roll-off
    /// (2026-11-25), decided by the file name alone; a tile cached under the
    /// key before stays reachable while the original is unavailable.
    #[cfg(unix)]
    #[test]
    fn a_heif_tile_cached_before_the_hdr_rolloff_stays_while_the_original_is_away() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let cache = temp.path().join("cache");
        std::fs::create_dir(&cache).unwrap();
        let source = temp.path().join("IMG_0001.HIF");
        std::fs::write(&source, b"not read for the key").unwrap();
        let path = source.to_string_lossy().into_owned();
        let recipe = b"null";
        let new = super::compute_thumbnail_cache_hash(&path, recipe).unwrap();
        let before = super::thumbnail_hash_before_hdr_rolloff(
            &path,
            recipe,
            crate::preview_proxy::ENGINE_VERSION,
        )
        .unwrap();
        assert_ne!(new, before);
        assert_eq!(super::older_tile_keys(&path, recipe).first(), Some(&before));
        for size in ["small", "medium"] {
            std::fs::write(cache.join(format!("{before}_{size}.jpg")), b"tile").unwrap();
        }
        std::fs::set_permissions(&source, std::fs::Permissions::from_mode(0o000)).unwrap();
        let offline = std::fs::File::open(&source).is_err();
        let chosen = super::keep_tile_of_unavailable_original(
            &cache,
            &source,
            &serde_json::Value::Null,
            new.clone(),
            || super::older_tile_keys(&path, recipe),
        );
        std::fs::set_permissions(&source, std::fs::Permissions::from_mode(0o644)).unwrap();
        if offline {
            assert_eq!(chosen, before);
        }
        // Other files keep their key: no older one for the roll-off.
        let jpeg = temp.path().join("IMG_0002.JPG");
        std::fs::write(&jpeg, b"jpeg").unwrap();
        assert_eq!(
            super::thumbnail_hash_before_hdr_rolloff(
                &jpeg.to_string_lossy(),
                recipe,
                crate::preview_proxy::ENGINE_VERSION
            ),
            None
        );
    }

    /// A non-RAW tile of a new edit (a Reset's recipe) changes its key with
    /// renderVersion 21 (`source-gamut-v1`) and keeps the older key as a
    /// fallback; a saved edit, a photo without a recipe and a RAW keep
    /// theirs.
    #[test]
    fn a_non_raw_new_edit_tile_is_made_again_for_render_version_21() {
        let temp = tempfile::tempdir().unwrap();
        let jpeg = temp.path().join("IMG_0003.JPG");
        std::fs::write(&jpeg, b"not read for the key").unwrap();
        let path = jpeg.to_string_lossy().into_owned();
        let reset = b"{}";
        let new = super::compute_thumbnail_cache_hash(&path, reset).unwrap();
        let before = super::thumbnail_hash_before_source_gamut(
            &path,
            reset,
            crate::preview_proxy::ENGINE_VERSION,
        )
        .unwrap();
        assert_ne!(new, before);
        assert_eq!(super::older_tile_keys(&path, reset).first(), Some(&before));
        for kept in [&b"null"[..], br#"{"renderVersion":20,"exposure":1}"#] {
            assert_eq!(
                super::thumbnail_hash_before_source_gamut(
                    &path,
                    kept,
                    crate::preview_proxy::ENGINE_VERSION
                ),
                None
            );
        }
        let raw = temp.path().join("IMG_0003.CR3");
        std::fs::write(&raw, b"raw").unwrap();
        assert_eq!(
            super::thumbnail_hash_before_source_gamut(
                &raw.to_string_lossy(),
                reset,
                crate::preview_proxy::ENGINE_VERSION
            ),
            None
        );
    }

    /// A never-edited RAW's or a Reset's tile changes its key with
    /// renderVersion 26 (the defaults' render version); the fallback is the
    /// key the release before computed (25), tried first. A saved edit with
    /// its lens mode set keeps its key.
    #[cfg(unix)]
    #[test]
    fn a_raw_new_edit_tile_falls_back_to_render_version_25() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let cache = temp.path().join("cache");
        std::fs::create_dir(&cache).unwrap();
        let raw = temp.path().join("IMG_0006.ARW");
        std::fs::write(&raw, b"not read for the key").unwrap();
        let path = raw.to_string_lossy().into_owned();
        let reset = b"{}";
        let engine = crate::preview_proxy::ENGINE_VERSION;
        let new = super::compute_thumbnail_cache_hash(&path, reset).unwrap();
        let before = super::thumbnail_hash_before_wide_black(&path, reset, engine).unwrap();
        assert_ne!(new, before);
        // After the key from before the bright colour, which comes first.
        assert_eq!(super::older_tile_keys(&path, reset).get(1), Some(&before));
        // The previous release's tiles, cached under that key, are found
        // while the original is unavailable (an evicted cloud file).
        for size in ["small", "medium"] {
            std::fs::write(cache.join(format!("{before}_{size}.jpg")), b"tile").unwrap();
        }
        std::fs::set_permissions(&raw, std::fs::Permissions::from_mode(0o000)).unwrap();
        let offline = std::fs::File::open(&raw).is_err();
        let chosen = super::keep_tile_of_unavailable_original(
            &cache,
            &raw,
            &serde_json::json!({}),
            new.clone(),
            || super::older_tile_keys(&path, reset),
        );
        std::fs::set_permissions(&raw, std::fs::Permissions::from_mode(0o644)).unwrap();
        if offline {
            assert_eq!(chosen, before);
        }
        let lens_set = br#"{"renderVersion":25,"exposure":1,"lensCorrectionMode":"auto"}"#;
        assert_eq!(
            super::thumbnail_hash_before_wide_black(&path, lens_set, engine),
            None
        );
    }

    /// A RAW tile of a new edit (a Reset's recipe) changes its key again
    /// with renderVersion 25 (`path-to-white-v1`); the fallback is the key
    /// the release before computed (24 as the never-edited defaults'
    /// render version), tried first. A saved edit with its lens mode set
    /// keeps its key.
    #[test]
    fn a_raw_new_edit_tile_is_made_again_for_render_version_25() {
        let temp = tempfile::tempdir().unwrap();
        let raw = temp.path().join("IMG_0005.ARW");
        std::fs::write(&raw, b"not read for the key").unwrap();
        let path = raw.to_string_lossy().into_owned();
        let reset = b"{}";
        let engine = crate::preview_proxy::ENGINE_VERSION;
        let new = super::compute_thumbnail_cache_hash(&path, reset).unwrap();
        let before = super::thumbnail_hash_before_path_to_white(&path, reset, engine).unwrap();
        assert_ne!(new, before);
        // After the keys from before the bright colour and renderVersion 26.
        assert_eq!(super::older_tile_keys(&path, reset).get(2), Some(&before));
        let lens_set = br#"{"renderVersion":24,"exposure":1,"lensCorrectionMode":"auto"}"#;
        assert_eq!(
            super::thumbnail_hash_before_path_to_white(&path, lens_set, engine),
            None
        );
    }

    /// A never-edited RAW's tile key names the source facts version
    /// (LCOMP1 raised it to 25): while the original is unavailable, the tile
    /// cached by the previous version is found (an exposure-only preset,
    /// no lens mode); a recipe with a lens mode keeps its one key.
    #[test]
    fn a_never_edited_tile_of_the_previous_facts_version_is_found() {
        let temp = tempfile::tempdir().unwrap();
        let raw = temp.path().join("IMG_5395.CR2");
        std::fs::write(&raw, b"not read for the key").unwrap();
        let path = raw.to_string_lossy().into_owned();
        let engine = crate::preview_proxy::ENGINE_VERSION;
        let preset = br#"{"exposure":0.5}"#;
        let new = super::compute_thumbnail_cache_hash(&path, preset).unwrap();
        let before = super::thumbnail_hashes_before_facts(&path, preset, engine);
        assert!(!before.is_empty() && !before.contains(&new));
        let older = super::older_tile_keys(&path, preset);
        assert!(before.iter().all(|key| older.contains(key)));
        // Back to the current version afterwards.
        assert_eq!(
            super::compute_thumbnail_cache_hash(&path, preset).unwrap(),
            new
        );
        let lens_set = br#"{"exposure":0.5,"lensCorrectionMode":"manual"}"#;
        assert!(super::thumbnail_hashes_before_facts(&path, lens_set, engine).is_empty());
    }

    /// Every facts version since the oldest release keys an offline tile
    /// that is still looked for: a tile cached by 0.1.0-beta.1 (facts 24)
    /// is found two version bumps later, not only the one just before.
    #[test]
    fn a_never_edited_tile_of_the_oldest_release_is_found() {
        let temp = tempfile::tempdir().unwrap();
        let raw = temp.path().join("IMG_1995.CR2");
        std::fs::write(&raw, b"not read for the key").unwrap();
        let path = raw.to_string_lossy().into_owned();
        let engine = crate::preview_proxy::ENGINE_VERSION;
        let preset = br#"{"exposure":0.5}"#;
        let beta1 = super::thumbnail_hash_for_facts(
            &path,
            preset,
            engine,
            super::OLDEST_RELEASED_FACTS_VERSION,
        )
        .unwrap();
        let previous = super::thumbnail_hash_for_facts(
            &path,
            preset,
            engine,
            rawtonic_engine::source_facts::VERSION - 1,
        )
        .unwrap();
        assert_ne!(beta1, previous);
        let older = super::older_tile_keys(&path, preset);
        assert!(older.contains(&beta1) && older.contains(&previous));
    }

    /// A RAW tile of a new edit (a Reset's recipe) changes its key with
    /// renderVersion 22 (`base-colour-v1`); the fallback is the key the
    /// release before computed, with 21 as the never-edited defaults'
    /// render version, so a tile cached then is found while the original
    /// is offline. A saved edit with its lens mode set keeps its key.
    #[test]
    fn a_raw_new_edit_tile_is_made_again_for_render_version_22() {
        let temp = tempfile::tempdir().unwrap();
        let raw = temp.path().join("IMG_0004.ARW");
        std::fs::write(&raw, b"not read for the key").unwrap();
        let path = raw.to_string_lossy().into_owned();
        let reset = b"{}";
        let new = super::compute_thumbnail_cache_hash(&path, reset).unwrap();
        let before = super::thumbnail_hash_before_base_colour(
            &path,
            reset,
            crate::preview_proxy::ENGINE_VERSION,
        )
        .unwrap();
        assert_ne!(new, before);
        assert!(super::older_tile_keys(&path, reset).contains(&before));
        // The release before's key of a saved RAW recipe without a lens
        // mode, built from its parts (`raw_thumbnail_cache_renders_new_recipes_again`)
        // with render version 21.
        let modified = std::fs::metadata(&raw)
            .unwrap()
            .modified()
            .unwrap()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let saved = br#"{"exposure":1}"#;
        let mut hasher = blake3::Hasher::new();
        hasher.update(path.as_bytes());
        hasher.update(&modified.to_le_bytes());
        hasher.update(saved);
        hasher.update(b"\0embedded-raw-orientation-v1");
        hasher.update(format!("\0raw-engine-{}", crate::preview_proxy::ENGINE_VERSION).as_bytes());
        hasher.update(b"\0display-copy-keeps-beyond-srgb-v1\0");
        hasher.update(
            format!(
                "\0never-edited-defaults-{}-21",
                rawtonic_engine::source_facts::VERSION
            )
            .as_bytes(),
        );
        assert_eq!(
            super::thumbnail_hash_before_base_colour(
                &path,
                saved,
                crate::preview_proxy::ENGINE_VERSION
            ),
            Some(hasher.finalize().to_hex().to_string())
        );
        // A Reset's tile as 0.1.0-alpha.22 cached it (neither the base colour
        // nor the colour noise tag): the fallback, so the lookup finds it
        // while the original is unavailable.
        let mut hasher = blake3::Hasher::new();
        hasher.update(path.as_bytes());
        hasher.update(&modified.to_le_bytes());
        hasher.update(reset);
        hasher.update(b"\0embedded-raw-orientation-v1");
        hasher.update(format!("\0raw-engine-{}", crate::preview_proxy::ENGINE_VERSION).as_bytes());
        hasher.update(b"\0display-copy-keeps-beyond-srgb-v1\0");
        hasher.update(
            format!(
                "\0never-edited-defaults-{}-21",
                rawtonic_engine::source_facts::VERSION
            )
            .as_bytes(),
        );
        hasher.update(b"\0new-edit-responses-v1");
        let alpha22 = hasher.finalize().to_hex().to_string();
        assert_eq!(before, alpha22);
        assert!(super::older_tile_keys(&path, reset).contains(&alpha22));
        let lens_set = br#"{"renderVersion":21,"exposure":1,"lensCorrectionMode":"auto"}"#;
        assert_eq!(
            super::thumbnail_hash_before_base_colour(
                &path,
                lens_set,
                crate::preview_proxy::ENGINE_VERSION
            ),
            None
        );
    }

    /// A developed RAW tile of a new recipe (a Reset's) changes its key with
    /// `colorNoiseVersion` 12 (`colour-noise-v12`); the fallback is the key
    /// before it, so a tile cached then is found while the original is
    /// offline. A saved edit (it keeps version 11 without colour noise
    /// settings, or names its filter), a never-edited RAW without defaults or
    /// a proxy (the camera's preview) and a JPEG keep their keys.
    #[test]
    fn a_raw_tile_left_to_the_default_colour_noise_is_made_again_for_version_12() {
        let temp = tempfile::tempdir().unwrap();
        let raw = temp.path().join("IMG_0005.ARW");
        std::fs::write(&raw, b"not read for the key").unwrap();
        let path = raw.to_string_lossy().into_owned();
        for recipe in [&b"{}"[..], br#"{"sourceFrameVersion":3}"#] {
            let new = super::compute_thumbnail_cache_hash(&path, recipe).unwrap();
            let before = super::thumbnail_hash_before_colour_noise(
                &path,
                recipe,
                crate::preview_proxy::ENGINE_VERSION,
            )
            .unwrap();
            assert_ne!(new, before);
            // Fourth: renderVersion 25's path to white, 26's wide shadow
            // means and the bright colour came after it.
            assert_eq!(super::older_tile_keys(&path, recipe).get(3), Some(&before));
        }
        for kept in [
            &b"null"[..],
            br#"{"exposure":1}"#,
            br#"{"exposure":1,"colorNoiseReduction":25,"colorNoiseVersion":11}"#,
            br#"{"exposure":1,"colorNoiseReduction":25}"#,
        ] {
            assert_eq!(
                super::thumbnail_hash_before_colour_noise(
                    &path,
                    kept,
                    crate::preview_proxy::ENGINE_VERSION
                ),
                None
            );
        }
        let jpeg = temp.path().join("IMG_0005.JPG");
        std::fs::write(&jpeg, b"jpeg").unwrap();
        assert_eq!(
            super::thumbnail_hash_before_colour_noise(
                &jpeg.to_string_lossy(),
                b"{}",
                crate::preview_proxy::ENGINE_VERSION
            ),
            None
        );
    }

    /// Develop defaults for RAWs only leave a JPEG's tile key as it was;
    /// defaults for every file make its tile again for renderVersion 21.
    #[test]
    fn develop_defaults_retag_non_raw_tiles_only_when_they_apply_to_them() {
        // The defaults are process-wide: run in a child process of its own.
        const CHILD: &str = "RAWTONIC_SOURCE_GAMUT_DEFAULTS_TEST_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let test = concat!(
                "file_management::thumbnails::tests::",
                "develop_defaults_retag_non_raw_tiles_only_when_they_apply_to_them"
            );
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", test])
                .env(CHILD, "1")
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stdout)
            );
            return;
        }
        let temp = tempfile::tempdir().unwrap();
        let jpeg = temp.path().join("IMG_0004.JPG");
        std::fs::write(&jpeg, b"not read for the key").unwrap();
        let path = jpeg.to_string_lossy().into_owned();
        for (raw_only, retagged) in [(true, false), (false, true)] {
            rawtonic_engine::develop_defaults::set_current(
                serde_json::from_value(serde_json::json!({
                    "rawOnly": raw_only,
                    "global": {"settings": {"exposure": 0.5}}
                }))
                .unwrap(),
            );
            assert_eq!(
                super::thumbnail_hash_before_source_gamut(
                    &path,
                    b"null",
                    crate::preview_proxy::ENGINE_VERSION
                )
                .is_some(),
                retagged,
                "rawOnly {raw_only}"
            );
        }
    }

    fn set_mtime(path: &std::path::Path, time: std::time::SystemTime) {
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(time)
            .unwrap();
    }
    /// A cached developed tile is found without opening its original (GRD1:
    /// an open is a server round trip on a share, 7–25 ms per tile on
    /// Wi-Fi); the folder listing reads the sidecar from its file and the
    /// lookup after it takes that read while the sidecar is unchanged; an
    /// edit made meanwhile is read and asks for a new tile.
    #[test]
    fn a_cached_tile_is_looked_up_without_opening_its_original_or_reading_its_sidecar_again() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("photo.NEF");
        std::fs::write(&source, b"raw").unwrap();
        let sidecar = temp.path().join("photo.NEF.rrdata");
        std::fs::write(
            &sidecar,
            br#"{"version":1,"rating":3,"adjustments":{"exposure":0.5}}"#,
        )
        .unwrap();
        let listed = std::fs::metadata(&sidecar).unwrap().modified().unwrap();
        let path = source.to_str().unwrap();
        let cache = temp.path().join("cache");
        std::fs::create_dir(&cache).unwrap();
        let settings = crate::AppSettings::default();
        let lookup = || {
            rawtonic_export::sidecars::with_sidecars_kept(|| {
                super::ThumbnailCacheEntry::lookup(path, &cache, &settings, |_, _| {
                    panic!("no cloud sidecar")
                })
                .unwrap()
            })
        };
        let list = || {
            crate::file_management::listing::resolve_image_metadata(
                &source, &sidecar, false, &settings,
            )
            .rating
        };
        let rewrite_unchanged = |rating: u8| {
            std::fs::write(
                &sidecar,
                format!(r#"{{"version":1,"rating":{rating},"adjustments":{{"exposure":0.5}}}}"#),
            )
            .unwrap();
            set_mtime(&sidecar, listed);
        };
        let entry = lookup();
        assert_eq!(entry.rating, Some(3));
        for tile in [&entry.small, &entry.medium] {
            std::fs::write(tile, b"cached tile").unwrap();
        }

        // Same size, same file, time put back: nothing tells it changed.
        // Opening the folder again reads the file all the same.
        rewrite_unchanged(6);
        assert_eq!(list(), 6, "the listing took an earlier read");

        // The lookup after it takes the listing's read, and finds the
        // cached tile without opening the original.
        rewrite_unchanged(4);
        crate::preview_proxy::SOURCE_OPENS.with(|opens| opens.set(0));
        let cached = lookup();
        assert_eq!(cached.rating, Some(6), "the sidecar was read again");
        assert!(cached.cached().is_some());
        assert_eq!(
            crate::preview_proxy::SOURCE_OPENS.with(std::cell::Cell::get),
            0,
            "the original was opened"
        );

        // Edited meanwhile (a new time): read, and a new tile is asked for.
        std::fs::write(
            &sidecar,
            br#"{"version":1,"rating":4,"adjustments":{"exposure":0.7}}"#,
        )
        .unwrap();
        set_mtime(&sidecar, listed + std::time::Duration::from_secs(2));
        let edited = lookup();
        assert_eq!(edited.rating, Some(4));
        assert!(edited.cached().is_none());
    }

    /// An edited photo with a Standard preview whose tile is still to be
    /// made: its keys (the current one and those an older tile may have)
    /// each ask whether the preview stands for the recipe, and that asks
    /// whether the original is available; one lookup opens it once at most
    /// (GRD2 review: up to four more opens per tile on a share).
    #[test]
    fn a_lookup_asks_once_whether_the_original_is_available() {
        let temp = tempfile::tempdir().unwrap();
        let session = temp.path().join("Job");
        std::fs::create_dir_all(session.join("Capture")).unwrap();
        std::fs::write(session.join("session.json"), "{}").unwrap();
        std::fs::write(session.join("session.sqlite"), "").unwrap();
        let source = session.join("Capture").join("A.NEF");
        std::fs::write(&source, b"raw").unwrap();
        std::fs::write(
            source.with_file_name("A.NEF.rrdata"),
            br#"{"version":1,"rating":2,"adjustments":{"exposure":0.5}}"#,
        )
        .unwrap();
        let image = image::DynamicImage::ImageRgb32F(image::Rgb32FImage::from_pixel(
            8,
            6,
            image::Rgb([0.5, 0.4, 0.3]),
        ));
        crate::preview_proxy::write_for_test(&source, &image, 8);
        let cache = temp.path().join("cache");
        std::fs::create_dir(&cache).unwrap();
        let settings = crate::AppSettings::default();
        crate::preview_proxy::SOURCE_OPENS.with(|opens| opens.set(0));
        let entry = rawtonic_export::sidecars::with_sidecars_kept(|| {
            super::ThumbnailCacheEntry::lookup(
                source.to_str().unwrap(),
                &cache,
                &settings,
                |_, _| panic!("no cloud sidecar"),
            )
            .unwrap()
        });
        assert!(entry.cached().is_none());
        assert_eq!(entry.rating, Some(2));
        assert!(
            crate::preview_proxy::SOURCE_OPENS.with(std::cell::Cell::get) <= 1,
            "opens {}",
            crate::preview_proxy::SOURCE_OPENS.with(std::cell::Cell::get)
        );
        // Outside a lookup the original is asked as it is now.
        std::fs::remove_file(&source).unwrap();
        assert!(!crate::preview_proxy::source_available(&source));
    }

    /// A never-edited RAW's tile is its camera preview, cached under its
    /// own key: looking it up opens the original neither while the tile is
    /// still to be made nor once it is cached (GRD2: one open per lookup,
    /// two for an ORF, 18 ms each on a Wi-Fi share), as long as no older
    /// tile could stand in for an unavailable original; the keys it asks
    /// for share one look for a library beside the photo.
    #[test]
    fn a_never_edited_raw_is_looked_up_without_opening_its_original() {
        let temp = tempfile::tempdir().unwrap();
        let cache = temp.path().join("cache");
        std::fs::create_dir(&cache).unwrap();
        let settings = crate::AppSettings::default();
        for name in ["photo.NEF", "photo.ORF"] {
            let source = temp.path().join(name);
            std::fs::write(&source, b"raw").unwrap();
            let path = source.to_str().unwrap();
            let lookup = || {
                crate::preview_proxy::SOURCE_OPENS.with(|opens| opens.set(0));
                super::LABEL_READS.with(|reads| reads.set(0));
                let entry = rawtonic_export::sidecars::with_sidecars_kept(|| {
                    super::ThumbnailCacheEntry::lookup(path, &cache, &settings, |_, _| {
                        panic!("no cloud sidecar")
                    })
                    .unwrap()
                });
                // Its label (a library's manifests looked for beside it)
                // once for all the keys asked.
                assert_eq!(super::LABEL_READS.with(std::cell::Cell::get), 1);
                let opens = crate::preview_proxy::SOURCE_OPENS.with(std::cell::Cell::get);
                (entry, opens)
            };
            let (missing, opens) = lookup();
            assert!(missing.cached().is_none());
            assert_eq!(
                opens, 0,
                "{name}: the original was opened for a tile to make"
            );
            let embedded = super::embedded_thumbnail_hash(path).unwrap();
            for size in ["small", "medium"] {
                std::fs::write(cache.join(format!("{embedded}_{size}.jpg")), b"tile").unwrap();
            }
            let (cached, opens) = lookup();
            assert!(cached.cached().is_some());
            assert!(cached.small.ends_with(format!("{embedded}_small.jpg")));
            assert_eq!(
                opens, 0,
                "{name}: the original was opened for a cached tile"
            );
        }
    }
}

#[cfg(test)]
mod source_preview_tests {
    use super::TileFolders;
    #[test]
    fn a_thumbnail_just_made_is_read_as_its_cached_file() {
        let temp = tempfile::tempdir().unwrap();
        let medium = temp.path().join("hash_medium.jpg");
        let generated =
            image::DynamicImage::ImageRgb8(image::RgbImage::from_fn(1600, 1000, |x, y| {
                image::Rgb([(x % 256) as u8, (y % 256) as u8, ((x ^ y) % 256) as u8])
            }));
        // What a later reading opens: the cached file.
        std::fs::write(&medium, super::encode_thumbnail(&generated, 1280).unwrap()).unwrap();
        let later = image::open(&medium).unwrap();
        assert_ne!(later, generated);
        // The first reading, whether or not that file was written.
        assert_eq!(super::as_cached("photo.jpg", generated, 1280), later);
    }

    #[test]
    fn an_announced_medium_thumbnail_is_found_while_its_file_is_cached() {
        let temp = tempfile::tempdir().unwrap();
        let medium = temp.path().join("hash_medium.jpg");
        std::fs::write(&medium, b"jpeg").unwrap();
        let photo = temp.path().join("photo.ARW");
        let photo = photo.to_str().unwrap();
        assert_eq!(super::announced_medium_thumbnail(photo), None);
        super::note_announced_medium(photo, medium.to_str().unwrap());
        assert_eq!(
            super::announced_medium_thumbnail(photo),
            Some(medium.clone())
        );
        std::fs::remove_file(&medium).unwrap();
        assert_eq!(super::announced_medium_thumbnail(photo), None);
    }

    #[test]
    fn a_tile_developed_without_its_lut_is_kept_apart_and_made_again() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("photo.jpg");
        std::fs::write(&source, b"source unchanged").unwrap();
        let path = source.to_str().unwrap();
        let lut = temp.path().join("look.cube");
        let recipe = serde_json::to_vec(&serde_json::json!({
            "lutPath": lut.to_str().unwrap(), "lutIntensity": 100
        }))
        .unwrap();
        let key = || super::thumbnail_hash_for_engine(path, &recipe, 1).unwrap();
        // A missing LUT file keeps a stable key.
        let missing = key();
        assert_eq!(missing, key());
        std::fs::write(&lut, b"LUT_3D_SIZE 2\n").unwrap();
        let first = key();
        assert_ne!(missing, first);
        assert_eq!(first, key());
        // Edited in place (same size, new mtime) and replaced (new size).
        let file = std::fs::OpenOptions::new().write(true).open(&lut).unwrap();
        file.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(5))
            .unwrap();
        drop(file);
        let touched = key();
        assert_ne!(first, touched);
        std::fs::write(&lut, b"LUT_3D_SIZE 2\n# edited\n").unwrap();
        assert_ne!(touched, key());
        // The key made before the stamp stays among the older keys, so a
        // cloud-only original still finds its tile.
        let unstamped = super::thumbnail_hash_before_lut_stamp(path, &recipe, 1).unwrap();
        assert_ne!(unstamped, key());
        assert!(super::older_tile_keys_of_engine(path, &recipe, 1).contains(&unstamped));
        // Tiles made before 2026-11-22 (black without their LUT) are made
        // again; an offline original still finds its older tile.
        let before = super::thumbnail_hash_before_refreshes(
            path,
            &recipe,
            crate::preview_proxy::ENGINE_VERSION,
        )
        .unwrap();
        assert_ne!(before, key());
        let plain = b"{\"exposure\":1}";
        assert_eq!(
            super::thumbnail_hash_for_engine(path, plain, 1),
            super::thumbnail_hash_before_refreshes(
                path,
                plain,
                crate::preview_proxy::ENGINE_VERSION
            )
        );

        let cache = temp.path().join("thumbnails");
        std::fs::create_dir(&cache).unwrap();
        let mut entry = super::ThumbnailCacheEntry {
            modified: None,
            developed_hash: key(),
            embedded_hash: None,
            small: cache.join("unused"),
            medium: cache.join("unused"),
            rating: None,
            is_edited: None,
            lut: Some(lut.to_str().unwrap().to_string()),
            lut_missing: true,
        };
        let image = image::DynamicImage::new_rgb8(8, 8);
        let settings = crate::AppSettings::default();
        entry
            .save(
                path,
                &image,
                TileShows::Developed,
                &settings,
                &TileFolders::new(None, &cache),
            )
            .unwrap();
        // Shown now, but not found by the next lookup, which develops again.
        assert!(entry.small.is_file());
        assert!(super::thumbnail_files_exist(
            &cache,
            &super::lut_missing_hash(&key())
        ));
        assert!(!super::thumbnail_files_exist(&cache, &key()));
        entry.lut_missing = false;
        entry
            .save(
                path,
                &image,
                TileShows::Developed,
                &settings,
                &TileFolders::new(None, &cache),
            )
            .unwrap();
        assert!(super::thumbnail_files_exist(&cache, &key()));
    }

    #[test]
    fn embedded_pixels_survive_an_engine_upgrade_but_decoded_pixels_do_not() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("photo.ARW");
        std::fs::write(&source, b"source unchanged").unwrap();
        let path = source.to_str().unwrap();
        let camera = super::embedded_thumbnail_hash(path).unwrap();
        let old = super::thumbnail_hash_for_engine(path, b"null", 1).unwrap();
        let new = super::thumbnail_hash_for_engine(path, b"null", 2).unwrap();
        assert_ne!(old, new);
        assert_ne!(camera, old);
        assert_ne!(camera, new);
        let cache = temp.path().join("thumbnails");
        std::fs::create_dir(&cache).unwrap();
        let mut entry = super::ThumbnailCacheEntry {
            modified: None,
            developed_hash: old,
            embedded_hash: Some(camera.clone()),
            small: cache.join("unused"),
            medium: cache.join("unused"),
            rating: None,
            is_edited: None,
            lut: None,
            lut_missing: false,
        };
        let image = image::DynamicImage::new_rgb8(8, 8);
        let settings = crate::AppSettings::default();
        entry
            .save(
                path,
                &image,
                TileShows::CameraPicture,
                &settings,
                &TileFolders::new(None, &cache),
            )
            .unwrap();
        let before = std::fs::read(&entry.medium).unwrap();
        assert_eq!(
            super::preferred_thumbnail_hash(&cache, &new, Some(&camera), true),
            camera
        );
        assert_eq!(
            super::preferred_thumbnail_hash(&cache, &new, Some(&camera), false),
            new
        );
        entry.developed_hash = new;
        // The same camera key still names the persisted pixels after upgrade.
        assert_eq!(super::embedded_thumbnail_hash(path).unwrap(), camera);
        assert_eq!(
            std::fs::read(cache.join(format!("{camera}_medium.jpg"))).unwrap(),
            before
        );
        // A decode fallback is saved under the new engine key, never camera's.
        entry
            .save(
                path,
                &image,
                TileShows::Developed,
                &settings,
                &TileFolders::new(None, &cache),
            )
            .unwrap();
        assert_ne!(entry.medium, cache.join(format!("{camera}_medium.jpg")));
        assert_eq!(
            std::fs::read(cache.join(format!("{camera}_medium.jpg"))).unwrap(),
            before
        );
        assert!(!super::embedded_thumbnail_allowed(
            path,
            br#"{"exposure":1}"#,
            &settings
        ));
        let mut decode = settings;
        decode.always_decode_raw_thumbnails = Some(true);
        assert!(!super::embedded_thumbnail_allowed(path, b"null", &decode));
    }

    #[test]
    fn unreadable_proxy_does_not_hide_a_cached_camera_pair() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::write(temp.path().join("session.json"), br#"{"id":"stale-proxy"}"#).unwrap();
        let source = temp.path().join("Capture/photo.ARW");
        std::fs::create_dir_all(source.parent().unwrap()).unwrap();
        std::fs::write(&source, b"unchanged source").unwrap();
        let proxy = crate::preview_proxy::proxy_path(&source).unwrap();
        std::fs::create_dir_all(proxy.parent().unwrap()).unwrap();
        std::fs::write(&proxy, b"unreadable old proxy").unwrap();
        let path = source.to_str().unwrap();
        let settings = crate::AppSettings::default();
        assert!(super::embedded_thumbnail_allowed(path, b"null", &settings));
        let camera = super::embedded_thumbnail_hash(path).unwrap();
        let cache = temp.path().join("thumbnails");
        std::fs::create_dir(&cache).unwrap();
        let mut entry = super::ThumbnailCacheEntry {
            modified: None,
            developed_hash: "a".repeat(64),
            embedded_hash: Some(camera.clone()),
            small: cache.join("unused"),
            medium: cache.join("unused"),
            rating: None,
            is_edited: None,
            lut: None,
            lut_missing: false,
        };
        entry
            .save(
                path,
                &image::DynamicImage::new_rgb8(8, 8),
                TileShows::CameraPicture,
                &settings,
                &TileFolders::new(None, &cache),
            )
            .unwrap();
        assert_eq!(
            super::preferred_thumbnail_hash(
                &cache,
                &entry.developed_hash,
                Some(&camera),
                super::embedded_thumbnail_allowed(path, b"null", &settings)
            ),
            camera
        );
        let image = image::DynamicImage::new_rgb8(8, 8);
        let variant = crate::image_loader::decode_variant(&serde_json::Value::Null, path);
        let mut key = crate::preview_proxy::current_key(&source, &settings, variant).unwrap();
        key.engine -= 1;
        std::fs::write(&proxy, crate::preview_proxy::encode(&image, 8, 8, key)).unwrap();
        assert!(
            super::embedded_thumbnail_allowed(path, b"null", &settings),
            "stale engine header must not hide camera cache"
        );
        let key = crate::preview_proxy::current_key(&source, &settings, variant).unwrap();
        let mut bytes = crate::preview_proxy::encode(&image, 8, 8, key);
        let header_len = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
        bytes.truncate(12 + header_len);
        std::fs::write(&proxy, bytes).unwrap();
        assert!(!super::embedded_thumbnail_allowed(path, b"null", &settings));
        assert!(crate::preview_proxy::read(&source, &settings).is_none());
        // The generator falls back to camera pixels for this damaged payload.
        // Its normal-key backfill ensures the next lookup can hit as well.
        entry
            .save(
                path,
                &image,
                TileShows::CameraPicture,
                &settings,
                &TileFolders::new(None, &cache),
            )
            .unwrap();
        let selected = super::preferred_thumbnail_hash(
            &cache,
            &entry.developed_hash,
            Some(&camera),
            super::embedded_thumbnail_allowed(path, b"null", &settings),
        );
        assert_eq!(selected, entry.developed_hash);
        assert!(cache.join(format!("{selected}_medium.jpg")).is_file());
    }

    #[test]
    fn saving_many_edits_keeps_one_pair_and_preserves_camera_and_other_copies() {
        let temp = tempfile::tempdir().unwrap();
        let cache = temp.path().join("thumbnails");
        std::fs::create_dir(&cache).unwrap();
        let path = temp.path().join("photo.ARW").to_string_lossy().into_owned();
        let camera = "c".repeat(64);
        let copy = "d".repeat(64);
        for hash in [&camera, &copy] {
            for size in ["small", "medium"] {
                std::fs::write(cache.join(format!("{hash}_{size}.jpg")), b"keep").unwrap();
            }
        }
        super::supersede_thumbnail(&cache, &format!("{path}?vc=1"), &copy).unwrap();
        for edit in 0..20 {
            let hash = blake3::hash(&[edit]).to_hex().to_string();
            for size in ["small", "medium"] {
                std::fs::write(cache.join(format!("{hash}_{size}.jpg")), b"edit").unwrap();
            }
            super::supersede_thumbnail(&cache, &path, &hash).unwrap();
        }
        assert_eq!(
            std::fs::read_dir(&cache).unwrap().count(),
            8,
            "three pairs plus two per-copy indexes"
        );
        assert_eq!(
            std::fs::read(cache.join(format!("{camera}_small.jpg"))).unwrap(),
            b"keep"
        );
        assert_eq!(
            std::fs::read(cache.join(format!("{copy}_medium.jpg"))).unwrap(),
            b"keep"
        );
    }

    #[test]
    fn superseded_cache_removal_respects_readers_and_refuses_escape() {
        let temp = tempfile::tempdir().unwrap();
        let cache = temp.path().join("thumbnails");
        std::fs::create_dir(&cache).unwrap();
        let file = cache.join("cached.jpg");
        std::fs::write(&file, b"cache").unwrap();
        let pin = crate::storage_fs::pin_file(&file);
        assert!(!crate::storage_fs::remove_cache_entry(temp.path(), &cache, "cached.jpg").unwrap());
        drop(pin);
        assert!(crate::storage_fs::remove_cache_entry(temp.path(), &cache, "cached.jpg").unwrap());
        assert!(
            crate::storage_fs::remove_cache_entry(temp.path(), &cache, "../original.ARW").is_err()
        );
        #[cfg(unix)]
        {
            let original = temp.path().join("original.ARW");
            std::fs::write(&original, b"original").unwrap();
            std::os::unix::fs::symlink(&original, cache.join("link.jpg")).unwrap();
            assert!(
                crate::storage_fs::remove_cache_entry(temp.path(), &cache, "link.jpg").is_err()
            );
            assert_eq!(std::fs::read(original).unwrap(), b"original");
        }
    }

    #[tokio::test]
    async fn restoration_jobs_are_bounded_before_decoder_work() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        let active = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let slot = crate::state::thumbnails::ThumbnailState::default().restoration_slot;
        let mut jobs = tokio::task::JoinSet::new();
        for index in 0..8 {
            let active = active.clone();
            let peak = peak.clone();
            let slot = slot.clone();
            jobs.spawn(async move {
                super::restoration_job(slot, move || {
                    let running = active.fetch_add(1, Ordering::SeqCst) + 1;
                    peak.fetch_max(running, Ordering::SeqCst);
                    std::thread::sleep(std::time::Duration::from_millis(20));
                    active.fetch_sub(1, Ordering::SeqCst);
                    index
                })
                .await
                .unwrap()
            });
        }
        let mut completed = Vec::new();
        while let Some(result) = jobs.join_next().await {
            completed.push(result.unwrap());
        }
        completed.sort();
        assert_eq!(completed, (0..8).collect::<Vec<_>>());
        assert_eq!(active.load(Ordering::SeqCst), 0);
        assert_eq!(
            peak.load(Ordering::SeqCst),
            1,
            "cache misses must not fan out unbounded decodes"
        );
    }

    #[test]
    fn concurrent_thumbnail_writers_keep_each_owners_current_pair() {
        let root = tempfile::tempdir().unwrap();
        let cache = root.path().join("thumbnails");
        std::fs::create_dir(&cache).unwrap();
        std::thread::scope(|scope| {
            for i in 0..16 {
                let cache = &cache;
                scope.spawn(move || {
                    let owner = format!("photo-{}.arw", i % 4);
                    let hash = format!("{i:064x}");
                    for size in ["small", "medium"] {
                        super::cache_thumbnail(
                            &cache.join(format!("{hash}_{size}.jpg")),
                            hash.as_bytes(),
                        )
                        .unwrap();
                    }
                    super::supersede_thumbnail(cache, &owner, &hash).unwrap();
                });
            }
        });
        for i in 0..4 {
            let owner = format!("photo-{i}.arw");
            let label = super::cache_label(&owner, std::path::Path::new(&owner));
            let key = blake3::hash(label.as_bytes()).to_hex();
            let hash = std::fs::read_to_string(cache.join(format!("{key}.latest"))).unwrap();
            assert_eq!(usize::from_str_radix(&hash, 16).unwrap() % 4, i);
            for size in ["small", "medium"] {
                assert_eq!(
                    std::fs::read_to_string(cache.join(format!("{hash}_{size}.jpg"))).unwrap(),
                    hash
                );
            }
        }
    }

    #[test]
    fn cached_thumbnail_can_be_replaced_without_changing_its_bytes() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("small.jpg");
        super::cache_thumbnail(&path, b"first").unwrap();
        super::cache_thumbnail(&path, b"second").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"second");
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn cached_thumbnail_never_follows_a_symlink() {
        let directory = tempfile::tempdir().unwrap();
        let original = directory.path().join("original.jpg");
        std::fs::write(&original, b"original").unwrap();
        let cache = directory.path().join("small.jpg");
        std::os::unix::fs::symlink(&original, &cache).unwrap();
        assert!(super::cache_thumbnail(&cache, b"thumbnail").is_err());
        assert_eq!(std::fs::read(&original).unwrap(), b"original");
    }

    use super::*;

    /// The import dialog's preview of a photograph not yet in the library:
    /// small, upright, and the file is only read.
    #[test]
    fn previews_a_source_photograph_small_without_touching_it() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("card.png");
        image::RgbImage::from_pixel(1200, 800, image::Rgb([200, 120, 40]))
            .save(&source)
            .unwrap();
        let before = fs::read(&source).unwrap();
        let modified = fs::metadata(&source).unwrap().modified().unwrap();
        let jpeg = source_preview_jpeg(&source, 320).expect("a preview");
        let preview = image::load_from_memory(&jpeg).unwrap();
        assert_eq!((preview.width(), preview.height()), (320, 213));
        assert_eq!(fs::read(&source).unwrap(), before);
        assert_eq!(fs::metadata(&source).unwrap().modified().unwrap(), modified);
        assert_eq!(
            fs::read_dir(directory.path()).unwrap().count(),
            1,
            "nothing written"
        );
        assert!(source_preview_jpeg(&directory.path().join("missing.ARW"), 320).is_none());
        let broken = directory.path().join("broken.ARW");
        fs::write(&broken, b"not a raw file").unwrap();
        assert!(source_preview_jpeg(&broken, 320).is_none());
    }

    fn jpeg_bytes(width: u32, height: u32) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        image::RgbImage::from_fn(width, height, |x, y| {
            image::Rgb([(x % 256) as u8, (y % 256) as u8, 90])
        })
        .write_to(&mut out, image::ImageFormat::Jpeg)
        .unwrap();
        out.into_inner()
    }

    /// A TIFF-based RAW container (as DNG, NEF, ARW…) whose only image is an
    /// embedded camera JPEG, with the camera's orientation in IFD0.
    fn raw_with_embedded_jpeg(jpeg: &[u8], orientation: u16) -> Vec<u8> {
        let entries: [(u16, u16, u32); 5] = [
            (259, 3, 7),
            (262, 3, 32803), // TIFF/EP CFA marks this as a camera RAW.
            (273, 4, 8 + 2 + 5 * 12 + 4),
            (274, 3, orientation as u32),
            (279, 4, jpeg.len() as u32),
        ];
        let mut file = b"II*\0".to_vec();
        file.extend(8u32.to_le_bytes());
        file.extend((entries.len() as u16).to_le_bytes());
        for (tag, kind, value) in entries {
            file.extend(tag.to_le_bytes());
            file.extend(kind.to_le_bytes());
            file.extend(1u32.to_le_bytes());
            file.extend(value.to_le_bytes());
        }
        file.extend(0u32.to_le_bytes());
        file.extend(jpeg);
        file
    }

    fn untouched(directory: &Path, files: &[(&Path, Vec<u8>, std::time::SystemTime)]) {
        for (path, bytes, modified) in files {
            assert_eq!(&fs::read(path).unwrap(), bytes);
            assert_eq!(&fs::metadata(path).unwrap().modified().unwrap(), modified);
        }
        assert_eq!(
            fs::read_dir(directory).unwrap().count(),
            files.len(),
            "nothing written"
        );
    }

    /// On a memory card (a camera's DCIM folder here) the import dialog
    /// reads photographs into memory instead of mapping them, so a card
    /// pulled meanwhile fails a read instead of killing the app (SIGBUS);
    /// the previews are the same.
    #[test]
    fn photographs_on_a_card_are_read_not_memory_mapped_for_import_previews() {
        let directory = tempfile::tempdir().unwrap();
        let card = directory.path().join("DCIM/100MSDCF");
        fs::create_dir_all(&card).unwrap();
        let raw = card.join("DSC00001.DNG");
        let bytes = raw_with_embedded_jpeg(&jpeg_bytes(2400, 1600), 1);
        fs::write(&raw, &bytes).unwrap();
        let disk = directory.path().join("DSC00001.DNG");
        fs::write(&disk, &bytes).unwrap();
        assert!(matches!(
            read_import_source(&raw),
            Some(ImportSource::Read(read)) if read == bytes
        ));
        assert!(matches!(
            read_import_source(&disk),
            Some(ImportSource::Mapped(_))
        ));
        assert_eq!(
            source_large_preview_jpeg(&raw, 2560),
            source_large_preview_jpeg(&disk, 2560)
        );
        assert!(source_preview_jpeg(&raw, 320).is_some());
        assert_eq!(source_capture_info(&raw), source_capture_info(&disk));
        // Empty or gone: nothing, as with a mapped file.
        let empty = card.join("EMPTY.DNG");
        fs::write(&empty, b"").unwrap();
        assert!(read_import_source(&empty).is_none());
        assert!(read_import_source(&card.join("GONE.DNG")).is_none());
    }

    #[test]
    fn scaled_library_tiles_keep_the_camera_orientation_and_colours() {
        let directory = tempfile::tempdir().unwrap();
        let raw = directory.path().join("rotated.DNG");
        let bytes = raw_with_embedded_jpeg(&jpeg_bytes(2400, 1600), 6);
        fs::write(&raw, &bytes).unwrap();
        let settings = AppSettings {
            small_thumbnail_resolution: Some(240),
            medium_thumbnail_resolution: Some(600),
            ..Default::default()
        };
        let (tile, _) = embedded_raw_preview_and_file(&raw, &settings).unwrap();
        assert_eq!(tile.dimensions(), (1000, 1500));
        let full =
            image_loader::safe_embedded_preview_fallback(&bytes, &raw.to_string_lossy()).unwrap();
        assert_eq!(full.dimensions(), (1600, 2400));
        for size in [240, 600] {
            let pixels = |image| {
                image::load_from_memory(&encode_thumbnail(image, size).unwrap())
                    .unwrap()
                    .to_rgb8()
            };
            let (a, b) = (pixels(&tile), pixels(&full));
            assert_eq!(a.dimensions(), b.dimensions());
            let delta = a
                .iter()
                .zip(b.iter())
                .map(|(&x, &y)| u64::from(x.abs_diff(y)))
                .sum::<u64>();
            assert!(delta < 3 * a.len() as u64);
        }
        assert_eq!(fs::read(&raw).unwrap(), bytes);
    }

    #[test]
    fn library_tiles_keep_the_full_decode_when_dct_rounding_changes_the_shape() {
        let directory = tempfile::tempdir().unwrap();
        let raw = directory.path().join("odd.DNG");
        fs::write(&raw, raw_with_embedded_jpeg(&jpeg_bytes(1601, 1200), 1)).unwrap();
        let settings = AppSettings {
            small_thumbnail_resolution: Some(200),
            medium_thumbnail_resolution: Some(400),
            ..Default::default()
        };
        assert_eq!(
            embedded_raw_preview_and_file(&raw, &settings)
                .unwrap()
                .0
                .dimensions(),
            (1601, 1200)
        );
    }

    /// The import grid's tile of a RAW on a card is made from the embedded
    /// JPEG's byte ranges alone (`import_tile_image`), decoded at a DCT
    /// scale: the same photograph, turned and sized as the full read made
    /// it (`source_preview_image`), and only a few levels apart.
    #[test]
    fn a_cards_raw_tile_is_read_from_its_jpeg_alone_and_matches_the_full_read() {
        let directory = tempfile::tempdir().unwrap();
        let card = directory.path().join("DCIM/100MSDCF");
        fs::create_dir_all(&card).unwrap();
        let raw = card.join("DSC00001.DNG");
        fs::write(&raw, raw_with_embedded_jpeg(&jpeg_bytes(2400, 1600), 6)).unwrap();
        assert!(read_import_into_memory(&raw));

        let tile = import_tile_image(&raw, 320).expect("tile from the JPEG's ranges");
        // At 1/4 (600 × 400 covers a 320 × 214 tile; 1/8 would not), turned.
        assert_eq!(tile.dimensions(), (400, 600));
        let full = source_preview_image(&raw, 320).unwrap();
        let (tile, full) = (
            encode_thumbnail(&tile, 320).unwrap(),
            encode_thumbnail(&full, 320).unwrap(),
        );
        let (tile, full) = (
            image::load_from_memory(&tile).unwrap().to_rgb8(),
            image::load_from_memory(&full).unwrap().to_rgb8(),
        );
        assert_eq!(tile.dimensions(), full.dimensions());
        let difference = tile
            .as_raw()
            .iter()
            .zip(full.as_raw())
            .map(|(a, b)| f64::from(a.abs_diff(*b)))
            .sum::<f64>()
            / tile.as_raw().len() as f64;
        assert!(difference < 3.0, "mean difference {difference}");
        assert_eq!(
            source_preview_jpeg(&raw, 320)
                .map(|jpeg| image::load_from_memory(&jpeg).unwrap().dimensions()),
            Some(tile.dimensions())
        );
        // Not a RAW, or no JPEG: the full read as before.
        let photo = card.join("IMG_0001.JPG");
        fs::write(&photo, jpeg_bytes(1800, 1200)).unwrap();
        assert!(import_tile_image(&photo, 320).is_none());
        assert!(source_preview_jpeg(&photo, 320).is_some());
    }

    /// The tile decoder takes only what a camera writes and the full read's
    /// decoder would take: a progressive or oversized JPEG is left to the full
    /// read with its limits (a crafted RAW in a folder opened for import).
    #[test]
    fn the_tile_decoder_leaves_progressive_and_oversized_jpegs_to_the_full_read() {
        let baseline = jpeg_bytes(640, 480);
        let header = turbojpeg::read_header(&baseline).unwrap();
        assert!(decodes_as_tile(&header));
        assert!(decode_jpeg_covering(&baseline, 320).is_some());
        let mut huge = header;
        (huge.width, huge.height) = (20_000, 20_000);
        assert!(!decodes_as_tile(&huge));
        // One scan; a second scan before the end (components in separate
        // sequential scans) is left to the full read.
        assert!(single_scan(&baseline));
        let mut two_scans = baseline[..baseline.len() - 2].to_vec();
        two_scans.extend([0xFF, 0xDA, 0x00, 0x08, 0x01, 0x01, 0x00, 0x00, 0x3F, 0x00]);
        two_scans.extend([0x12, 0x34, 0xFF, 0xD9]);
        assert!(!single_scan(&two_scans));
        assert!(decode_jpeg_covering(&two_scans, 320).is_none());
        assert!(!single_scan(b"not a jpeg"));

        let pixels = image::RgbImage::from_pixel(640, 480, image::Rgb([40, 80, 120]));
        let mut compressor = turbojpeg::Compressor::new().unwrap();
        compressor.set_progressive(true).unwrap();
        let progressive = compressor
            .compress_to_vec(turbojpeg::Image {
                pixels: pixels.as_raw().as_slice(),
                width: 640,
                pitch: 640 * 3,
                height: 480,
                format: turbojpeg::PixelFormat::RGB,
            })
            .unwrap();
        assert!(turbojpeg::read_header(&progressive).unwrap().is_progressive);
        assert!(decode_jpeg_covering(&progressive, 320).is_none());
        // Its RAW still gets a tile, from the full read.
        let directory = tempfile::tempdir().unwrap();
        let raw = directory.path().join("DSC00002.DNG");
        fs::write(&raw, raw_with_embedded_jpeg(&progressive, 1)).unwrap();
        assert!(import_tile_image(&raw, 320).is_none());
        assert!(source_preview_jpeg(&raw, 320).is_some());
    }

    #[cfg(target_os = "linux")]
    fn thread_bytes_read() -> u64 {
        fs::read_to_string("/proc/thread-self/io")
            .unwrap()
            .lines()
            .find_map(|line| line.strip_prefix("rchar: "))
            .unwrap()
            .parse()
            .unwrap()
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn fitted_card_loupe_reads_only_the_preview_and_keeps_its_bytes() {
        let directory = tempfile::tempdir().unwrap();
        let card = directory.path().join("DCIM/100MSDCF");
        fs::create_dir_all(&card).unwrap();
        let path = card.join("DSC00001.DNG");
        let mut raw = raw_with_embedded_jpeg(&jpeg_bytes(1800, 1200), 6);
        raw.resize(20 << 20, 7);
        fs::write(&path, &raw).unwrap();
        assert!(read_import_into_memory(&path));

        let before = thread_bytes_read();
        let old = source_large_preview_jpeg(&path, 2560).unwrap();
        let whole = thread_bytes_read() - before;
        assert!(whole >= raw.len() as u64);
        let before = thread_bytes_read();
        let loupe = source_loupe_jpeg(&path, 2560).unwrap();
        let ranges = thread_bytes_read() - before;
        assert_eq!(loupe, old);
        println!("DNG card preview read {whole} → {ranges} bytes");
        assert!(ranges < 1 << 20, "loupe read {ranges} bytes");
    }

    /// The import dialog's large view: a RAW's embedded camera JPEG at its
    /// full size (bigger than the grid's preview, upright), a JPEG file's own
    /// bytes, other images scaled to the requested size; sources only read.
    #[test]
    fn large_source_preview_is_the_full_embedded_jpeg_and_leaves_sources_untouched() {
        let directory = tempfile::tempdir().unwrap();
        let raw = directory.path().join("DSC00001.DNG");
        fs::write(&raw, raw_with_embedded_jpeg(&jpeg_bytes(2400, 1600), 6)).unwrap();
        let photo = directory.path().join("IMG_0001.JPG");
        fs::write(&photo, jpeg_bytes(1800, 1200)).unwrap();
        let png = directory.path().join("scan.png");
        image::RgbImage::from_pixel(3000, 2000, image::Rgb([10, 20, 30]))
            .save(&png)
            .unwrap();
        let before: Vec<_> = [&raw, &photo, &png]
            .into_iter()
            .map(|path| {
                (
                    path.as_path(),
                    fs::read(path).unwrap(),
                    fs::metadata(path).unwrap().modified().unwrap(),
                )
            })
            .collect();

        let thumbnail = image::load_from_memory(&source_preview_jpeg(&raw, 320).unwrap()).unwrap();
        let large_jpeg = source_loupe_jpeg(&raw, 2560).expect("a large preview");
        let large = image::load_from_memory(&large_jpeg).unwrap();
        assert!(large.width().max(large.height()) > thumbnail.width().max(thumbnail.height()));
        assert_eq!((large.width(), large.height()), (2400, 1600));
        assert_eq!(
            image_loader::exif_orientation(&large_jpeg),
            Some(6),
            "the camera's orientation travels with the passed-through JPEG"
        );

        assert_eq!(
            source_loupe_jpeg(&photo, 2560).unwrap(),
            before[1].1,
            "a JPEG is shown as it is"
        );
        let scaled = image::load_from_memory(&source_loupe_jpeg(&png, 2560).unwrap()).unwrap();
        assert_eq!((scaled.width(), scaled.height()), (2560, 1707));

        // A RAW whose only embedded JPEG is a thumbnail falls back to the
        // largest preview there is rather than showing a postage stamp.
        let small = directory.path().join("small.DNG");
        fs::write(&small, raw_with_embedded_jpeg(&jpeg_bytes(400, 300), 1)).unwrap();
        let small_bytes = fs::read(&small).unwrap();
        let small_modified = fs::metadata(&small).unwrap().modified().unwrap();
        let fallback = image::load_from_memory(&source_loupe_jpeg(&small, 2560).unwrap()).unwrap();
        assert_eq!((fallback.width(), fallback.height()), (400, 300));

        assert!(source_loupe_jpeg(&directory.path().join("missing.ARW"), 2560).is_none());
        let mut all = before;
        all.push((small.as_path(), small_bytes, small_modified));
        untouched(directory.path(), &all);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn capture_info_reads_a_late_ifd_without_reading_sensor_data() {
        let directory = tempfile::tempdir().unwrap();
        let card = directory.path().join("DCIM");
        fs::create_dir(&card).unwrap();
        let path = card.join("photo.DNG");
        let late_ifd = 20u32 << 20;
        let mut tiff = b"II*\0".to_vec();
        tiff.extend(8u32.to_le_bytes());
        tiff.extend(1u16.to_le_bytes());
        tiff.extend(0x8769u16.to_le_bytes()); // ExifIFDPointer
        tiff.extend(4u16.to_le_bytes()); // LONG
        tiff.extend(1u32.to_le_bytes());
        tiff.extend(late_ifd.to_le_bytes());
        tiff.extend(0u32.to_le_bytes());
        tiff.resize(late_ifd as usize, 0);
        tiff.extend(1u16.to_le_bytes());
        tiff.extend(0x8827u16.to_le_bytes()); // PhotographicSensitivity
        tiff.extend(3u16.to_le_bytes()); // SHORT
        tiff.extend(1u32.to_le_bytes());
        tiff.extend(800u32.to_le_bytes());
        tiff.extend(0u32.to_le_bytes());
        fs::write(&path, &tiff).unwrap();
        let modified = fs::metadata(&path).unwrap().modified().unwrap();
        assert!(read_import_into_memory(&path));
        let before = thread_bytes_read();
        let old = source_capture_info_whole(&path);
        let whole = thread_bytes_read() - before;
        let before = thread_bytes_read();
        let ranged = source_capture_info(&path);
        let read = thread_bytes_read() - before;
        assert_eq!(old.iso.as_deref(), Some("ISO 800"));
        assert_eq!(ranged, old);
        assert!(whole >= tiff.len() as u64);
        assert!(read < whole / 10, "read {read} of {whole} bytes");
        untouched(&card, &[(&path, tiff, modified)]);
    }

    #[test]
    fn capture_info_reads_iso_shutter_aperture_and_focal_length() {
        use little_exif::{
            exif_tag::ExifTag, filetype::FileExtension, metadata::Metadata, rational::uR64,
        };
        let directory = tempfile::tempdir().unwrap();
        let photo = directory.path().join("IMG_0002.JPG");
        let mut jpeg = jpeg_bytes(64, 48);
        let mut metadata = Metadata::new();
        metadata.set_tag(ExifTag::ISO(vec![800]));
        metadata.set_tag(ExifTag::ExposureTime(vec![uR64 {
            nominator: 1,
            denominator: 250,
        }]));
        metadata.set_tag(ExifTag::FNumber(vec![uR64 {
            nominator: 28,
            denominator: 10,
        }]));
        metadata.set_tag(ExifTag::FocalLength(vec![uR64 {
            nominator: 35,
            denominator: 1,
        }]));
        metadata
            .write_to_vec(&mut jpeg, FileExtension::JPEG)
            .unwrap();
        fs::write(&photo, &jpeg).unwrap();
        let modified = fs::metadata(&photo).unwrap().modified().unwrap();

        let info = source_capture_info(&photo);
        assert_eq!(
            info,
            SourceCaptureInfo {
                iso: Some("ISO 800".into()),
                exposure: Some("1/250 s".into()),
                aperture: Some("f/2.8".into()),
                focal_length: Some("35 mm".into()),
            }
        );
        untouched(directory.path(), &[(&photo, jpeg, modified)]);
        assert_eq!(
            source_capture_info(&directory.path().join("missing.NEF")),
            SourceCaptureInfo::default()
        );
    }

    /// Times the import dialog's large previews on the photographs in
    /// `INGEST_PREVIEW_DIR` (use copies): `cargo test -p rawtonic-app
    /// --release --lib times_large_source_previews -- --ignored --nocapture`.
    #[test]
    #[ignore = "needs INGEST_PREVIEW_DIR"]
    fn times_large_source_previews() {
        let directory = std::env::var("INGEST_PREVIEW_DIR").expect("INGEST_PREVIEW_DIR");
        let mut times = Vec::new();
        for entry in fs::read_dir(directory).unwrap().flatten() {
            let path = entry.path();
            if !crate::formats::is_supported_image_file(&path) {
                continue;
            }
            let started = std::time::Instant::now();
            let jpeg = source_large_preview_jpeg(&path, 2560);
            let preview_ms = started.elapsed().as_secs_f64() * 1000.0;
            let started = std::time::Instant::now();
            let info = source_capture_info(&path);
            let info_ms = started.elapsed().as_secs_f64() * 1000.0;
            let size = jpeg
                .as_deref()
                .and_then(|j| {
                    image::ImageReader::new(Cursor::new(j))
                        .with_guessed_format()
                        .ok()
                })
                .and_then(|r| r.into_dimensions().ok());
            println!(
                "{:>8.1} ms preview {:?} {} KB, {:>6.1} ms info {:?} {}",
                preview_ms,
                size,
                jpeg.as_ref().map_or(0, |j| j.len() / 1024),
                info_ms,
                info,
                path.display()
            );
            times.push(preview_ms);
        }
        times.sort_by(f64::total_cmp);
        if !times.is_empty() {
            println!(
                "{} files, median {:.1} ms, max {:.1} ms",
                times.len(),
                times[times.len() / 2],
                times[times.len() - 1]
            );
        }
    }

    /// Times the import dialog's previews on the photographs in
    /// `INGEST_PREVIEW_DIR` (use copies): `cargo test -p rawtonic-app
    /// --release --lib times_source_previews -- --ignored --nocapture`.
    #[test]
    #[ignore = "needs INGEST_PREVIEW_DIR"]
    fn times_source_previews() {
        let directory = std::env::var("INGEST_PREVIEW_DIR").expect("INGEST_PREVIEW_DIR");
        let mut times = Vec::new();
        for entry in fs::read_dir(directory).unwrap().flatten() {
            let path = entry.path();
            if !crate::formats::is_supported_image_file(&path) {
                continue;
            }
            let started = std::time::Instant::now();
            let jpeg = source_preview_jpeg(&path, 320);
            let ms = started.elapsed().as_secs_f64() * 1000.0;
            let size = jpeg
                .as_deref()
                .and_then(|j| image::load_from_memory(j).ok())
                .map(|i| (i.width(), i.height()));
            println!("{:>8.1} ms {:?} {}", ms, size, path.display());
            times.push(ms);
        }
        times.sort_by(f64::total_cmp);
        if !times.is_empty() {
            println!(
                "{} files, median {:.1} ms, max {:.1} ms",
                times.len(),
                times[times.len() / 2],
                times[times.len() - 1]
            );
        }
    }

    /// Each photograph's import tile in `INGEST_PREVIEW_DIR` made from its
    /// JPEG's ranges (`import_tile_image`) beside the one the full read makes
    /// (`source_preview_image`): sizes and mean difference per channel
    /// value, or "full read" where the ranges give none. With
    /// `INGEST_PREVIEW_OUT` (a folder it creates; refused if it exists) both
    /// are written there to look at.
    /// `cargo test -p rawtonic-app --lib compares_import_tiles -- --ignored
    /// --nocapture`.
    #[test]
    #[ignore = "needs INGEST_PREVIEW_DIR"]
    fn compares_import_tiles() {
        let directory = std::env::var("INGEST_PREVIEW_DIR").expect("INGEST_PREVIEW_DIR");
        // A new folder: nothing in it to overwrite.
        let out = std::env::var("INGEST_PREVIEW_OUT").ok().map(|out| {
            let out = PathBuf::from(out);
            fs::create_dir(&out).expect("INGEST_PREVIEW_OUT must not exist yet");
            out
        });
        let mut files: Vec<_> = fs::read_dir(directory)
            .unwrap()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| crate::formats::is_supported_image_file(path))
            .collect();
        files.sort();
        let tile = |image: &DynamicImage| {
            image::load_from_memory(&encode_thumbnail(image, 320).unwrap())
                .unwrap()
                .to_rgb8()
        };
        for path in files {
            let name = path.file_name().unwrap().to_string_lossy().to_string();
            let Some(new) = import_tile_image(&path, 320) else {
                println!("{name}: full read");
                continue;
            };
            let Some(old) = source_preview_image(&path, 320) else {
                println!("{name}: ranges only, the full read gives none");
                continue;
            };
            let (new, old) = (tile(&new), tile(&old));
            let difference = (new.dimensions() == old.dimensions()).then(|| {
                new.as_raw()
                    .iter()
                    .zip(old.as_raw())
                    .map(|(a, b)| f64::from(a.abs_diff(*b)))
                    .sum::<f64>()
                    / new.as_raw().len() as f64
            });
            println!(
                "{name}: ranges {:?}, full read {:?}, mean difference {difference:?}",
                new.dimensions(),
                old.dimensions()
            );
            if let Some(out) = &out {
                // Published without replacing anything (two names that
                // differ in case only on a case-insensitive volume fail).
                for (image, kind) in [(&new, "ranges"), (&old, "full")] {
                    let mut png = Cursor::new(Vec::new());
                    image.write_to(&mut png, image::ImageFormat::Png).unwrap();
                    let mut temp = tempfile::NamedTempFile::new_in(out).unwrap();
                    std::io::Write::write_all(&mut temp, png.get_ref()).unwrap();
                    rawtonic_fs::no_clobber::persist(temp, &out.join(format!("{name}.{kind}.png")))
                        .expect("comparison file not written over another");
                }
            }
        }
    }

    /// The import grid's previews of the photographs in `INGEST_PREVIEW_DIR`
    /// (use copies; a `DCIM` folder counts as a card) made 4 (`INGEST_PREVIEW_WORKERS`) at a time in
    /// name order, as the dialog's queue asks for them
    /// (`createThumbnailQueue`): time to the first and to the last preview
    /// and the bytes this process read from the disk (`/proc/self/io`,
    /// Linux; drop the files' cache first for a cold read). Not the IPC or
    /// the webview's decode. `cargo test -p rawtonic-app --release --lib
    /// times_import_grid -- --ignored --nocapture`.
    #[test]
    #[ignore = "needs INGEST_PREVIEW_DIR"]
    fn times_import_grid() {
        let directory = std::env::var("INGEST_PREVIEW_DIR").expect("INGEST_PREVIEW_DIR");
        let mut files: Vec<_> = fs::read_dir(directory)
            .unwrap()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| crate::formats::is_supported_image_file(path))
            .collect();
        files.sort();
        let read_bytes = || {
            fs::read_to_string("/proc/self/io")
                .ok()
                .and_then(|io| {
                    io.lines()
                        .find_map(|line| line.strip_prefix("read_bytes: "))
                        .and_then(|value| value.trim().parse::<u64>().ok())
                })
                .unwrap_or(0)
        };
        // As many at a time as the dialog's queue (`INGEST_PREVIEW_WORKERS`).
        let workers = std::env::var("INGEST_PREVIEW_WORKERS")
            .ok()
            .and_then(|n| n.parse().ok())
            .unwrap_or(4);
        let before = read_bytes();
        let next = std::sync::atomic::AtomicUsize::new(0);
        let done = std::sync::Mutex::new(Vec::new());
        let started = std::time::Instant::now();
        std::thread::scope(|scope| {
            for _ in 0..workers {
                scope.spawn(|| {
                    loop {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        let Some(path) = files.get(index) else { break };
                        let own = std::time::Instant::now();
                        let jpeg = source_preview_jpeg(path, 320);
                        done.lock().unwrap().push((
                            started.elapsed().as_secs_f64() * 1000.0,
                            own.elapsed().as_secs_f64() * 1000.0,
                            jpeg.map_or(0, |jpeg| jpeg.len()),
                        ));
                    }
                });
            }
        });
        let read = read_bytes() - before;
        let mut done = done.into_inner().unwrap();
        done.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut own: Vec<f64> = done.iter().map(|d| d.1).collect();
        own.sort_by(f64::total_cmp);
        println!(
            "{} files, {workers} at a time: first {:.0} ms, all {:.0} ms, per file median {:.1} ms max {:.1} ms, \
             {} empty, read {:.1} MB from disk ({:.2} MB per file)",
            done.len(),
            done.first().map_or(0.0, |d| d.0),
            done.last().map_or(0.0, |d| d.0),
            own.get(own.len() / 2).copied().unwrap_or(0.0),
            own.last().copied().unwrap_or(0.0),
            done.iter().filter(|d| d.2 == 0).count(),
            read as f64 / 1e6,
            read as f64 / 1e6 / done.len().max(1) as f64
        );
    }

    #[cfg(target_os = "linux")]
    fn compare_fitted_import_reads(path: &Path) {
        assert!(read_import_into_memory(path), "use copies in a DCIM folder");
        let before = thread_bytes_read();
        let old = source_large_preview_jpeg(path, 2560);
        let whole = thread_bytes_read() - before;
        let before = thread_bytes_read();
        let fitted = source_loupe_jpeg(path, 2560);
        let ranged = thread_bytes_read() - before;
        let dimensions = |jpeg: &Option<Vec<u8>>| {
            jpeg.as_ref().and_then(|jpeg| {
                image::ImageReader::with_format(Cursor::new(jpeg), image::ImageFormat::Jpeg)
                    .into_dimensions()
                    .ok()
            })
        };
        println!(
            "{}: {whole} → {ranged} bytes, {:?} → {:?}, identical: {}",
            path.extension().unwrap_or_default().to_string_lossy(),
            dimensions(&old),
            dimensions(&fitted),
            old == fitted
        );
    }

    #[cfg(target_os = "linux")]
    fn compare_capture_and_full_reads(path: &Path) {
        assert!(read_import_into_memory(path), "use copies in a DCIM folder");
        let before = thread_bytes_read();
        let stamp = rawtonic_ingest::capture::capture_stamp(path);
        let sort_bytes = thread_bytes_read() - before;
        let before = thread_bytes_read();
        let old_info = source_capture_info_whole(path);
        let old_info_bytes = thread_bytes_read() - before;
        let before = thread_bytes_read();
        let info = source_capture_info(path);
        let info_bytes = thread_bytes_read() - before;
        assert_eq!(old_info, info);
        // A sentinel proves whether the request reaches the sensor renderer.
        // It does not measure decode or compare the real rendered JPEG.
        let render = |bytes: &[u8]| {
            assert_eq!(bytes.len() as u64, fs::metadata(path).unwrap().len());
            Some(DynamicImage::new_rgb8(16, 16))
        };
        let before = thread_bytes_read();
        let old_full = source_full_size_jpeg_whole(path, &render).expect("full-read 100% image");
        let old_full_bytes = thread_bytes_read() - before;
        let before = thread_bytes_read();
        let full = source_full_size_jpeg(path, &render).expect("new 100% image");
        let full_bytes = thread_bytes_read() - before;
        assert_eq!(old_full, full);
        println!(
            "{}: date {sort_bytes}, present {}, info {old_info_bytes} → {info_bytes}, full {old_full_bytes} → {full_bytes} {:?}",
            path.extension().unwrap_or_default().to_string_lossy(),
            stamp.is_some(),
            full.1,
        );
    }

    /// Each photograph in `INGEST_PREVIEW_DIR` (use copies; a `DCIM`
    /// folder counts as a card) read one after another as the import dialog
    /// reads it: `INGEST_MEASURE=tile` its grid tile (`source_preview_jpeg`
    /// at 320), `loupe` a step of the large view (`source_loupe_jpeg`
    /// and `source_capture_info` at the same time, as `loadIngestPreview`
    /// asks for both). On Linux, `fit` compares the fitted image alone with
    /// the original full read and counts bytes returned to the test thread.
    /// `capture-full` counts the date, the loupe metadata and the request
    /// for 100% pixels, comparing the two changed paths with the full read.
    /// The other modes print time per file; the bytes read from the
    /// disk are counted outside (page-cache residency after dropping the
    /// files' cache, notes: benchmark-results/impv2-2026-12-06).
    /// `cargo test -p rawtonic-app --lib measures_import_reads -- --ignored
    /// --nocapture`.
    #[test]
    #[ignore = "needs INGEST_PREVIEW_DIR"]
    fn measures_import_reads() {
        let directory = std::env::var("INGEST_PREVIEW_DIR").expect("INGEST_PREVIEW_DIR");
        let mode = std::env::var("INGEST_MEASURE").unwrap_or_default();
        let mut files: Vec<_> = fs::read_dir(directory)
            .unwrap()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| crate::formats::is_supported_image_file(path))
            .collect();
        files.sort();
        for path in files {
            #[cfg(target_os = "linux")]
            if mode == "fit" {
                compare_fitted_import_reads(&path);
                continue;
            }
            #[cfg(target_os = "linux")]
            if mode == "capture-full" {
                compare_capture_and_full_reads(&path);
                continue;
            }
            let started = std::time::Instant::now();
            let (size, info) = if mode == "loupe" {
                std::thread::scope(|scope| {
                    let info = scope.spawn(|| source_capture_info(&path));
                    let jpeg = source_loupe_jpeg(&path, 2560);
                    (
                        jpeg.map_or(0, |jpeg| jpeg.len()),
                        format!("{:?}", info.join().unwrap()),
                    )
                })
            } else {
                (
                    source_preview_jpeg(&path, 320).map_or(0, |jpeg| jpeg.len()),
                    String::new(),
                )
            };
            println!(
                "{:>8.1} ms {:>9} B {} {info}",
                started.elapsed().as_secs_f64() * 1000.0,
                size,
                path.file_name().unwrap().to_string_lossy()
            );
        }
    }

    /// Compare the final tile bytes of two release test binaries on the same
    /// fixture copies, including tiles produced by the full-read fallback.
    #[test]
    #[ignore = "needs INGEST_PREVIEW_DIR"]
    fn hashes_import_tiles() {
        use sha2::{Digest, Sha256};

        let directory = std::env::var("INGEST_PREVIEW_DIR").expect("INGEST_PREVIEW_DIR");
        let mut paths: Vec<_> = fs::read_dir(directory)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| crate::formats::is_supported_image_file(path))
            .collect();
        paths.sort();
        for path in paths {
            let name = path.file_name().unwrap().to_string_lossy();
            let hash = source_preview_jpeg(&path, 320)
                .map(|jpeg| format!("{:02x?}", &Sha256::digest(jpeg)[..]))
                .unwrap_or_else(|| "missing".into());
            println!("tile {name} {hash}");
        }
    }
}

#[cfg(test)]
mod thumbnail_queue_tests {
    use super::*;

    /// Without a GPU a new recipe's thumbnail is cut by the same rule as the
    /// GPU render's initial crop: never edited and after a Library Reset
    /// alike, at the frame the recipe asks for; an edit keeps its frame.
    /// COPYTILE1: a worker that waits for the parallel steps of one tile takes
    /// up another of its pool, which may need the turn the first one holds.
    /// Encoded while it was held, the worker waited for itself for good, and
    /// the grid kept the tiles of the paste before.
    #[test]
    fn tiles_published_from_one_pool_all_end() {
        use crate::file_management::tile_tickets;
        const TILES: usize = 64;
        let (done, ended) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(4)
                .build()
                .unwrap();
            let settings = AppSettings::default();
            let photos = ["/tiles/one-pool-a.nef", "/tiles/one-pool-b.nef"]
                .map(|path| (path, tile_tickets::take(path)));
            let stored = std::sync::atomic::AtomicUsize::new(0);
            pool.in_place_scope(|scope| {
                for i in 0..TILES {
                    let (path, ticket) = photos[i % photos.len()];
                    let (settings, stored) = (&settings, &stored);
                    scope.spawn(move |_| {
                        publish_tiles(
                            Ok(DynamicImage::new_rgb8(1500, 1000)),
                            settings,
                            |save| tile_tickets::publish(path, ticket, save),
                            |tiles| {
                                let (small, medium) = tiles.unwrap();
                                assert!(small.len() < medium.len());
                                stored.fetch_add(1, Ordering::SeqCst);
                                None
                            },
                        );
                    });
                }
            });
            let _ = done.send(stored.into_inner());
        });
        assert_eq!(
            ended.recv_timeout(std::time::Duration::from_secs(60)),
            Ok(TILES)
        );
    }

    #[test]
    fn the_cpu_thumbnail_of_a_new_recipe_is_cut_to_the_camera_crop() {
        use rawtonic_engine::source_facts::{SourceFacts, VERSION, register};
        let path = "/offline/cpu-thumbnail-crop.CR3";
        register(
            path,
            SourceFacts {
                version: VERSION,
                frames: Some(vec![0, 1]),
                camera_crop: Some(vec![0, 250, 4000, 2250]),
                ..Default::default()
            },
        );
        let sensor = || DynamicImage::new_rgb8(400, 300);
        let size = |recipe: serde_json::Value| {
            let cut = cut_to_camera_crop(sensor(), &recipe, path);
            (cut.width(), cut.height())
        };
        // 2250 of 2750 rows kept (the crop centred, its share of the height).
        assert_eq!(size(serde_json::Value::Null), (400, 245));
        assert_eq!(size(serde_json::json!({})), (400, 245));
        // A Reset keeps the frame it states: frame 1 is cut, frame 0 (whose
        // crop the facts do not know) and an edit are not.
        assert_eq!(
            size(serde_json::json!({"sourceFrameVersion": 1})),
            (400, 245)
        );
        assert_eq!(
            size(serde_json::json!({"sourceFrameVersion": 0})),
            (400, 300)
        );
        assert_eq!(size(serde_json::json!({"exposure": 1.0})), (400, 300));
    }

    /// A never-edited RAW's camera JPEG is cut to the camera's crop only
    /// where it shows the whole frame (a Fujifilm RAF's 3:2 JPEG of a 16:9
    /// photo), not where it is the crop already (Canon, EX2F).
    #[test]
    fn the_camera_jpeg_thumbnail_is_cut_to_the_crop_where_it_shows_the_whole_frame() {
        use rawtonic_engine::source_facts::{SourceFacts, VERSION, register};
        let path = "/offline/embedded-thumbnail-crop.RAF";
        register(
            path,
            SourceFacts {
                version: VERSION,
                frames: Some(vec![0; rawtonic_engine::source_frame::VERSION as usize + 1]),
                camera_crop: Some(vec![0, 312, 6000, 3375]),
                ..Default::default()
            },
        );
        let size = |width, height| {
            let cut = embedded_in_camera_crop(DynamicImage::new_rgb8(width, height), path, None);
            (cut.width(), cut.height())
        };
        assert_eq!(size(1920, 1280), (1920, 1080));
        assert_eq!(size(1920, 1080), (1920, 1080));
        // The crop turned upright: its shape either way up.
        assert_eq!(size(1080, 1920), (1080, 1920));
    }

    /// A never-edited RAW's camera JPEG keeps the camera's crop when the
    /// mapping it came from has no known file time (`MappedRaw::stamp`
    /// None): the crops are read from that mapping, only not cached.
    #[test]
    #[ignore = "requires RAWTONIC_RAW_FIXTURES pointing to a local sample directory"]
    fn an_unstamped_mapping_keeps_the_camera_crop_of_the_thumbnail() {
        let dir = std::env::var("RAWTONIC_RAW_FIXTURES").expect("local fixture directory");
        let mut cut = 0;
        for path in fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|entry| entry.path())
        {
            let name = path.to_string_lossy().into_owned();
            if !is_raw_file(&name) {
                continue;
            }
            let Some((preview, stamped)) =
                embedded_raw_preview_and_file(&path, &AppSettings::default())
            else {
                continue;
            };
            let unstamped = MappedRaw {
                file: stamped.file.clone(),
                stamp: None,
            };
            let size = |image: DynamicImage| (image.width(), image.height());
            let without = size(embedded_in_camera_crop(
                preview.clone(),
                &name,
                Some(&unstamped),
            ));
            let with = size(embedded_in_camera_crop(
                preview.clone(),
                &name,
                Some(&stamped),
            ));
            assert_eq!(without, with, "{name}");
            cut += usize::from(with != size(preview));
        }
        assert!(cut > 0, "no fixture whose camera JPEG is cut to its crop");
    }

    #[test]
    fn a_recipe_uses_the_preview_proxy_only_when_made_for_its_decode_variant() {
        let directory = tempfile::tempdir().unwrap();
        let photo = directory.path().join("A.RAF");
        fs::write(&photo, b"proxy fixture").unwrap();
        // The photograph (master) on the cross-bilateral filter, its
        // virtual copy on the multi-scale one.
        fs::write(
            directory.path().join("A.RAF.rrdata"),
            br#"{"version":1,"rating":0,"adjustments":{"colorNoiseVersion":1}}"#,
        )
        .unwrap();
        fs::write(
            directory.path().join("A.RAF.c0ffee.rrdata"),
            br#"{"version":1,"rating":0,"adjustments":{"colorNoiseVersion":9}}"#,
        )
        .unwrap();
        let copy = format!("{}?vc=c0ffee", photo.to_string_lossy());
        let (source, _) = parse_virtual_path(&copy);
        // The proxy (the master's) fits a snapshot of the master's filter,
        // never one of the copy's.
        let stands_for = |source: &Path, recipe: &serde_json::Value| {
            let wanted = crate::image_loader::decode_variant(recipe, &source.to_string_lossy());
            crate::preview_proxy::may_stand_for_variant(source, wanted)
        };
        assert!(stands_for(
            &source,
            &serde_json::json!({"colorNoiseVersion": 1})
        ));
        assert!(!stands_for(
            &source,
            &serde_json::json!({"colorNoiseVersion": 9})
        ));
        // Nor one of another dead-photosite test: a render version 2 copy
        // of a version 3 master and the other way round.
        assert!(!stands_for(
            &source,
            &serde_json::json!({"colorNoiseVersion": 1, "renderVersion": 3})
        ));
        fs::write(
            directory.path().join("A.RAF.rrdata"),
            br#"{"version":1,"rating":0,"adjustments":{"colorNoiseVersion":9,"renderVersion":3}}"#,
        )
        .unwrap();
        assert!(stands_for(
            &source,
            &serde_json::json!({"colorNoiseVersion": 9, "renderVersion": 3})
        ));
        assert!(!stands_for(
            &source,
            &serde_json::json!({"colorNoiseVersion": 9, "renderVersion": 2})
        ));
        // A never-edited photograph's proxies stand for itself.
        fs::remove_file(directory.path().join("A.RAF.rrdata")).unwrap();
        assert!(stands_for(&source, &serde_json::Value::Null));
    }

    /// Thumbnails never develop an edit (ADR 0020) on offline previews of
    /// another frame of the RAW.
    #[test]
    fn offline_thumbnails_use_previews_of_their_own_frame_only() {
        use crate::preview_proxy::frame_fixture::{frame_one_edit, offline_cr3};
        let settings = crate::app_settings::AppSettings::default();
        for (frame, shown) in [(0, false), (1, true)] {
            let directory = tempfile::tempdir().unwrap();
            let photo = offline_cr3(directory.path(), frame_one_edit(), frame);
            assert_eq!(
                stored_proxy(&photo, &frame_one_edit(), &settings).is_some(),
                shown
            );
        }
    }

    #[test]
    fn frame_copy_does_not_keep_the_masters_stale_proxy_key() {
        use crate::preview_proxy::frame_fixture::{frame_one_edit, offline_cr3};
        let directory = tempfile::tempdir().unwrap();
        let master = frame_one_edit();
        let photo = offline_cr3(directory.path(), master.clone(), 1);
        let mut copy = master.clone();
        copy["sourceFrameVersion"] = 0.into();
        fs::rename(directory.path().join("elsewhere.CR3"), &photo).unwrap();
        crate::preview_proxy::clear_display_copy_marker_for_test(&photo);
        assert!(display_copy_clamps(&photo, &master));
        assert!(!display_copy_clamps(&photo, &copy));
        let settings = AppSettings::default();
        assert!(stored_proxy(&photo, &master, &settings).is_some());
        assert!(stored_proxy(&photo, &copy, &settings).is_none());

        fs::rename(&photo, directory.path().join("elsewhere.CR3")).unwrap();
        for size in ["small", "medium"] {
            fs::write(directory.path().join(format!("old_{size}.jpg")), b"tile").unwrap();
        }
        assert_eq!(
            keep_tile_of_unavailable_original(
                directory.path(),
                &photo,
                &copy,
                "new".into(),
                || { vec!["old".into()] }
            ),
            "old"
        );
    }

    #[test]
    fn frame_copy_uses_its_own_preview_when_the_master_changed_frames_offline() {
        use crate::preview_proxy::frame_fixture::{frame_one_edit, offline_cr3};
        let directory = tempfile::tempdir().unwrap();
        let master = frame_one_edit();
        let photo = offline_cr3(directory.path(), master.clone(), 0);
        let mut copy = master.clone();
        copy["sourceFrameVersion"] = 0.into();
        let settings = AppSettings::default();
        assert!(stored_proxy(&photo, &master, &settings).is_none());
        assert!(stored_proxy(&photo, &copy, &settings).is_some());
    }

    #[test]
    fn raw_thumbnail_cache_invalidates_pre_orientation_pixels_for_originals_and_virtual_copies() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("source.RAF");
        fs::write(&path, b"thumbnail-cache-fixture").unwrap();
        let modified = fs::metadata(&path)
            .unwrap()
            .modified()
            .unwrap()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        for path_str in [
            path.to_string_lossy().to_string(),
            format!("{}?vc=1", path.display()),
        ] {
            for adjustments in [b"null".as_slice(), br#"{"orientationSteps":1}"#] {
                let mut previous = blake3::Hasher::new();
                previous.update(path_str.as_bytes());
                previous.update(&modified.to_le_bytes());
                previous.update(adjustments);
                assert_ne!(
                    compute_thumbnail_cache_hash(&path_str, adjustments).unwrap(),
                    previous.finalize().to_hex().to_string(),
                    "old orientation must not survive the on-disk cache"
                );
            }
        }
    }

    #[test]
    fn a_moved_session_keeps_its_thumbnails_and_another_session_does_not_share_them() {
        let directory = tempfile::tempdir().unwrap();
        let session = directory.path().join("Job");
        fs::create_dir_all(session.join("Capture")).unwrap();
        fs::write(session.join("session.json"), br#"{"id":"one"}"#).unwrap();
        fs::write(session.join("Capture/A.RAF"), b"thumbnail-cache-fixture").unwrap();
        let key = |session: &Path, suffix: &str| {
            let photo = format!("{}{suffix}", session.join("Capture/A.RAF").display());
            compute_thumbnail_cache_hash(&photo, b"null").unwrap()
        };
        let before = [key(&session, ""), key(&session, "?vc=1")];
        assert_ne!(
            before[0], before[1],
            "a virtual copy has thumbnails of its own"
        );

        // The whole session moved (a rename keeps the file's time stamp).
        let moved = directory.path().join("Archive/Job");
        fs::create_dir_all(moved.parent().unwrap()).unwrap();
        fs::rename(&session, &moved).unwrap();
        assert_eq!([key(&moved, ""), key(&moved, "?vc=1")], before);

        // Another session (another id) at the same place does not take them.
        fs::write(moved.join("session.json"), br#"{"id":"two"}"#).unwrap();
        assert_ne!(key(&moved, ""), before[0]);

        // Windows spells the path in the library with its own separator:
        // the key is the same, and that of an earlier version stays known.
        let name = |path: &str| {
            let library = LibraryLayout::at(&moved);
            label_in(library.as_ref(), &format!("{}/{path}", moved.display()))
        };
        SEPARATOR.set('\\');
        let windows = name("Capture\\A.RAF?vc=1");
        let old = with_old_spelling(|| name("Capture\\A.RAF?vc=1"));
        SEPARATOR.set('/');
        assert_eq!(windows, name("Capture/A.RAF?vc=1"));
        assert_eq!(old, name("Capture\\A.RAF?vc=1"));

        // Outside a library a photograph is still named by its path.
        let loose = directory.path().join("A.RAF");
        assert_eq!(
            cache_label(&loose.to_string_lossy(), &loose),
            loose.to_string_lossy()
        );
    }

    /// THUMB1: tiles are kept in the session, those an earlier version kept
    /// in the app's folder are taken over once, and a session moved to a
    /// computer with an empty cache still has them; nothing is made again.
    #[test]
    fn a_session_keeps_its_own_tiles_and_takes_them_to_another_computer() {
        let directory = tempfile::tempdir().unwrap();
        let session = directory.path().join("Job");
        fs::create_dir_all(session.join("Capture")).unwrap();
        fs::write(session.join("session.json"), br#"{"id":"one"}"#).unwrap();
        let photo = session.join("Capture/A.RAF");
        fs::write(&photo, b"thumbnail-cache-fixture").unwrap();
        fs::write(
            session.join("Capture/A.RAF.rrdata"),
            br#"{"version":1,"rating":0,"adjustments":{"exposure":1.0}}"#,
        )
        .unwrap();
        let settings = AppSettings::default();
        let app = directory.path().join("cache/thumbnails");
        fs::create_dir_all(&app).unwrap();
        let folders = |session: &Path, app: &Path| TileFolders::new(Some(session), app);
        let find = |session: &Path, app: &Path| {
            let photo = session.join("Capture/A.RAF").to_string_lossy().into_owned();
            in_either_folder(&photo, &folders(session, app), |directory| {
                ThumbnailInputs::read(&photo, &settings, |_, _| panic!())
                    .cached(&photo, directory, &settings)
            })
        };
        let entry = |session: &Path, app: &Path| {
            let photo = session.join("Capture/A.RAF").to_string_lossy().into_owned();
            ThumbnailCacheEntry::lookup(
                &photo,
                &folders(session, app).own,
                &settings,
                |_, _| panic!(),
            )
            .unwrap()
        };
        assert!(find(&session, &app).is_none());

        // As an earlier version left it: the tile in the app's folder.
        let image = DynamicImage::new_rgb8(8, 8);
        let path = photo.to_string_lossy().into_owned();
        entry(&session, &app)
            .save(
                &path,
                &image,
                TileShows::Developed,
                &settings,
                &TileFolders::new(None, &app),
            )
            .unwrap();
        let (small, ..) = find(&session, &app).expect("the app's tile is taken over");
        let own = session.join(".cache/thumbnails");
        assert_eq!(Path::new(&small).parent(), Some(own.as_path()));
        let tiles = |folder: &Path| {
            fs::read_dir(folder)
                .unwrap()
                .filter(|e| {
                    e.as_ref()
                        .unwrap()
                        .path()
                        .extension()
                        .is_some_and(|e| e == "jpg")
                })
                .count()
        };
        assert_eq!((tiles(&own), tiles(&app)), (2, 0));

        // Another computer: another place and an empty app cache.
        let moved = directory.path().join("Elsewhere/Job");
        fs::create_dir_all(moved.parent().unwrap()).unwrap();
        fs::rename(&session, &moved).unwrap();
        let empty = directory.path().join("other-cache/thumbnails");
        fs::create_dir_all(&empty).unwrap();
        let (small, ..) = find(&moved, &empty).expect("the tile came with the session");
        assert!(Path::new(&small).starts_with(moved.join(".cache/thumbnails")));

        // An edit makes a new tile, which replaces the one taken over.
        fs::write(
            moved.join("Capture/A.RAF.rrdata"),
            br#"{"version":1,"rating":0,"adjustments":{"exposure":2.0}}"#,
        )
        .unwrap();
        assert!(find(&moved, &empty).is_none());
        let path = moved.join("Capture/A.RAF").to_string_lossy().into_owned();
        entry(&moved, &empty)
            .save(
                &path,
                &image,
                TileShows::Developed,
                &settings,
                &folders(&moved, &empty),
            )
            .unwrap();
        assert!(find(&moved, &empty).is_some());
        assert_eq!(tiles(&moved.join(".cache/thumbnails")), 2);
        assert_eq!(tiles(&empty), 0);
    }

    /// THUMB1 review r2: a Windows tile cached before keys had `/` is found
    /// (also for an original in the cloud) and moves to the session.
    #[test]
    fn a_tile_with_the_old_windows_spelling_is_still_found() {
        let directory = tempfile::tempdir().unwrap();
        let session = directory.path().join("Job");
        fs::create_dir_all(session.join("Capture")).unwrap();
        fs::write(session.join("session.json"), br#"{"id":"one"}"#).unwrap();
        let photo = session.join("Capture/A.RAF");
        fs::write(&photo, b"thumbnail-cache-fixture").unwrap();
        let photo = photo.to_string_lossy().into_owned();
        let settings = AppSettings::default();
        let app = directory.path().join("cache/thumbnails");
        fs::create_dir_all(&app).unwrap();
        let folders = TileFolders::new(Some(&session), &app);
        let find = || {
            with_lookup_facts(|| {
                in_either_folder(&photo, &folders, |directory| {
                    ThumbnailInputs::read(&photo, &settings, |_, _| panic!())
                        .cached(&photo, directory, &settings)
                })
            })
        };
        SEPARATOR.set('\\');
        with_old_spelling(|| {
            ThumbnailCacheEntry::lookup(&photo, &app, &settings, |_, _| panic!())
                .unwrap()
                .save(
                    &photo,
                    &DynamicImage::new_rgb8(8, 8),
                    TileShows::Developed,
                    &settings,
                    &TileFolders::new(None, &app),
                )
                .unwrap();
        });
        let first = find();
        let second = find();
        SEPARATOR.set('/');
        let (small, ..) = first.expect("the old tile is found in the app's folder");
        assert!(Path::new(&small).starts_with(session.join(".cache/thumbnails")));
        assert_eq!(second.expect("and then in the session").0, small);
        assert!(find().is_none(), "other systems never had that spelling");
    }

    /// Library tiles of edited RAWs follow the new rendering of very bright
    /// coloured light; the old tile stays while the original is away. Other
    /// files and a RAW that shows the camera's preview keep their keys.
    #[test]
    fn edited_raw_tiles_are_made_again_for_bright_coloured_light() {
        let temp = tempfile::tempdir().unwrap();
        let edits: [&[u8]; 3] = [
            b"{}",
            br#"{"lensCorrectionMode":"manual","toneVersion":30,"saturation":40}"#,
            br#"{"lensCorrectionMode":"manual","toneVersion":29,"exposure":1}"#,
        ];
        for (name, recipes, refresh) in [
            ("edited.ARW", &edits[..], true),
            ("edited.jpg", &edits[..], false),
            ("untouched.ARW", &[b"null".as_slice()][..], false),
        ] {
            let source = temp.path().join(name);
            rawtonic_fs::atomic_write(&source, b"tile key fixture").unwrap();
            let path = source.to_str().unwrap();
            for recipe in recipes {
                let before = thumbnail_hash_before_bright_colour(path, recipe).unwrap();
                let now = compute_thumbnail_cache_hash(path, recipe).unwrap();
                let recipe_text = String::from_utf8_lossy(recipe);
                assert_eq!(now != before, refresh, "{name} {recipe_text}");
                if refresh {
                    assert_eq!(
                        older_tile_keys(path, recipe).first(),
                        Some(&before),
                        "{name} {recipe_text}: offline the last tile comes first"
                    );
                }
            }
        }
    }

    /// A RAF in a session with its preview proxy: path and edit.
    fn raw_with_a_proxy(temp: &Path) -> (String, &'static [u8]) {
        std::fs::write(temp.join("session.json"), br#"{"id":"proxy-keys"}"#).unwrap();
        let source = temp.join("Capture/photo.RAF");
        std::fs::create_dir_all(source.parent().unwrap()).unwrap();
        std::fs::write(&source, b"tile key fixture").unwrap();
        let image = DynamicImage::ImageRgb32F(image::Rgb32FImage::from_pixel(
            80,
            60,
            image::Rgb([0.2, 0.3, 0.4]),
        ));
        crate::preview_proxy::write_for_test(&source, &image, 40);
        (
            source.to_str().unwrap().to_string(),
            br#"{"toneVersion":30,"lensCorrectionMode":"manual"}"#,
        )
    }

    /// Offline, a tile made since bright coloured light kept its colour comes
    /// before the clamped ones, also one made while its proxy still clamped.
    #[test]
    fn a_display_copy_tile_of_today_comes_before_the_clamped_ones() {
        let temp = tempfile::tempdir().unwrap();
        let (path, recipe) = raw_with_a_proxy(temp.path());
        let held = thumbnail_hash_for_display_copy(&path, recipe, true).unwrap();
        assert_ne!(
            Some(&held),
            compute_thumbnail_cache_hash(&path, recipe).as_ref()
        );
        let clamped = thumbnail_hash_before_bright_colour(&path, recipe).unwrap();
        let keys = older_tile_keys(&path, recipe);
        let at = |key: &String| keys.iter().position(|other| other == key);
        assert!(at(&held).unwrap() < at(&clamped).unwrap());
    }

    #[test]
    fn a_never_edited_raw_is_developed_with_a_preview_proxy() {
        let temp = tempfile::tempdir().unwrap();
        let (path, _) = raw_with_a_proxy(temp.path());
        assert!(develops_raw_tile(&path, b"null"));
        let plain = temp.path().join("Capture/no-proxy.RAF");
        std::fs::write(&plain, b"tile key fixture").unwrap();
        assert!(!develops_raw_tile(plain.to_str().unwrap(), b"null"));
    }

    #[test]
    fn a_never_edited_raw_is_developed_with_develop_defaults() {
        // The defaults are process-wide: run in a child process of its own.
        const CHILD: &str = "RAWTONIC_TILE_DEFAULTS_TEST_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let test = concat!(
                "file_management::thumbnails::thumbnail_queue_tests::",
                "a_never_edited_raw_is_developed_with_develop_defaults"
            );
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", test])
                .env(CHILD, "1")
                .output()
                .unwrap();
            let report = String::from_utf8_lossy(&output.stdout);
            assert!(output.status.success(), "{report}");
            assert!(report.contains("1 passed"), "{report}");
            return;
        }
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("photo.ARW");
        std::fs::write(&path, b"tile key fixture").unwrap();
        let path = path.to_str().unwrap();
        assert!(!develops_raw_tile(path, b"null"));
        rawtonic_engine::develop_defaults::set_current(
            serde_json::from_value(serde_json::json!({
                "global": {"settings": {"exposure": 0.5}}
            }))
            .unwrap(),
        );
        assert!(develops_raw_tile(path, b"null"));
        assert_ne!(
            compute_thumbnail_cache_hash(path, b"null"),
            thumbnail_hash_before_bright_colour(path, b"null")
        );
    }

    #[test]
    fn saved_edits_refresh_tiles_when_the_tone_response_changes() {
        let temp = tempfile::tempdir().unwrap();
        for name in ["saved.ARW", "saved.jpg"] {
            let source = temp.path().join(name);
            rawtonic_fs::atomic_write(&source, b"tile key fixture").unwrap();
            let path = source.to_str().unwrap();
            let cases: &[(&[u8], bool)] = &[
                (br#"{"lensCorrectionMode":"manual","highlights":-40}"#, true),
                (br#"{"lensCorrectionMode":"manual","toneVersion":29,"shadows":40}"#, true),
                (
                    br#"{"lensCorrectionMode":"manual","toneVersion":16,"masks":[{"adjustments":{"whites":74}}]}"#,
                    true,
                ),
                (br#"{"lensCorrectionMode":"manual","toneVersion":30,"shadows":40}"#, false),
                (b"null", false),
                (b"{}", false),
            ];
            for &(recipe, refresh) in cases {
                let before =
                    thumbnail_hash_for_engine(path, recipe, crate::preview_proxy::ENGINE_VERSION)
                        .unwrap();
                let now = thumbnail_hash_before_bright_colour(path, recipe).unwrap();
                assert_eq!(
                    now != before,
                    refresh,
                    "{name} {}",
                    String::from_utf8_lossy(recipe)
                );
                if refresh {
                    assert!(
                        older_tile_keys(path, recipe).contains(&before),
                        "keep the old tile available offline"
                    );
                }
            }
        }
    }

    #[test]
    fn raw_thumbnail_cache_renders_tone_slider_recipes_again() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("source.ARW");
        fs::write(&path, b"thumbnail-cache-fixture").unwrap();
        let path_str = path.to_str().unwrap();
        let modified = fs::metadata(&path)
            .unwrap()
            .modified()
            .unwrap()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let previous_hash = |adjustments: &[u8]| {
            let mut hasher = blake3::Hasher::new();
            hasher.update(path_str.as_bytes());
            hasher.update(&modified.to_le_bytes());
            hasher.update(adjustments);
            hasher.update(b"\0embedded-raw-orientation-v1");
            hasher.update(
                format!("\0raw-engine-{}", crate::preview_proxy::ENGINE_VERSION).as_bytes(),
            );
            hasher.update(b"\0display-copy-keeps-beyond-srgb-v1\0");
            hasher.finalize().to_hex().to_string()
        };
        for adjustments in [
            br#"{"toneVersion":30,"lensCorrectionMode":"manual","exposure":1}"#.as_slice(),
            br#"{"toneVersion":30,"lensCorrectionMode":"manual","contrast":0,"shadows":0,"whites":0,"blacks":0,"highlights":-40}"#,
        ] {
            assert_eq!(
                thumbnail_hash_before_bright_colour(path_str, adjustments).unwrap(),
                previous_hash(adjustments),
                "the tone sliders' tag is only for recipes that use them"
            );
        }
        // Never-edited RAWs (no lens mode) render with the current defaults
        // (lens profile, render version): made again when those change.
        for adjustments in [b"null".as_slice(), br#"{"toneVersion":30,"exposure":1}"#] {
            assert_ne!(
                thumbnail_hash_before_bright_colour(path_str, adjustments).unwrap(),
                previous_hash(adjustments)
            );
        }
        for adjustments in [
            br#"{"toneVersion":30,"lensCorrectionMode":"manual","contrast":20}"#.as_slice(),
            br#"{"toneVersion":30,"lensCorrectionMode":"manual","shadows":-30}"#,
            br#"{"toneVersion":30,"lensCorrectionMode":"manual","whites":-100}"#,
            br#"{"toneVersion":30,"lensCorrectionMode":"manual","blacks":5}"#,
        ] {
            assert_ne!(
                thumbnail_hash_before_bright_colour(path_str, adjustments).unwrap(),
                previous_hash(adjustments),
                "tone-slider thumbnails are rendered again"
            );
        }
        assert!(uses_tone_sliders(&serde_json::json!({
            "masks": [{ "adjustments": { "exposure": 1 } }, { "adjustments": { "whites": -20 } }]
        })));
        assert!(!uses_tone_sliders(&serde_json::json!({
            "masks": [{ "adjustments": { "exposure": 1, "contrast": 0 } }]
        })));
    }

    /// A new RAW recipe's thumbnail (none, or a Reset's) is made again since
    /// it renders with the new edit's tool responses. A saved preset without
    /// a lens mode is renewed for its lens default.
    #[test]
    fn raw_thumbnail_cache_renders_new_recipes_again() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("source.ARW");
        fs::write(&path, b"thumbnail-cache-fixture").unwrap();
        let path_str = path.to_str().unwrap();
        let modified = fs::metadata(&path)
            .unwrap()
            .modified()
            .unwrap()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        // The key before 2026-11-05 of a recipe without a lens mode and tone sliders.
        let previous_hash = |adjustments: &[u8]| {
            let mut hasher = blake3::Hasher::new();
            hasher.update(path_str.as_bytes());
            hasher.update(&modified.to_le_bytes());
            hasher.update(adjustments);
            hasher.update(b"\0embedded-raw-orientation-v1");
            hasher.update(
                format!("\0raw-engine-{}", crate::preview_proxy::ENGINE_VERSION).as_bytes(),
            );
            hasher.update(b"\0display-copy-keeps-beyond-srgb-v1\0");
            hasher.update(
                format!(
                    "\0never-edited-defaults-{}-{}",
                    rawtonic_engine::source_facts::VERSION,
                    rawtonic_engine::image_processing::RENDER_VERSION
                )
                .as_bytes(),
            );
            hasher.finalize().to_hex().to_string()
        };
        for adjustments in [b"null".as_slice(), b"{}", br#"{"sourceFrameVersion":3}"#] {
            assert_ne!(
                compute_thumbnail_cache_hash(path_str, adjustments).unwrap(),
                previous_hash(adjustments)
            );
        }
        let saved = br#"{"exposure":1}"#.as_slice();
        assert_ne!(
            compute_thumbnail_cache_hash(path_str, saved).unwrap(),
            previous_hash(saved)
        );
        assert!(older_tile_keys(path_str, saved).contains(&previous_hash(saved)));
    }

    #[test]
    fn masked_thumbnail_cache_invalidates_previous_renderer_only() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("source.jpg");
        fs::write(&path, b"thumbnail-cache-fixture").unwrap();
        let path_str = path.to_str().unwrap();
        let modified = fs::metadata(&path)
            .unwrap()
            .modified()
            .unwrap()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let previous_hash = |adjustments: &[u8]| {
            let mut hasher = blake3::Hasher::new();
            hasher.update(path_str.as_bytes());
            hasher.update(&modified.to_le_bytes());
            hasher.update(adjustments);
            hasher.finalize().to_hex().to_string()
        };
        for adjustments in [
            b"".as_slice(),
            b"null",
            br#"{"toneVersion":30,"exposure":1}"#,
            br#"{"toneVersion":30,"masks":[]}"#,
            br#"{"toneVersion":30,"masks":null}"#,
            br#"{"toneVersion":30,"masks":{}}"#,
        ] {
            assert_eq!(
                compute_thumbnail_cache_hash(path_str, adjustments).unwrap(),
                previous_hash(adjustments),
                "unmasked caches remain reusable"
            );
        }
        // The epoch also applies to empty/hidden/malformed definitions in a
        // nonempty array, since skipped-layer handling is part of this change.
        for adjustments in [
            br#"{"toneVersion":30,"masks":[{}]}"#.as_slice(),
            br#"{"toneVersion":30,"masks":[{"visible":false,"subMasks":[]}]}"#,
            br#"{"toneVersion":30,"masks":[{"visible":true,"subMasks":[]}]}"#,
        ] {
            assert_ne!(
                compute_thumbnail_cache_hash(path_str, adjustments).unwrap(),
                previous_hash(adjustments),
                "old masked pixels must be regenerated"
            );
        }
    }

    #[test]
    fn viewport_queue_is_bounded_ordered_and_excludes_inflight_duplicates() {
        let mut paths = vec!["busy".to_string(), "first".to_string(), "first".to_string()];
        paths.extend((0..600).map(|i| i.to_string()));
        let processing = ["busy".to_string()].into_iter().collect();
        let queue = visible_thumbnail_paths(paths, &processing);
        assert_eq!(queue.len(), 500);
        assert_eq!(queue[0], "first");
        assert_eq!(queue[499], "498");
        assert!(visible_thumbnail_paths(Vec::new(), &processing).is_empty());
    }

    fn names(paths: &[&str]) -> Vec<String> {
        paths.iter().map(|path| path.to_string()).collect()
    }

    #[test]
    fn lookup_publishes_before_the_tail_and_stops_on_replacement() {
        let seen = std::cell::Cell::new(0);
        let mut batches = Vec::new();
        stream_lookups(
            (0..20).map(|n| n.to_string()).collect(),
            |path| {
                seen.set(seen.get() + 1);
                (path != "2").then_some(())
            },
            |hits, misses| {
                batches.push((seen.get(), hits.len(), misses));
                batches.len() < 2
            },
        );
        assert_eq!(batches, [(1, 1, vec![]), (9, 7, names(&["2"]))]);
        stream_lookups(
            names(&["miss", "later"]),
            |_| None::<()>,
            |hits, misses| {
                assert!(hits.is_empty());
                assert_eq!(misses, names(&["miss"]));
                false
            },
        );
    }

    #[test]
    fn cached_camera_pair_matches_full_lookup_and_respects_edits_and_settings() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("a.arw");
        rawtonic_fs::atomic_write(&source, b"fixture").unwrap();
        let path = source.to_str().unwrap();
        let camera = embedded_thumbnail_hash(path).unwrap();
        let pair = |size| dir.path().join(format!("{camera}_{size}.jpg"));
        let mut settings = AppSettings::default();
        let read = |settings: &AppSettings| {
            let fast = ThumbnailInputs::read(path, settings, |_, _| panic!()).cached(
                path,
                dir.path(),
                settings,
            );
            let full = ThumbnailCacheEntry::lookup(path, dir.path(), settings, |_, _| panic!())
                .unwrap()
                .cached();
            assert_eq!(fast, full);
            fast
        };
        rawtonic_fs::atomic_write(&pair("small"), b"small").unwrap();
        assert!(read(&settings).is_none());
        rawtonic_fs::atomic_write(&pair("medium"), b"medium").unwrap();
        assert!(read(&settings).is_some());
        settings.always_decode_raw_thumbnails = Some(true);
        assert!(read(&settings).is_none());
        settings.always_decode_raw_thumbnails = Some(false);
        rawtonic_fs::atomic_write(
            &parse_virtual_path(path).1,
            br#"{"version":1,"rating":3,"adjustments":{"exposure":1}}"#,
        )
        .unwrap();
        assert!(read(&settings).is_none());
    }

    #[test]
    fn a_cancelled_generation_stops_at_the_next_photo_and_a_new_one_runs() {
        use std::sync::atomic::AtomicBool;
        let cancelled = AtomicBool::new(false);
        let mut queue = ThumbnailQueue::default();
        queue.replace(names(&["a", "b", "c"]));
        let Some(ThumbnailJob::Lookup { paths, generation }) =
            take_next_thumbnail_job(&mut queue, ThumbnailWork::Lookup, &cancelled)
        else {
            panic!("a new viewport is looked up first");
        };
        assert!(queue.queue_misses(generation, paths));
        assert_eq!(
            take_next_thumbnail_job(&mut queue, ThumbnailWork::Decode, &cancelled),
            Some(ThumbnailJob::Decode("a".into()))
        );

        cancelled.store(true, Ordering::SeqCst);
        assert_eq!(
            take_next_thumbnail_job(&mut queue, ThumbnailWork::Decode, &cancelled),
            None
        );
        assert!(
            queue.queued() == 0,
            "the rest of the cancelled queue is dropped"
        );

        // update_thumbnail_queue resets the flag when a new generation starts.
        cancelled.store(false, Ordering::SeqCst);
        queue.replace(names(&["d"]));
        assert!(matches!(
            take_next_thumbnail_job(&mut queue, ThumbnailWork::Lookup, &cancelled),
            Some(ThumbnailJob::Lookup { paths, .. }) if paths == names(&["d"])
        ));
    }

    #[test]
    fn a_viewport_is_looked_up_at_once_and_only_its_misses_are_decoded_in_visible_order() {
        use ThumbnailWork::{Decode, Lookup};
        let mut queue = ThumbnailQueue::default();
        queue.replace(names(&["first", "second", "third", "fourth"]));
        assert_eq!(queue.queued(), 4);
        assert!(!queue.has(Decode), "decoders wait for the lookup's misses");
        let Some(ThumbnailJob::Lookup { paths, generation }) = queue.take(Lookup) else {
            panic!("the whole viewport is one lookup");
        };
        assert_eq!(paths, names(&["first", "second", "third", "fourth"]));
        assert_eq!(queue.queued(), 0);

        // "second" and "fourth" were cached.
        assert!(queue.queue_misses(generation, names(&["first", "third"])));
        assert!(!queue.has(Lookup));
        assert_eq!(
            queue.take(Decode),
            Some(ThumbnailJob::Decode("first".into()))
        );
        assert_eq!(
            queue.take(Decode),
            Some(ThumbnailJob::Decode("third".into()))
        );
        assert_eq!(queue.take(Decode), None);
    }

    #[test]
    fn a_new_viewport_is_looked_up_while_the_decoders_are_busy() {
        use ThumbnailWork::{Decode, Lookup};
        let mut queue = ThumbnailQueue::default();
        queue.replace(names(&["passed"]));
        let Some(ThumbnailJob::Lookup { paths, generation }) = queue.take(Lookup) else {
            panic!("lookup expected");
        };
        assert!(queue.queue_misses(generation, paths));
        // Every decoder now works on a row the scroll passed; the rows it
        // stopped at are looked up without waiting for them.
        assert_eq!(
            queue.take(Decode),
            Some(ThumbnailJob::Decode("passed".into()))
        );
        queue.replace(names(&["shown"]));
        assert!(queue.has(Lookup));
        assert!(!queue.has(Decode));
    }

    #[test]
    fn a_lookup_overtaken_by_a_newer_viewport_queues_no_decodes() {
        use ThumbnailWork::{Decode, Lookup};
        let mut queue = ThumbnailQueue::default();
        queue.replace(names(&["passed-1", "passed-2"]));
        let Some(ThumbnailJob::Lookup { generation, .. }) = queue.take(Lookup) else {
            panic!("lookup expected");
        };
        // The user scrolled on while the cache was being looked up.
        queue.replace(names(&["shown"]));
        assert!(!queue.queue_misses(generation, names(&["passed-1", "passed-2"])));
        assert!(matches!(
            queue.take(Lookup),
            Some(ThumbnailJob::Lookup { paths, .. }) if paths == names(&["shown"])
        ));
        assert_eq!(
            queue.take(Decode),
            None,
            "the passed rows are never decoded"
        );

        // A replacement also drops decodes still waiting from the last one.
        queue.replace(names(&["a"]));
        let Some(ThumbnailJob::Lookup { paths, generation }) = queue.take(Lookup) else {
            panic!("lookup expected");
        };
        assert!(queue.queue_misses(generation, paths));
        queue.replace(names(&["b"]));
        assert_eq!(queue.take(Decode), None);
        assert!(queue.has(Lookup));
    }
}

#[cfg(test)]
mod lens_tile_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn lens_tile_preset_uses_export_default() {
        use rawtonic_engine::{lens_correction::LensDistortionParams, source_facts};
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("offline.CR3");
        let path = source.to_str().unwrap();
        source_facts::register(
            path,
            source_facts::SourceFacts {
                version: source_facts::VERSION,
                lensfun_default: Some((
                    "Maker".into(),
                    "Lens".into(),
                    LensDistortionParams::ptlens(0.01, -0.02, 0.0, [0.0; 3]),
                )),
                ..Default::default()
            },
        );
        let preset = json!({"exposure":0.5});
        let mut export = preset.clone();
        rawtonic_export::exif_processing::prepare_recipe_lens(&mut export, &source).unwrap();
        let tile = tile_recipe(&source, true, true, &preset).unwrap_or(preset);
        source_facts::forget(path);
        assert_eq!(export["lensCorrectionMode"], "auto");
        assert_eq!(tile, export);
        assert!(
            tile_recipe(&source, true, true, &json!({"lensCorrectionMode":"manual"})).is_none()
        );
    }

    #[cfg(unix)]
    #[test]
    fn lens_tile_offline_preview_is_renewed_on_reconnect() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        std::fs::write(dir.join("session.json"), "{}").unwrap();
        std::fs::write(dir.join("session.sqlite"), "").unwrap();
        let source = dir.join("Capture/photo.CR2");
        std::fs::create_dir_all(source.parent().unwrap()).unwrap();
        std::fs::write(&source, b"raw").unwrap();
        crate::preview_proxy::tests::cache_camera_crop_in_facts(
            &source,
            vec![0; 4],
            rawtonic_engine::source_facts::VERSION - 1,
        );
        let path = source.to_str().unwrap();
        let settings = AppSettings::default();
        let lookup = || ThumbnailCacheEntry::lookup(path, dir, &settings, |_, _| {}).unwrap();
        let online = lookup().developed_hash;
        let old = thumbnail_hash_for_facts(
            path,
            b"",
            crate::preview_proxy::ENGINE_VERSION,
            rawtonic_engine::source_facts::VERSION - 1,
        )
        .unwrap();
        std::fs::set_permissions(&source, std::fs::Permissions::from_mode(0o000)).unwrap();
        if std::fs::File::open(&source).is_ok() {
            return;
        }
        let offline = lookup().developed_hash;
        for size in ["small", "medium"] {
            std::fs::write(dir.join(format!("{offline}_{size}.jpg")), b"tile").unwrap();
        }
        assert_eq!(lookup().developed_hash, offline);
        std::fs::set_permissions(&source, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(lookup().developed_hash, online);
        assert_eq!(offline, old);
        assert_ne!(offline, online);
    }
}

/// A tile made without a graphics device never becomes the photograph's.
#[cfg(test)]
mod stopgap_tile_tests {
    use super::*;
    use serde_json::{Value, json};

    const EDIT: &str = r#"{"exposure":0.5,"saturation":-100}"#;

    /// An edited RAW and an edited JPEG with their sidecars.
    fn edited_photos(directory: &Path) -> [PathBuf; 2] {
        ["edited.ARW", "edited.jpg"].map(|name| {
            let source = directory.join(name);
            std::fs::write(&source, b"photo").unwrap();
            write_edit(&source, EDIT);
            source
        })
    }

    fn write_edit(source: &Path, adjustments: &str) {
        std::fs::write(
            format!("{}.rrdata", source.display()),
            format!(r#"{{"version":1,"rating":0,"adjustments":{adjustments}}}"#),
        )
        .unwrap();
    }

    fn lookup(path: &str, cache: &Path) -> ThumbnailCacheEntry {
        ThumbnailCacheEntry::lookup(path, cache, &AppSettings::default(), |_, _| {
            panic!("no cloud sidecar")
        })
        .unwrap()
    }

    #[test]
    fn without_graphics_only_a_photograph_without_an_edit_is_shown_whole() {
        let settings = AppSettings::default();
        let lacks = |name: &str, recipe: Value| lacks_graphics(Path::new(name), &recipe, &settings);
        let edit: Value = serde_json::from_str(EDIT).unwrap();
        for name in ["/photos/a.ARW", "/photos/a.jpg"] {
            assert!(lacks(name, edit.clone()), "{name}");
            assert!(!lacks(name, Value::Null), "{name} never edited");
        }
        // A RAW's recipe, a Reset's too, is developed by the graphics.
        assert!(lacks("/photos/a.ARW", json!({})));
        // A JPEG with only a label is the file as it is.
        assert!(!lacks("/photos/a.jpg", json!({"colorLabel": "red"})));
        // A crop at the corner is one the picture without graphics misses.
        let crop = json!({"crop": {"x": 0, "y": 0, "width": 10, "height": 10}});
        assert!(lacks("/photos/a.jpg", crop));
    }

    #[test]
    fn a_stopgap_is_not_kept_as_the_photographs_tile() {
        let temp = tempfile::tempdir().unwrap();
        let settings = AppSettings::default();
        for source in edited_photos(temp.path()) {
            let path = source.to_str().unwrap();
            let cache = temp
                .path()
                .join(format!("{}-cache", source.extension().unwrap().display()));
            std::fs::create_dir(&cache).unwrap();
            let folders = TileFolders::new(None, &cache);
            let picture = DynamicImage::new_rgb8(60, 40);

            let mut entry = lookup(path, &cache);
            let developed = entry.developed_hash.clone();
            entry
                .save(path, &picture, TileShows::Stopgap, &settings, &folders)
                .unwrap();
            assert!(!thumbnail_files_exist(&cache, &developed), "{path}");
            assert!(thumbnail_files_exist(&cache, &stopgap_hash(&developed)));
            assert!(entry.cached().is_some(), "the grid shows it for now");
            assert!(
                lookup(path, &cache).cached().is_none(),
                "the next lookup makes the tile again"
            );

            let mut entry = lookup(path, &cache);
            entry
                .save(path, &picture, TileShows::Developed, &settings, &folders)
                .unwrap();
            assert!(thumbnail_files_exist(&cache, &developed), "{path}");
            assert!(lookup(path, &cache).cached().is_some());
        }
    }

    #[test]
    fn the_last_tile_that_showed_an_edit_stays_instead_of_a_stopgap() {
        let temp = tempfile::tempdir().unwrap();
        let settings = AppSettings::default();
        for source in edited_photos(temp.path()) {
            let path = source.to_str().unwrap();
            let cache = temp
                .path()
                .join(format!("{}-cache", source.extension().unwrap().display()));
            std::fs::create_dir(&cache).unwrap();
            let folders = TileFolders::new(None, &cache);
            let picture = DynamicImage::new_rgb8(60, 40);
            let kept = |keys: &[String]| tile_to_keep(&cache, path, keys, None, None);
            let small = |hash: &str| {
                cache
                    .join(format!("{hash}_small.jpg"))
                    .to_string_lossy()
                    .into_owned()
            };

            let mut entry = lookup(path, &cache);
            let first = entry.developed_hash.clone();
            assert!(kept(std::slice::from_ref(&first)).is_none(), "no tile yet");
            entry
                .save(path, &picture, TileShows::Developed, &settings, &folders)
                .unwrap();
            assert_eq!(kept(std::slice::from_ref(&first)).unwrap().0, small(&first));

            // Edited again: the tile of the edit before stays, also beside a
            // stopgap made meanwhile.
            write_edit(&source, r#"{"exposure":1.5,"saturation":-100}"#);
            let mut entry = lookup(path, &cache);
            let second = entry.developed_hash.clone();
            assert_ne!(first, second);
            entry
                .save(path, &picture, TileShows::Stopgap, &settings, &folders)
                .unwrap();
            assert_eq!(
                kept(std::slice::from_ref(&second)).unwrap().0,
                small(&first)
            );

            // Saved over by another program: that tile shows the old picture.
            let set_mtime = |seconds| {
                std::fs::File::options()
                    .write(true)
                    .open(&source)
                    .unwrap()
                    .set_modified(
                        std::time::SystemTime::now() + std::time::Duration::from_secs(seconds),
                    )
                    .unwrap();
            };
            set_mtime(5);
            assert!(kept(std::slice::from_ref(&second)).is_none(), "{path}");
            // Nor once a late copy of it is indexed anew, or when the file
            // was saved over while the tile was being made.
            index_tile(&cache, path, Path::new(&small(&first))).unwrap();
            assert!(kept(std::slice::from_ref(&second)).is_none(), "{path}");
            let mut entry = lookup(path, &cache);
            let made = entry.developed_hash.clone();
            set_mtime(20);
            entry
                .save(path, &picture, TileShows::Developed, &settings, &folders)
                .unwrap();
            assert!(kept(&[]).is_none(), "{path}");
            assert!(thumbnail_files_exist(&cache, &made));
        }
    }
}

#[cfg(test)]
mod face_retouch_thumbnail_tests {
    use super::*;
    use base64::{Engine, engine::general_purpose};
    use serde_json::json;
    use std::io::Cursor;

    /// A 200 × 160 skin image with one dark spot at (60, 70), and a recipe
    /// that heals it (the face's 100 px crop covers the photo, found at
    /// full resolution).
    fn skin_and_recipe() -> (DynamicImage, serde_json::Value) {
        let image = image::Rgb32FImage::from_fn(200, 160, |x, y| {
            let t = (((x * 7 + y * 13) % 5) as f32 - 2.0) * 0.004;
            let d = ((x as f32 - 60.0).powi(2) + (y as f32 - 70.0).powi(2)).sqrt();
            let dark = if d < 5.0 { 0.07 } else { 0.0 };
            image::Rgb([0.24 + t - dark, 0.18 + t - dark, 0.15 + t - dark])
        });
        let mut png = Cursor::new(Vec::new());
        DynamicImage::ImageLuma8(image::GrayImage::from_pixel(100, 100, image::Luma([255])))
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let skin = format!(
            "data:image/png;base64,{}",
            general_purpose::STANDARD.encode(png.into_inner())
        );
        let recipe = json!({"faceRetouch": {
            "settings": {"blemishes": 100},
            "faces": [{
                "crop": [2.0, 0.0, 0.0, 0.0, 1.6, 0.0], "size": 100, "eyeDistance": 80.0,
                "skin": skin,
                "blemishes": [{"id": 1, "x": 60.0, "y": 70.0, "r": 5.0, "score": 0.4, "neck": false}],
                "kept": [],
            }],
        }});
        (DynamicImage::ImageRgb32F(image), recipe)
    }

    fn luma_at(image: &DynamicImage, x: u32, y: u32) -> f32 {
        image.to_rgb32f().get_pixel(x, y)[0]
    }

    #[test]
    fn a_reduced_proxy_places_the_face_retouch_where_the_full_render_does() {
        let (full, recipe) = skin_and_recipe();
        let on_full = retouched_base(&full, &recipe, 1.0, true).unwrap();
        assert!(
            luma_at(&on_full, 60, 70) > 0.2,
            "the full render heals the spot"
        );

        let proxy = full.resize_exact(100, 80, image::imageops::FilterType::Triangle);
        let spot = luma_at(&proxy, 30, 35);
        assert!(spot < 0.2, "the proxy shows the spot ({spot})");
        let on_proxy = retouched_base(&proxy, &recipe, 0.5, true).unwrap();
        let healed = luma_at(&on_proxy, 30, 35);
        assert!(healed > 0.2, "the proxy heals the same spot ({healed})");
        // Nothing is retouched where the full render leaves the skin alone.
        for (x, y) in [(10, 10), (80, 60), (40, 70)] {
            assert!((luma_at(&on_proxy, x, y) - luma_at(&proxy, x, y)).abs() < 0.03);
        }
    }

    #[test]
    fn a_retouch_whose_frame_is_stale_is_keyed_apart_from_the_unretouched_render() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("photo.jpg");
        std::fs::write(&source, b"source unchanged").unwrap();
        let path = source.to_str().unwrap();
        let modified = source_mtime(&source).unwrap();
        // The key a thumbnail was cached under before such a retouch was
        // placed through its stored frame (it was skipped).
        let skipped = |bytes: &[u8]| {
            let mut hasher = blake3::Hasher::new();
            hasher.update(cache_label(path, &source).as_bytes());
            hasher.update(&modified.to_le_bytes());
            hasher.update(bytes);
            hasher.finalize().to_hex().to_string()
        };
        let (_, mut recipe) = skin_and_recipe();
        recipe["toneVersion"] = json!(30);
        recipe["faceRetouch"]["frame"] = json!(rawtonic_engine::face_retouch::frame_key(&recipe));
        let current = serde_json::to_vec(&recipe).unwrap();
        assert_eq!(
            compute_thumbnail_cache_hash(path, &current).unwrap(),
            skipped(&current),
            "faces found in the photo's geometry keep their thumbnails"
        );
        recipe["flipHorizontal"] = json!(true);
        let stale = serde_json::to_vec(&recipe).unwrap();
        assert_ne!(
            compute_thumbnail_cache_hash(path, &stale).unwrap(),
            skipped(&stale),
            "a thumbnail cached while the retouch was skipped is made again"
        );
    }

    #[test]
    fn tiles_of_the_previous_engine_are_kept_while_the_original_is_offline() {
        // A decoder fix raises ENGINE_VERSION: tiles are developed again, but
        // while the original is unavailable the tile the previous engine
        // cached (as the release before keyed it) is better than none.
        let temp = tempfile::tempdir().unwrap();
        let raw = temp.path().join("B0001234.fff");
        std::fs::write(&raw, b"source unchanged").unwrap();
        let path = raw.to_str().unwrap();
        let edited = serde_json::to_vec(&json!({ "exposure": 0.5 })).unwrap();
        let previous = crate::preview_proxy::ENGINE_VERSION - 1;
        for recipe in [b"null".as_slice(), edited.as_slice()] {
            let current = compute_thumbnail_cache_hash(path, recipe).unwrap();
            let keys = previous_engine_tile_keys(path, recipe);
            let before = thumbnail_hash_for_engine(path, recipe, previous).unwrap();
            assert_ne!(current, before);
            assert_eq!(keys.first(), Some(&before));
            if let Some(older) = thumbnail_hash_before_base_colour(path, recipe, previous) {
                assert!(
                    keys.contains(&older),
                    "the previous engine's older keys too"
                );
            }
            assert!(!older_tile_keys(path, recipe).contains(&before));
        }

        // Offline (a proxy may be there): the previous engine's tile is
        // used; once the original is back, the tile is made again.
        let cache = temp.path().join("cache");
        std::fs::create_dir_all(&cache).unwrap();
        let (old, new) = ("a".repeat(64), "b".repeat(64));
        for size in ["small", "medium"] {
            std::fs::write(cache.join(format!("{old}_{size}.jpg")), b"tile").unwrap();
        }
        let offline = temp.path().join("offline").join("B0001234.fff");
        let key = |source: &Path| {
            keep_previous_engine_tile(&cache, source, new.clone(), || vec![old.clone()])
        };
        assert_eq!(key(&offline), old, "kept while the original is unavailable");
        assert_eq!(key(&raw), new, "made again from the original");
        for size in ["small", "medium"] {
            std::fs::write(cache.join(format!("{new}_{size}.jpg")), b"tile").unwrap();
        }
        assert_eq!(key(&offline), new, "a tile of the current engine wins");
    }

    /// Frame version 4 (non-square photosites stretched): a never-edited
    /// or new-edit tile of a format it can change (NEF, DNG, KDC) gets a new
    /// key once, decided without reading the original, and the earlier key
    /// stays an offline fallback; edits in an older frame and other formats
    /// keep their keys.
    #[test]
    fn tiles_of_formats_frame_version_4_changes_are_made_again_once() {
        let temp = tempfile::tempdir().unwrap();
        let engine = crate::preview_proxy::ENGINE_VERSION;
        for name in ["DSC_0001.NEF", "IMG_0001.dng", "P0001.kdc"] {
            let raw = temp.path().join(name);
            std::fs::write(&raw, b"source unchanged").unwrap();
            let path = raw.to_str().unwrap();
            for recipe in [&b"null"[..], b"", br#"{"sourceFrameVersion":4}"#] {
                let before = thumbnail_hash_before_pixel_aspect(path, recipe, engine).unwrap();
                assert_ne!(compute_thumbnail_cache_hash(path, recipe).unwrap(), before);
                assert!(older_tile_keys(path, recipe).contains(&before), "{name}");
            }
            for edited in [&br#"{"exposure":0.5}"#[..], br#"{"sourceFrameVersion":3}"#] {
                assert_eq!(
                    thumbnail_hash_before_pixel_aspect(path, edited, engine),
                    None
                );
            }
        }
        let cr3 = temp.path().join("IMG_0001.CR3");
        std::fs::write(&cr3, b"source unchanged").unwrap();
        assert_eq!(
            thumbnail_hash_before_pixel_aspect(cr3.to_str().unwrap(), b"null", engine),
            None
        );
        // While the original is unavailable a missing frame-v4 tile keeps
        // the earlier key where an earlier tile (or a proxy) could show the
        // photo, so nothing of the older frame is rendered under the new
        // one; online, and once the new tile is there, the new key.
        let nef = temp.path().join("DSC_0001.NEF");
        let path = nef.to_str().unwrap();
        let new = compute_thumbnail_cache_hash(path, b"null").unwrap();
        let before = thumbnail_hash_before_pixel_aspect(path, b"null", engine).unwrap();
        let cache = temp.path().join("cache");
        std::fs::create_dir_all(&cache).unwrap();
        let gone = temp.path().join("offline/DSC_0001.NEF");
        let key = |source: &Path| {
            frame_tile_while_offline(&cache, source, new.clone(), || Some(before.clone()))
        };
        // Nothing could stand in: the new key, the original never asked.
        assert_eq!(key(&gone), new);
        for size in ["small", "medium"] {
            std::fs::write(cache.join(format!("{before}_{size}.jpg")), b"tile").unwrap();
        }
        assert_eq!(key(&gone), before);
        assert_eq!(key(&nef), new);
        for size in ["small", "medium"] {
            std::fs::write(cache.join(format!("{new}_{size}.jpg")), b"tile").unwrap();
        }
        assert_eq!(key(&gone), new);
        assert_eq!(
            frame_tile_while_offline(&cache, &gone, before.clone(), || None),
            before
        );
    }

    #[test]
    fn never_edited_orf_tiles_are_made_again_once_with_the_old_tile_kept_offline() {
        let temp = tempfile::tempdir().unwrap();
        let orf = temp.path().join("P1010001.ORF");
        std::fs::write(&orf, b"source unchanged").unwrap();
        let path = orf.to_str().unwrap();
        let before =
            thumbnail_hash_before_orf_preview(path, b"null", crate::preview_proxy::ENGINE_VERSION)
                .unwrap();
        assert_ne!(compute_thumbnail_cache_hash(path, b"null").unwrap(), before);
        assert_ne!(compute_thumbnail_cache_hash(path, b"").unwrap(), before);
        assert!(older_tile_keys(path, b"null").contains(&before));
        // Offline with only the earlier tile cached, that tile is shown;
        // online, the new key (made again from the camera's preview).
        let cache = temp.path().join("cache");
        std::fs::create_dir_all(&cache).unwrap();
        for size in ["small", "medium"] {
            std::fs::write(cache.join(format!("{before}_{size}.jpg")), b"tile").unwrap();
        }
        let new = compute_thumbnail_cache_hash(path, b"null").unwrap();
        let gone = temp.path().join("offline/P1010001.ORF");
        assert_eq!(
            orf_tile_while_offline(&cache, &gone, new.clone(), || Some(before.clone())),
            before
        );
        assert_eq!(
            orf_tile_while_offline(&cache, &orf, new.clone(), || Some(before.clone())),
            new
        );
        // An edited ORF with a saved lens mode and other RAWs do not get this tag.
        let edited = br#"{"toneVersion":30,"exposure":0.5,"lensCorrectionMode":"manual"}"#;
        assert_eq!(
            thumbnail_hash_before_bright_colour(path, edited),
            thumbnail_hash_before_orf_preview(path, edited, crate::preview_proxy::ENGINE_VERSION)
        );
        let cr2 = temp.path().join("IMG_0001.CR2");
        std::fs::write(&cr2, b"source unchanged").unwrap();
        let cr2 = cr2.to_str().unwrap();
        assert_eq!(
            compute_thumbnail_cache_hash(cr2, b"null"),
            thumbnail_hash_before_orf_preview(cr2, b"null", crate::preview_proxy::ENGINE_VERSION)
        );
    }

    #[test]
    fn an_offline_orf_lookup_finds_both_legacy_tiles_even_with_a_matching_proxy() {
        let temp = tempfile::tempdir().unwrap();
        let lib = rawtonic_catalog::Library::create(
            temp.path(),
            "Olympus",
            rawtonic_catalog::Mode::Session,
        )
        .unwrap();
        let source = lib.directory.join("Capture/photo.ORF");
        std::fs::write(&source, b"ORF fixture").unwrap();
        std::fs::write(
            lib.directory.join("Capture/photo.ORF.rrdata"),
            br#"{"version":1,"rating":0,"adjustments":null}"#,
        )
        .unwrap();
        lib.add_files(std::slice::from_ref(&source)).unwrap();
        let path = source.to_str().unwrap();
        let cache = temp.path().join("cache");
        std::fs::create_dir(&cache).unwrap();
        let proxy = DynamicImage::ImageRgb32F(image::Rgb32FImage::from_pixel(
            8,
            8,
            image::Rgb([0.2, 0.3, 0.4]),
        ));
        crate::preview_proxy::write_for_test(&source, &proxy, 8);
        let legacy =
            thumbnail_hash_before_orf_preview(path, b"null", crate::preview_proxy::ENGINE_VERSION)
                .unwrap();
        let small = cache.join(format!("{legacy}_small.jpg"));
        let medium = cache.join(format!("{legacy}_medium.jpg"));
        for tile in [&small, &medium] {
            std::fs::write(tile, b"cached tile").unwrap();
        }
        let settings = AppSettings::default();
        let lookup = || {
            ThumbnailCacheEntry::lookup(path, &cache, &settings, |_, _| {
                panic!("fixture has no cloud sidecar")
            })
            .unwrap()
            .cached()
        };
        assert!(lookup().is_none(), "online, renew the legacy tiles");

        std::fs::rename(&source, temp.path().join("disconnected.ORF")).unwrap();
        assert_eq!(
            crate::preview_proxy::stands_for_by_recipe(&source, &serde_json::Value::Null),
            Some(true)
        );
        let (found_small, found_medium, _, _) = lookup().expect("offline, keep the legacy tiles");
        assert_eq!(Path::new(&found_small), small);
        assert_eq!(Path::new(&found_medium), medium);
    }

    #[test]
    fn retouched_raw_tiles_on_a_reduced_base_are_made_again() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::write(
            temp.path().join("session.json"),
            br#"{"id":"retouch-proxy"}"#,
        )
        .unwrap();
        let source = temp.path().join("Capture/photo.RAF");
        std::fs::create_dir_all(source.parent().unwrap()).unwrap();
        std::fs::write(&source, b"source unchanged").unwrap();
        let path = source.to_str().unwrap();
        let (_, mut recipe) = skin_and_recipe();
        recipe["lensCorrectionMode"] = json!("manual");
        recipe["faceRetouch"]["frame"] = json!(rawtonic_engine::face_retouch::frame_key(&recipe));
        let bytes = serde_json::to_vec(&recipe).unwrap();
        // A fast decode is a reduced base too: the tile is made again.
        assert_ne!(
            thumbnail_hash_before_bright_colour(path, &bytes),
            thumbnail_hash_before_refreshes(path, &bytes, crate::preview_proxy::ENGINE_VERSION)
        );
        let proxy = crate::preview_proxy::proxy_path(&source).expect("proxy location");
        std::fs::create_dir_all(proxy.parent().unwrap()).unwrap();
        std::fs::write(&proxy, b"proxy").unwrap();
        assert_ne!(
            thumbnail_hash_before_bright_colour(path, &bytes),
            thumbnail_hash_before_refreshes(path, &bytes, crate::preview_proxy::ENGINE_VERSION)
        );
        // A recipe without face retouch is made again only for its display
        // copy (`raw_tiles_that_clamped_colours_are_made_again…`).
        let plain = serde_json::to_vec(&json!({"lensCorrectionMode": "manual"})).unwrap();
        assert_ne!(
            thumbnail_hash_before_bright_colour(path, &plain),
            thumbnail_hash_before_refreshes(path, &plain, crate::preview_proxy::ENGINE_VERSION)
        );
    }

    #[test]
    fn raw_tiles_that_clamped_colours_are_made_again_unless_their_proxy_still_clamps() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::write(
            temp.path().join("session.json"),
            br#"{"id":"display-copy"}"#,
        )
        .unwrap();
        let source = temp.path().join("Capture/photo.RAF");
        std::fs::create_dir_all(source.parent().unwrap()).unwrap();
        std::fs::write(&source, b"source unchanged").unwrap();
        let path = source.to_str().unwrap();
        let bytes =
            serde_json::to_vec(&json!({"toneVersion":30,"lensCorrectionMode": "manual"})).unwrap();
        // Developed from the RAW: a new key, so the tile is made again.
        assert_ne!(
            thumbnail_hash_before_bright_colour(path, &bytes),
            thumbnail_hash_before_refreshes(path, &bytes, crate::preview_proxy::ENGINE_VERSION)
        );
        // A JPEG was never reduced with a clamp that mattered.
        let jpeg = temp.path().join("Capture/photo.jpg");
        std::fs::write(&jpeg, b"jpeg").unwrap();
        let jpeg_path = jpeg.to_str().unwrap();
        assert_eq!(
            compute_thumbnail_cache_hash(jpeg_path, &bytes),
            thumbnail_hash_before_refreshes(
                jpeg_path,
                &bytes,
                crate::preview_proxy::ENGINE_VERSION
            )
        );
        // Developed from a proxy that clamps: the tile shows that, so it
        // keeps its key until the proxy is made again.
        let image = DynamicImage::ImageRgb32F(image::Rgb32FImage::from_pixel(
            80,
            60,
            image::Rgb([0.2, 0.3, 0.4]),
        ));
        crate::preview_proxy::write_for_test(&source, &image, 40);
        assert_ne!(
            thumbnail_hash_before_bright_colour(path, &bytes),
            thumbnail_hash_before_refreshes(path, &bytes, crate::preview_proxy::ENGINE_VERSION),
            "a renewed proxy holds the colours: its tile is made again"
        );
        crate::preview_proxy::clear_display_copy_marker_for_test(&source);
        let new_edit = b"null".as_slice();
        assert_ne!(
            thumbnail_hash_before_bright_colour(path, new_edit),
            thumbnail_hash_before_refreshes(path, new_edit, crate::preview_proxy::ENGINE_VERSION),
            "without frame facts the stale frame-0 proxy cannot prove a match for a new RAF edit"
        );
        crate::preview_proxy::record_standard_frames_for_test(
            &source,
            vec![0; rawtonic_engine::source_frame::VERSION as usize + 1],
        );
        // These frame facts say every recipe version develops frame 0.
        assert_eq!(
            thumbnail_hash_before_bright_colour(path, new_edit),
            thumbnail_hash_before_refreshes(path, new_edit, crate::preview_proxy::ENGINE_VERSION)
        );
        // The proxy is the master's: it holds the key of every recipe of the
        // same decode variant until it is renewed.
        std::fs::write(
            temp.path().join("Capture/photo.RAF.rrdata"),
            br#"{"version":1,"rating":0,"adjustments":{"lensCorrectionMode":"manual"}}"#,
        )
        .unwrap();
        assert_eq!(
            thumbnail_hash_before_bright_colour(path, &bytes),
            thumbnail_hash_before_refreshes(path, &bytes, crate::preview_proxy::ENGINE_VERSION),
            "a stale proxy holds the key of every recipe of its variant until it is renewed"
        );
    }

    /// A session with a master (cross-bilateral colour noise filter) and a
    /// virtual copy (multi-scale), the master's proxy written and then stale.
    fn session_with_a_copy_of_another_variant(temp: &Path) -> (PathBuf, String, Vec<u8>, Vec<u8>) {
        std::fs::write(temp.join("session.json"), br#"{"id":"copy-variant"}"#).unwrap();
        let source = temp.join("Capture/photo.RAF");
        std::fs::create_dir_all(source.parent().unwrap()).unwrap();
        std::fs::write(&source, b"source unchanged").unwrap();
        let master = br#"{"toneVersion":30,"colorNoiseVersion":1,"lensCorrectionMode":"manual"}"#;
        let copy = br#"{"toneVersion":30,"colorNoiseVersion":9,"lensCorrectionMode":"manual"}"#;
        std::fs::write(
            temp.join("Capture/photo.RAF.rrdata"),
            format!(
                r#"{{"version":1,"rating":0,"adjustments":{}}}"#,
                String::from_utf8_lossy(master)
            ),
        )
        .unwrap();
        let image = DynamicImage::ImageRgb32F(image::Rgb32FImage::from_pixel(
            80,
            60,
            image::Rgb([0.2, 0.3, 0.4]),
        ));
        crate::preview_proxy::write_for_test(&source, &image, 40);
        crate::preview_proxy::clear_display_copy_marker_for_test(&source);
        let copy_path = format!("{}?vc=c0ffee", source.to_string_lossy());
        (source, copy_path, master.to_vec(), copy.to_vec())
    }

    #[test]
    fn a_copy_of_another_decode_variant_is_made_again_while_the_masters_proxy_clamps() {
        let temp = tempfile::tempdir().unwrap();
        let (source, copy_path, master, copy) = session_with_a_copy_of_another_variant(temp.path());
        let master_path = source.to_str().unwrap();
        // The master's tile is developed from its stale proxy: old key.
        assert_eq!(
            thumbnail_hash_before_bright_colour(master_path, &master),
            thumbnail_hash_before_refreshes(
                master_path,
                &master,
                crate::preview_proxy::ENGINE_VERSION
            )
        );
        // The copy's decode differs, so it renders from the RAW (never from
        // that proxy): its tile is made again now, not once the master's
        // proxy is renewed.
        assert_ne!(
            thumbnail_hash_before_bright_colour(&copy_path, &copy),
            thumbnail_hash_before_refreshes(
                &copy_path,
                &copy,
                crate::preview_proxy::ENGINE_VERSION
            )
        );
    }

    #[cfg(unix)]
    #[test]
    fn an_offline_copy_of_another_variant_keeps_its_old_tile_beside_the_masters_proxy() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let (source, _, master, copy) = session_with_a_copy_of_another_variant(temp.path());
        let cache = temp.path().join("cache");
        std::fs::create_dir_all(&cache).unwrap();
        let (old, new) = ("a".repeat(64), "b".repeat(64));
        for size in ["small", "medium"] {
            std::fs::write(cache.join(format!("{old}_{size}.jpg")), b"tile").unwrap();
        }
        std::fs::set_permissions(&source, std::fs::Permissions::from_mode(0o000)).unwrap();
        if std::fs::File::open(&source).is_ok() {
            return;
        }
        let key = |recipe: &[u8]| {
            keep_tile_of_unavailable_original(
                &cache,
                &source,
                &serde_json::from_slice(recipe).unwrap(),
                new.clone(),
                || vec![old.clone()],
            )
        };
        // The master's proxy stands for the master: its tile is renewed.
        assert_eq!(key(&master), new);
        // It cannot show the copy, and the RAW cannot be read: the old tile
        // stays instead of a blank.
        assert_eq!(key(&copy), old);
        std::fs::set_permissions(&source, std::fs::Permissions::from_mode(0o644)).unwrap();
    }

    /// A never-edited photo with camera defaults set cannot get them from a
    /// proxy while its original is offline (CID1 review round 3): its old
    /// tile stays; an edited one, or without camera defaults, renews.
    #[test]
    fn a_proxy_does_not_replace_a_tile_with_camera_defaults_of_an_offline_original() {
        use rawtonic_engine::develop_defaults::{CameraDefaults, DevelopDefaults};
        let mut defaults = DevelopDefaults::default();
        let never_edited = serde_json::Value::Null;
        let edited = serde_json::json!({ "exposure": 0.5 });
        assert!(!proxy_lacks_camera_defaults(&defaults, &never_edited));
        defaults.cameras.push(CameraDefaults {
            make: "Canon".into(),
            model: "EOS R5".into(),
            serial: None,
            name: None,
            settings: Default::default(),
            inherit: false,
        });
        assert!(proxy_lacks_camera_defaults(&defaults, &never_edited));
        assert!(!proxy_lacks_camera_defaults(&defaults, &edited));
    }

    /// An evicted cloud original is not developed for a tile, so a preview
    /// that stands for its recipe does not renew the key: the old tile
    /// stays instead of a blank (PXV1 review).
    #[test]
    fn an_evicted_cloud_original_keeps_its_tile_though_its_preview_stands_for_it() {
        let temp = tempfile::tempdir().unwrap();
        let (source, _, master, _) = session_with_a_copy_of_another_variant(temp.path());
        let cache = temp.path().join("cache");
        std::fs::create_dir_all(&cache).unwrap();
        let (old, new) = ("a".repeat(64), "b".repeat(64));
        for size in ["small", "medium"] {
            std::fs::write(cache.join(format!("{old}_{size}.jpg")), b"tile").unwrap();
        }
        crate::file_management::simulate_cloud_placeholder(&source);
        let master = serde_json::from_slice(&master).unwrap();
        assert_eq!(
            crate::preview_proxy::stands_for_by_recipe(&source, &master),
            Some(true)
        );
        let chosen =
            keep_tile_of_unavailable_original(&cache, &source, &master, new, || vec![old.clone()]);
        assert_eq!(chosen, old);
    }

    #[cfg(unix)]
    #[test]
    fn an_offline_copy_with_an_evicted_master_sidecar_finds_its_renewed_tile() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let (source, copy_path, _, copy) = session_with_a_copy_of_another_variant(temp.path());
        // The key of a tile made while the master's sidecar could be read.
        let made = compute_thumbnail_cache_hash(&copy_path, &copy).unwrap();
        // Looked up with the master's sidecar evicted, as the grid does.
        crate::file_management::simulate_cloud_placeholder(
            &temp.path().join("Capture/photo.RAF.rrdata"),
        );
        let new = compute_thumbnail_cache_hash(&copy_path, &copy).unwrap();
        let renewed = thumbnail_hash_with_display_copy_renewed(
            &copy_path,
            &copy,
            crate::preview_proxy::ENGINE_VERSION,
        )
        .unwrap();
        assert!(made != new && made != renewed);
        for (name, cached) in [("renewed", &renewed), ("made since", &made)] {
            let cache = temp.path().join(name);
            std::fs::create_dir_all(&cache).unwrap();
            for size in ["small", "medium"] {
                std::fs::write(cache.join(format!("{cached}_{size}.jpg")), b"tile").unwrap();
            }
            crate::file_management::simulate_cloud_placeholder(
                &temp.path().join("Capture/photo.RAF.rrdata"),
            );
            std::fs::set_permissions(&source, std::fs::Permissions::from_mode(0o000)).unwrap();
            let offline = std::fs::File::open(&source).is_err();
            let chosen = keep_tile_of_unavailable_original(
                &cache,
                &source,
                &serde_json::from_slice(&copy).unwrap(),
                new.clone(),
                || older_tile_keys(&copy_path, &copy),
            );
            std::fs::set_permissions(&source, std::fs::Permissions::from_mode(0o644)).unwrap();
            if offline {
                // Whether the master's proxy fits is not known without the
                // download: a tile cached after the refresh is found; the
                // older one stays otherwise (tested above), never a blank.
                assert_eq!(&chosen, cached, "{name}");
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn an_offline_copy_finds_the_tile_cached_while_its_masters_proxy_clamped() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let (source, copy_path, _, _) = session_with_a_copy_of_another_variant(temp.path());
        // A recipe another refresh marker applies to (a LUT), beside the
        // display copy's: the tile cached before this fix has that marker
        // only.
        let copy = br#"{"colorNoiseVersion":9,"lensCorrectionMode":"manual","lutPath":"x.cube"}"#;
        let cache = temp.path().join("cache");
        std::fs::create_dir_all(&cache).unwrap();
        let held = thumbnail_hash_with_display_copy_held(
            &copy_path,
            copy,
            crate::preview_proxy::ENGINE_VERSION,
        )
        .unwrap();
        let new = compute_thumbnail_cache_hash(&copy_path, copy).unwrap();
        let before =
            thumbnail_hash_before_refreshes(&copy_path, copy, crate::preview_proxy::ENGINE_VERSION)
                .unwrap();
        assert!(held != new && held != before);
        for size in ["small", "medium"] {
            std::fs::write(cache.join(format!("{held}_{size}.jpg")), b"tile").unwrap();
        }
        std::fs::set_permissions(&source, std::fs::Permissions::from_mode(0o000)).unwrap();
        let offline = std::fs::File::open(&source).is_err();
        let chosen = keep_tile_of_unavailable_original(
            &cache,
            &source,
            &serde_json::from_slice(copy).unwrap(),
            new,
            || older_tile_keys(&copy_path, copy),
        );
        std::fs::set_permissions(&source, std::fs::Permissions::from_mode(0o644)).unwrap();
        if offline {
            assert_eq!(chosen, held);
        }
    }

    #[test]
    fn a_disconnected_original_keeps_the_tile_cached_before_the_refresh() {
        let temp = tempfile::tempdir().unwrap();
        let cache = temp.path().join("cache");
        std::fs::create_dir_all(&cache).unwrap();
        let (old, new) = ("a".repeat(64), "b".repeat(64));
        let put = |hash: &str| {
            for size in ["small", "medium"] {
                std::fs::write(cache.join(format!("{hash}_{size}.jpg")), b"tile").unwrap();
            }
        };
        let gone = temp.path().join("drive/photo.jpg");
        let present = temp.path().join("photo.jpg");
        std::fs::write(&present, b"photo").unwrap();
        let key = |source: &Path| {
            keep_tile_of_unavailable_original(
                &cache,
                source,
                &serde_json::Value::Null,
                new.clone(),
                || vec![old.clone()],
            )
        };
        assert_eq!(key(&gone), new, "no old tile: nothing to keep");
        put(&old);
        assert_eq!(key(&gone), old, "offline: the old tile stays");
        assert_eq!(key(&present), new, "online: made again");
        #[cfg(unix)]
        {
            // Present but not readable (a cloud placeholder, a locked file):
            // nothing to develop from either.
            use std::os::unix::fs::PermissionsExt;
            let locked = temp.path().join("locked.jpg");
            std::fs::write(&locked, b"photo").unwrap();
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
            if std::fs::File::open(&locked).is_err() {
                assert_eq!(
                    key(&locked),
                    old,
                    "an unreadable original keeps the old tile"
                );
            }
        }
        put(&new);
        assert_eq!(key(&gone), new, "the new tile wins once it exists");
    }
}
