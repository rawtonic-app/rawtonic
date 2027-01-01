//! Transitional adapter between the inherited renderer and the portable DB.
use crate::ipc::CommandError;
use rawtonic_catalog::{Library, Mode, Summary, session_for};
use rawtonic_fs::Canonical;
use rawtonic_metadata::photo_ref::{SIDECAR_SUFFIX, sidecar_name};
use rayon::prelude::*;
use serde_json::Value;
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
};
use tauri::{Emitter, Manager};

#[cfg(test)]
pub(crate) static BEFORE_SIDECAR_WRITE: Mutex<Vec<(PathBuf, &'static str)>> =
    Mutex::new(Vec::new());

static WRITE_LOCK: Mutex<()> = Mutex::new(());
/// The threads waiting for `WRITE_LOCK` or for `sidecar_field_edit`.
static WAITING_FOR_A_TURN: AtomicUsize = AtomicUsize::new(0);

/// `lock`, counted while it waits (`let_waiting_turns_go`).
pub(crate) fn counted_turn<T>(lock: impl FnOnce() -> T) -> T {
    WAITING_FOR_A_TURN.fetch_add(1, Ordering::SeqCst);
    let turn = lock();
    WAITING_FOR_A_TURN.fetch_sub(1, Ordering::SeqCst);
    turn
}

/// Waits until nothing waits for a turn. For a writer of many photographs
/// that takes the turns anew for each: a `Mutex` alone usually hands them
/// straight back to it, and a save in Develop waits for the whole run.
pub(crate) fn let_waiting_turns_go() {
    while WAITING_FOR_A_TURN.load(Ordering::SeqCst) > 0 {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}
static CANCEL_IMPORT: AtomicBool = AtomicBool::new(false);
static IMPORT_RUNNING: AtomicBool = AtomicBool::new(false);
/// The import grid's background capture-time reads (`session_ingest_capture_times`)
/// belong to the dialog that listed the photographs: each dialog scan
/// (`session_ingest_scan`, not the duplicate check of a photograph opened in
/// Develop) starts a new generation in `CAPTURE_GRID`, a read keeps the
/// generation it was asked in, and an import or an eject stops every read up
/// to the current generation (`CAPTURE_STOPPED`). So a later scan of
/// another dialog reads on while a read of the stopped dialog stays
/// stopped, and a scan that is not a dialog's changes nothing.
static CAPTURE_GRID: AtomicU64 = AtomicU64::new(1);
static CAPTURE_STOPPED: AtomicU64 = AtomicU64::new(0);
/// The capture-time reads running now, so an eject waits for their file.
static CAPTURE_READS: rawtonic_ingest::capture::CaptureReads =
    rawtonic_ingest::capture::CaptureReads::new();
/// The longest an eject waits for a capture-time read under way, as a
/// budget (not a measured read time: the reads of a CR3's boxes and a
/// TIFF's late IFDs are unmeasured on real cards, `capture::capture_stamp`):
/// a card that stalls must not hold the eject for good.
const EJECT_READ_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// Stops the capture-time reads of the current dialog between files.
fn stop_capture_reads() {
    CAPTURE_STOPPED.fetch_max(CAPTURE_GRID.load(Ordering::Acquire), Ordering::AcqRel);
}

/// Whether a read asked in dialog generation `grid` is stopped (either an
/// import/eject stopped it, or a newer dialog scan has superseded it).
fn capture_read_stopped(grid: u64) -> bool {
    grid < CAPTURE_GRID.load(Ordering::Acquire) || CAPTURE_STOPPED.load(Ordering::Acquire) >= grid
}

/// `stop_capture_reads`, then waits (at most `limit`) for the file a read
/// has open to be released. False when a read was still running at the limit.
fn stop_capture_reads_and_wait(limit: std::time::Duration) -> bool {
    stop_capture_reads();
    CAPTURE_READS.wait_idle(limit)
}
static ACTIVE_LIBRARY: OnceLock<Mutex<Option<PathBuf>>> = OnceLock::new();

fn active() -> &'static Mutex<Option<PathBuf>> {
    ACTIVE_LIBRARY.get_or_init(|| Mutex::new(None))
}
thread_local! {
    // Each Rayon task pins one already-resolved photo owner. This prevents
    // another window/library opening from redirecting its sidecar helpers.
    static WRITE_LIBRARY: std::cell::RefCell<Option<Option<PathBuf>>> = const { std::cell::RefCell::new(None) };
}

pub(crate) fn with_culling_owner<T>(directory: Option<&str>, work: impl FnOnce() -> T) -> T {
    struct RestoreTarget(Option<Option<PathBuf>>);
    impl Drop for RestoreTarget {
        fn drop(&mut self) {
            WRITE_LIBRARY.with(|target| {
                target.replace(self.0.take());
            });
        }
    }
    let previous = WRITE_LIBRARY.with(|target| target.replace(Some(directory.map(PathBuf::from))));
    let _restore = RestoreTarget(previous);
    work()
}

/// The turn of a catalog metadata write outside the commands that already
/// take it (the capture-facts pass taking a camera's rating).
pub(crate) fn write_turn() -> std::sync::MutexGuard<'static, ()> {
    counted_turn(|| {
        WRITE_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    })
}
fn io_error(e: impl std::fmt::Display) -> io::Error {
    io::Error::other(e.to_string())
}

fn library_io_error(directory: &Path, e: rawtonic_catalog::CatalogError) -> io::Error {
    io_error(e.on_library_drive(directory))
}
/// The photograph an editor sidecar belongs to. Its file may be missing (an
/// offline photograph the library still holds); a virtual copy's sidecar
/// names no registered photograph and stays a plain file.
fn source_for_sidecar(sidecar: &Path) -> Option<PathBuf> {
    let name = sidecar
        .file_name()?
        .to_str()?
        .strip_suffix(SIDECAR_SUFFIX)?;
    let source = sidecar.with_file_name(name);
    (source.is_file() || crate::formats::is_supported_image_file(name)).then_some(source)
}

/// The photograph and copy id a virtual copy's sidecar
/// (`<photo>.<copy>.rrdata`) belongs to; None for other sidecars.
pub(crate) fn copy_for_sidecar(sidecar: &Path) -> Option<(PathBuf, String)> {
    let name = sidecar
        .file_name()?
        .to_str()?
        .strip_suffix(SIDECAR_SUFFIX)?;
    let (source, copy) = name.rsplit_once('.')?;
    (rawtonic_catalog::valid_copy_id(copy) && crate::formats::is_supported_image_file(source))
        .then(|| (sidecar.with_file_name(source), copy.to_string()))
}

/// `source` in the form the library registers paths: canonical, also when
/// the file (or its whole drive) is gone.
fn registered_form(source: &Path) -> PathBuf {
    if let Ok(path) = source.canonical() {
        return path;
    }
    match (
        source.parent().and_then(|p| p.canonical().ok()),
        source.file_name(),
    ) {
        (Some(parent), Some(name)) => parent.join(name),
        _ => source.to_path_buf(),
    }
}
/// Resolve by the original ownership rule: a photograph's own session first
/// (the session folder above it, or the open session's own Capture, Selects
/// or Output folder outside it, G38), otherwise the catalog selected when
/// the command was submitted. An open session does not claim files in other
/// folders.
pub(crate) fn culling_library_for(source: &Path, selected: Option<&Path>) -> Option<PathBuf> {
    session_for(source)
        .or_else(|| crate::photo_library::outside_folder_owner(source))
        .or_else(|| {
            selected
                .filter(|dir| {
                    dir.join(rawtonic_catalog::layout::CATALOG_MANIFEST)
                        .is_file()
                })
                .map(Path::to_path_buf)
        })
}

pub(crate) fn active_library_directory() -> Option<PathBuf> {
    active().lock().ok()?.clone()
}

fn library_for(source: &Path) -> Option<PathBuf> {
    // This scope is installed per photograph, only AFTER its real owner was
    // resolved or its receipt's asset id validated; None explicitly means an
    // unmanaged sidecar. Never install the UI's selected directory directly.
    if let Some(owner) = WRITE_LIBRARY.with(|target| target.borrow().clone()) {
        return owner;
    }
    culling_library_for(source, active_library_directory().as_deref())
}

type KeptLibraries = HashMap<PathBuf, Option<Rc<Library>>>;

thread_local! {
    /// Inside `with_libraries_kept`: the libraries `read_editor_sidecar`
    /// opened on this thread (None: no scope), also those that did not open.
    static KEPT_LIBRARIES: RefCell<Option<KeptLibraries>> = const { RefCell::new(None) };
}

#[cfg(test)]
thread_local! {
    /// How often this thread opened a library for `read_editor_sidecar`.
    pub(crate) static KEPT_LIBRARY_OPENS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Runs `f` with each library `read_editor_sidecar` needs opened once on
/// this thread: a grid tile batch reads one recipe per managed photo, and
/// each open of the catalog is a connection plus its manifest and schema
/// checks (G53). Nested scopes share the outer one; nothing outlives the
/// outermost scope, also on a panic. The connection never leaves its
/// thread. Outside a scope every read opens its own.
pub(crate) fn with_libraries_kept<R>(f: impl FnOnce() -> R) -> R {
    struct Scope(bool);
    impl Drop for Scope {
        fn drop(&mut self) {
            if self.0 {
                KEPT_LIBRARIES.with(|kept| *kept.borrow_mut() = None);
            }
        }
    }
    let outer = KEPT_LIBRARIES.with(|kept| {
        let mut kept = kept.borrow_mut();
        let outer = kept.is_none();
        if outer {
            *kept = Some(HashMap::new());
        }
        outer
    });
    let _scope = Scope(outer);
    f()
}

thread_local! {
    /// Inside `with_own_recipes_kept`: the recipe `read_editor_sidecar` found
    /// for each sidecar on this thread (None: no scope).
    static KEPT_RECIPES: RefCell<Option<HashMap<PathBuf, Option<Value>>>> =
        const { RefCell::new(None) };
}

#[cfg(test)]
thread_local! {
    /// How often this thread read a library recipe (not taken from a snapshot).
    pub(crate) static KEPT_RECIPE_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Runs `f` with each library recipe read once on this thread: one tile
/// job (its lookup, the cache key's proxy check, its render) reads the same
/// photo's recipe several times and must see one snapshot of it, also when
/// an edit lands meanwhile (G53). A scope inside another shares nothing with
/// it, and the outer one goes on with its own afterwards: it is another tile,
/// taken up while this one waits for a parallel step (COPYTILE1).
pub(crate) fn with_own_recipes_kept<R>(f: impl FnOnce() -> R) -> R {
    struct Outer(Option<HashMap<PathBuf, Option<Value>>>);
    impl Drop for Outer {
        fn drop(&mut self) {
            KEPT_RECIPES.with(|kept| *kept.borrow_mut() = self.0.take());
        }
    }
    let _outer = Outer(KEPT_RECIPES.with(|kept| kept.borrow_mut().replace(HashMap::new())));
    f()
}

fn open_kept_library(directory: &Path) -> Option<Rc<Library>> {
    let known = KEPT_LIBRARIES.with(|kept| {
        kept.borrow()
            .as_ref()
            .and_then(|kept| kept.get(directory).cloned())
    });
    if let Some(known) = known {
        return known;
    }
    #[cfg(test)]
    KEPT_LIBRARY_OPENS.with(|opens| opens.set(opens.get() + 1));
    let opened = if KEPT_LIBRARIES.with(|kept| kept.borrow().is_some()) {
        Library::open_for_batch(directory)
    } else {
        Library::open(directory)
    }
    .ok()
    .map(Rc::new);
    KEPT_LIBRARIES.with(|kept| {
        if let Some(kept) = kept.borrow_mut().as_mut() {
            kept.insert(directory.to_path_buf(), opened.clone());
        }
    });
    opened
}

/// The session or open catalog that manages `path`, if any.
pub(crate) fn library_dir_for(path: &Path) -> Option<PathBuf> {
    library_for(path)
}

/// Whether the file at `path` is a photograph by now: an asset of the
/// session or catalog managing its folder, or a file with an editor
/// sidecar beside it, its own or a virtual copy's (edited as a photo). An
/// export there is never replaced ("If a file exists": Replace if
/// changed). `known`: the other
/// libraries the app knows (its recent libraries).
pub(crate) fn is_library_photo(path: &Path, known: &[PathBuf]) -> bool {
    if rawtonic_metadata::photo_ref::has_editor_sidecar(path) {
        return true;
    }
    in_libraries(path, known, |lib, path| {
        !matches!(lib.asset_at(path), Ok(None))
    })
}

/// Whether the file at `path` is one a library keeps with one of its
/// photos (the camera JPEG of a RAW+JPEG pair), by its recorded path, also
/// after another program changed it (a caption added elsewhere), asked of
/// the same libraries as [`is_library_photo`]. Save As never replaces it.
pub(crate) fn is_library_companion(path: &Path, known: &[PathBuf]) -> bool {
    use rawtonic_fs::Canonical;
    let path = path.canonical().unwrap_or_else(|_| path.to_path_buf());
    in_libraries(&path, known, |lib, path| match lib.companion_records() {
        Ok(records) => records.iter().any(|record| record.path == path),
        // Unreadable: taken as keeping it.
        Err(_) => true,
    })
}

/// Whether `holds` answers yes for `path` in the library managing its
/// folder (one that cannot be read counts as holding it) or in any other
/// library the app knows (`known`; one gone or unreadable holds nothing).
fn in_libraries(path: &Path, known: &[PathBuf], holds: impl Fn(&Library, &Path) -> bool) -> bool {
    // The library managing the file's folder, found from the file itself
    // (not from the library an export runs under), else the open one.
    let owner = culling_library_for(path, active_library_directory().as_deref());
    if let Some(owner) = &owner {
        match Library::open(owner) {
            Ok(lib) => {
                if holds(&lib, path) {
                    return true;
                }
            }
            // The library of its folder cannot be read: taken as holding it.
            Err(_) => return true,
        }
    }
    // Every other library the app knows (a catalog registers files
    // anywhere). One that is gone or unreadable lists nothing.
    let mut seen: Vec<&Path> = owner.iter().map(PathBuf::as_path).collect();
    for directory in known {
        if seen.contains(&directory.as_path()) || !directory.is_dir() {
            continue;
        }
        seen.push(directory);
        if let Ok(lib) = Library::open(directory)
            && holds(&lib, path)
        {
            return true;
        }
    }
    false
}

pub fn is_managed_source(source: &Path) -> bool {
    library_for(source).is_some()
}

/// Catalog metadata of a managed source (for exports), `None` elsewhere.
pub fn catalog_metadata(source: &Path) -> Option<rawtonic_metadata::Metadata> {
    let lib = Library::open(&library_for(source)?).ok()?;
    let asset = lib.asset_at(source).ok()??;
    lib.metadata(&asset.id).ok()
}

/// Whether the library of `source` marked it as a file Rawtonic rendered
/// with generated areas (`Library::has_generated_provenance`): its exports
/// are marked so. False outside a library.
pub(crate) fn generated_provenance(source: &Path) -> bool {
    (|| {
        let lib = Library::open(&library_for(source)?).ok()?;
        let asset = lib.asset_at(source).ok()??;
        lib.has_generated_provenance(&asset.id).ok()
    })()
    .unwrap_or(false)
}

/// The corrected capture time of a managed source (Shift Capture Time),
/// `None` elsewhere.
pub(crate) fn capture_override(
    source: &Path,
) -> Option<rawtonic_catalog::capture_time::CaptureTime> {
    let lib = Library::open(&library_for(source)?).ok()?;
    let asset = lib.asset_at(source).ok()??;
    lib.capture_override(&asset.id).ok()?
}

/// `exif` (a map read from the file or kept with its decode, which may be
/// older than the latest correction, reset or undo) with the capture time
/// as it is now: the photograph's EXIF map (which every correction
/// rewrites), then its correction, if it has one. What the app shows.
pub(crate) fn with_capture_override(
    source: &Path,
    mut exif: HashMap<String, String>,
) -> HashMap<String, String> {
    if let Some(current) = crate::exif_processing::read_rrexif_sidecar(source) {
        for key in [
            "DateTimeOriginal",
            "SubSecTimeOriginal",
            "OffsetTimeOriginal",
        ] {
            match current.get(key) {
                Some(value) => exif.insert(key.into(), value.clone()),
                None => exif.remove(key),
            };
        }
    }
    if let Some(time) = capture_override(source) {
        for (key, value) in time.exif_fields() {
            match value {
                Some(value) => exif.insert(key.into(), value),
                None => exif.remove(key),
            };
        }
    }
    exif
}

/// Whether a virtual copy's sidecar (`<photo>.<copy>.rrdata`) is taken: its
/// file is there, or the library keeps that copy (an offline photograph's).
pub(crate) fn copy_exists(sidecar: &Path) -> bool {
    if sidecar.exists() {
        return true;
    }
    let Some((source, copy)) = copy_for_sidecar(sidecar) else {
        return false;
    };
    let Some(lib) = library_for(&source).and_then(|dir| Library::open(&dir).ok()) else {
        return false;
    };
    lib.asset_at(&source)
        .ok()
        .flatten()
        .is_some_and(|asset| matches!(lib.copy_state(&asset.id, &copy), Ok(Some(_))))
}

pub fn read_editor_sidecar(sidecar: &Path) -> Option<Value> {
    let known = KEPT_RECIPES.with(|kept| {
        kept.borrow()
            .as_ref()
            .and_then(|kept| kept.get(sidecar).cloned())
    });
    if let Some(known) = known {
        return known;
    }
    #[cfg(test)]
    KEPT_RECIPE_READS.with(|reads| reads.set(reads.get() + 1));
    let state = read_editor_sidecar_now(sidecar);
    KEPT_RECIPES.with(|kept| {
        if let Some(kept) = kept.borrow_mut().as_mut() {
            kept.insert(sidecar.to_path_buf(), state.clone());
        }
    });
    state
}

fn read_editor_sidecar_now(sidecar: &Path) -> Option<Value> {
    if let Some((source, copy)) = copy_for_sidecar(sidecar) {
        // A virtual copy: its sidecar file decides while the photograph is
        // there; offline, the copy the library keeps.
        if source.is_file() {
            return None;
        }
        let lib = open_kept_library(&library_for(&source)?)?;
        let asset = lib.asset_at(&source).ok()??;
        return lib.copy_state(&asset.id, &copy).ok().flatten();
    }
    let source = source_for_sidecar(sidecar)?;
    let dir = library_for(&source)?;
    let lib = open_kept_library(&dir)?;
    let asset = lib.asset_at(&source).ok()??;
    lib.editor_state(&asset.id).ok().flatten()
}

/// Resolve each owning library once per directory and stream primary states
/// through one connection per library. The caller keeps only its listing fields;
/// full edit payloads are released before visiting the next photo.
pub(crate) fn visit_editor_sidecars(
    sources: &[PathBuf],
    mut visit: impl FnMut(&Path, &Path, Option<Value>),
) {
    let mut directories = HashMap::<PathBuf, Option<PathBuf>>::new();
    let mut groups = HashMap::<PathBuf, HashMap<PathBuf, Vec<PathBuf>>>::new();
    for source in sources {
        let Some(parent) = source.parent() else {
            continue;
        };
        let library = directories
            .entry(parent.to_owned())
            .or_insert_with(|| library_for(source));
        let Some(library) = library else { continue };
        // Offline photographs keep their edits from the library.
        let canonical = registered_form(source);
        groups
            .entry(library.clone())
            .or_default()
            .entry(canonical)
            .or_default()
            .push(source.clone());
    }
    for (directory, aliases) in groups {
        let Some(lib) = open_kept_library(&directory) else {
            continue;
        };
        visit_resolved_sidecars(&lib, aliases, |source, state| {
            let sidecar = source.with_file_name(sidecar_name(source, None));
            visit(source, &sidecar, state);
        });
    }
}

fn visit_resolved_sidecars(
    lib: &Library,
    aliases: HashMap<PathBuf, Vec<PathBuf>>,
    mut visit: impl FnMut(&Path, Option<Value>),
) {
    let mut pending: HashSet<_> = aliases.keys().cloned().collect();
    let paths = pending.clone();
    let mut publish = |canonical: &Path, state: Option<Value>| {
        for source in &aliases[canonical] {
            visit(source, state.clone());
        }
    };
    let result = lib.visit_editor_states(&paths, |path, state| {
        pending.remove(path);
        publish(path, state);
    });
    if result.is_ok() {
        // Unregistered paths have no database state. They still read their
        // real sidecars, without reopening the same database per photo.
        for path in pending {
            publish(&path, None);
        }
    }
}

/// What the open photographs' files were when they were opened (size and
/// sampled content, `rawtonic_catalog::fingerprint`; the modification time
/// is left out, so a `touch`, a copy without times or a cloud mount
/// rounding times changes nothing). A save or export of an open photograph
/// whose file is another one now would put the edit of the image the user
/// saw onto an image they did not.
static OPENED_FILES: std::sync::LazyLock<Mutex<HashMap<PathBuf, String>>> =
    std::sync::LazyLock::new(Default::default);

/// What a refused save or export tells the user (the editor offers Reload).
pub const FILE_REPLACED: &str = "This photo's file was replaced on disk since you opened it. Reload to see the new file with your edit applied.";

/// Records the file at `source` as the one the user sees (on open, on
/// reload, after our own writes to it). Returns whether it differs from the
/// one recorded before, so caches of the old image are dropped.
pub(crate) fn note_file_opened(source: &Path) -> bool {
    let Ok(now) = rawtonic_catalog::fingerprint(source) else {
        return false;
    };
    let before = OPENED_FILES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(source.to_path_buf(), now.clone());
    before.is_some_and(|before| before != now)
}

/// The identity to pin to an export queued now: the file the user opened
/// when the photograph is open, else the file as it is now. None when it
/// cannot be read (offline photographs have no file to check).
pub(crate) fn source_identity(source: &Path) -> Option<String> {
    let opened = OPENED_FILES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(source)
        .cloned();
    opened.or_else(|| rawtonic_catalog::fingerprint(source).ok())
}

/// Whether the file at `source` is the one `identity` names (an unreadable
/// file is left to the export's own error).
pub(crate) fn file_is(source: &Path, identity: &str) -> bool {
    rawtonic_catalog::fingerprint(source).is_ok_and(|now| now == identity) || !source.is_file()
}

/// The message when the open photograph at `source` has another file now
/// than when it was opened; `None` for a photograph not open, a file that
/// is gone (offline photographs are edited on their preview) or unchanged.
pub(crate) fn file_replaced_since_open(source: &Path) -> Option<&'static str> {
    let recorded = OPENED_FILES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(source)
        .cloned()?;
    // An evicted original is not read to be compared (macOS would download it).
    if crate::file_management::is_cloud_placeholder(source) {
        return None;
    }
    let now = rawtonic_catalog::fingerprint(source).ok()?;
    (now != recorded).then_some(FILE_REPLACED)
}

/// The error of an editor sidecar write of a library photograph (not a
/// virtual copy) the library committed but whose derived sidecar beside
/// the photograph could not be written (a write-protected folder): the
/// library is what its recipe is read from (`read_editor_sidecar`), so the
/// edit is saved and its undo holds; the file follows on the next save. Tell it from other errors with
/// [`saved_in_library`].
#[derive(Debug)]
pub struct DerivedSidecarUnwritten(io::Error);

impl std::fmt::Display for DerivedSidecarUnwritten {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "saved in the library; the sidecar file next to the photo could not be written: {}",
            self.0
        )
    }
}

impl std::error::Error for DerivedSidecarUnwritten {}

fn derived_unwritten(e: io::Error) -> io::Error {
    io::Error::other(DerivedSidecarUnwritten(e))
}

/// Why only the derived sidecar was not written, when `error` (of
/// [`write_editor_sidecar_from`]) left the edit saved in the library.
pub fn saved_in_library(error: &io::Error) -> Option<&io::Error> {
    error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<DerivedSidecarUnwritten>())
        .map(|unwritten| &unwritten.0)
}

/// The catalog owns the recipe, but another app can add fields to the
/// file after it was indexed. Carry those fields into the next catalog
/// commit before deriving the file again.
fn keep_sidecar_extensions<'a>(
    path: &Path,
    bytes: &'a [u8],
    base: &SidecarBase,
) -> io::Result<(Value, std::borrow::Cow<'a, [u8]>)> {
    let mut state: Value = serde_json::from_slice(bytes).map_err(io_error)?;
    let text = match base {
        // The first library save already read and checked this file.
        SidecarBase::File(text) => text.clone(),
        SidecarBase::Library if crate::file_management::is_cloud_placeholder(path) => None,
        SidecarBase::Library => rawtonic_export::sidecars::read_sidecar_text(path),
    };
    let changed = text
        .and_then(|text| serde_json::from_str(&text).ok())
        .is_some_and(|disk| merge_sidecar_extensions(&disk, &mut state));
    let bytes = if changed {
        std::borrow::Cow::Owned(serde_json::to_vec_pretty(&state).map_err(io_error)?)
    } else {
        std::borrow::Cow::Borrowed(bytes)
    };
    Ok((state, bytes))
}

pub(crate) fn merge_sidecar_extensions(disk: &Value, state: &mut Value) -> bool {
    let mut changed = rawtonic_metadata::sidecars::keep_editor_extensions(disk, state);
    if let (Some(previous), Some(replacement)) =
        (disk.get("adjustments"), state.get_mut("adjustments"))
    {
        changed |=
            rawtonic_engine::image_processing::keep_adjustment_extensions(previous, replacement);
    }
    changed
}

/// An error, naming the file, when the sidecar at `path` is there but cannot
/// be read or is damaged.
pub(crate) fn check_sidecar(path: &Path) -> io::Result<()> {
    let named = |e: &dyn std::fmt::Display| io::Error::other(format!("{}: {e}", path.display()));
    match rawtonic_fs::read_optional(path) {
        Ok(Some(bytes)) => serde_json::from_slice::<serde::de::IgnoredAny>(&bytes)
            .map(|_| ())
            .map_err(|e| named(&e)),
        Ok(None) => Ok(()),
        Err(e) => Err(named(&e)),
    }
}

/// Authority for a read-modify-write. The library's record wins only
/// when the edit was actually made on that record. File(None) is an
/// empty slot, never permission to replace a file that appears later.
#[derive(Debug)]
pub(crate) enum SidecarBase {
    Library,
    File(Option<std::sync::Arc<str>>),
}

pub(crate) fn changed_edits(path: &Path) -> io::Error {
    io::Error::other(format!(
        "The saved edits changed on disk ({}). Nothing was overwritten. Reload the photo.",
        path.display()
    ))
}

impl SidecarBase {
    fn publish(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        let Self::File(expected) = self else {
            return rawtonic_fs::atomic_write(path, bytes).map_err(io_error);
        };
        match rawtonic_fs::write_if_unchanged(path, expected.as_deref().map(str::as_bytes), bytes) {
            Ok(true) => Ok(()),
            // Only diagnose on failure: the byte comparison replaces the
            // old second read and parse of every file, including a paste.
            result => {
                if let Err(error) = check_sidecar(path) {
                    return Err(io::Error::other(crate::exif_processing::unreadable_at(
                        path, error,
                    )));
                }
                match result {
                    Err(error) => Err(io_error(error)),
                    _ => Err(changed_edits(path)),
                }
            }
        }
    }
}

// Test fixtures sometimes seed the whole editor state directly.
#[cfg(test)]
pub fn write_editor_sidecar(path: impl AsRef<Path>, bytes: impl AsRef<[u8]>) -> io::Result<()> {
    let path = path.as_ref();
    let (_, base) =
        crate::exif_processing::load_sidecar_to_change(path).map_err(io::Error::other)?;
    write_editor_sidecar_from(path, bytes, &base)
}

/// Writes an editor sidecar: through the library that holds the photograph
/// (committed first), then the sidecar beside it. A sidecar that is there
/// but cannot be read is never replaced, unless the library holds the edits
/// it is derived from. An error after the
/// library committed a photograph's own recipe is a
/// [`DerivedSidecarUnwritten`].
pub(crate) fn write_editor_sidecar_from(
    path: &Path,
    bytes: impl AsRef<[u8]>,
    base: &SidecarBase,
) -> io::Result<()> {
    write_editor_sidecar_observed(path, bytes, base, None)
}

/// Report the recipe actually committed to the library, including any
/// extensions it adopted. A failure to publish the derived file afterwards
/// still leaves the editor with that committed recipe.
pub(crate) fn write_editor_sidecar_observed(
    path: &Path,
    bytes: impl AsRef<[u8]>,
    base: &SidecarBase,
    committed: Option<&mut Value>,
) -> io::Result<()> {
    let _lock = counted_turn(|| WRITE_LOCK.lock()).map_err(io_error)?;
    #[cfg(test)]
    BEFORE_SIDECAR_WRITE
        .lock()
        .unwrap()
        .retain(|(target, content)| {
            if target != path {
                return true;
            }
            fs::write(path, content).unwrap();
            false
        });
    rawtonic_export::sidecars::forget_kept_sidecar(path);
    let bytes = bytes.as_ref();
    if let Some(source) = copy_for_sidecar(path)
        .map(|(source, _)| source)
        .or_else(|| source_for_sidecar(path))
        && let Some(message) = file_replaced_since_open(&source)
    {
        return Err(io::Error::other(message));
    }
    // A copy that has come online, or a library no longer open,
    // cannot turn a library-based edit into an unconditional file write.
    if matches!(base, SidecarBase::Library) && read_editor_sidecar_now(path).is_none() {
        return Err(changed_edits(path));
    }
    if let Some((source, copy)) = copy_for_sidecar(path)
        && let Some(dir) = library_for(&source)
    {
        // A virtual copy of a library photograph: the library keeps it too,
        // so it stays listed and editable while the photograph is offline;
        // its sidecar is written only beside a file that is there.
        let lib = Library::open(&dir).map_err(io_error)?;
        let state: Value = serde_json::from_slice(bytes).map_err(io_error)?;
        let online = source.is_file();
        let asset = if online && !crate::file_management::is_cloud_placeholder(&source) {
            match lib.add_asset(&source) {
                Ok(asset) => Some(asset),
                Err(e) => {
                    let e = e.on_library_drive(&dir);
                    if matches!(e, rawtonic_catalog::CatalogError::DriveFull { .. }) {
                        return Err(io_error(e));
                    }
                    None
                }
            }
        } else {
            lib.asset_at(&source).map_err(io_error)?
        };
        if let Some(asset) = &asset {
            let previous = if online {
                lib.copy_state(&asset.id, &copy).map_err(io_error)?
            } else {
                None
            };
            crate::library_search::announcing_ai_facts(&lib, &asset.id, || {
                lib.save_copy_state(&asset.id, &copy, &state)
            })
            .map_err(|e| library_io_error(&dir, e))?;
            if !online {
                return Ok(());
            }
            // Not a `DerivedSidecarUnwritten`: while the photograph is there
            // its copy is read from this file (`read_editor_sidecar`), so
            // an edit the file did not get is not saved, and the library
            // goes back to what it held (a relink writes that out).
            let derived = lib
                .version_for(&asset.id, Some(&copy))
                .map_err(io_error)
                .and_then(|version| {
                    with_library_snapshots(&lib, version.as_deref(), bytes, &state)
                        .map(std::borrow::Cow::into_owned)
                });
            let written = derived.and_then(|derived| {
                base.publish(path, &derived).or_else(|e| {
                    // Replaced, but the folder could not be synced after
                    // it (a folder that cannot be read): the file holds
                    // the edit, so it is saved; the library keeps it.
                    if std::fs::read(path).is_ok_and(|now| now == derived) {
                        log::warn!("{} written, its folder not synced: {e}", path.display());
                        Ok(())
                    } else {
                        Err(e)
                    }
                })
            });
            if written.is_err() {
                let restored = match &previous {
                    Some(previous) => {
                        crate::library_search::announcing_ai_facts(&lib, &asset.id, || {
                            lib.save_copy_state(&asset.id, &copy, previous)
                        })
                        .map(|_| ())
                    }
                    None => lib.remove_copy(&asset.id, &copy).map(|_| ()),
                };
                if let Err(e) = restored {
                    log::warn!(
                        "Virtual copy {copy} of {} keeps an edit its sidecar did not get: {e}",
                        source.display()
                    );
                }
            }
            return written;
        }
        return base.publish(path, bytes);
    }
    if let Some(source) = source_for_sidecar(path)
        && let Some(dir) = library_for(&source)
        && !source.is_file()
    {
        // An offline photograph (file missing, drive disconnected) is edited
        // on its preview: the library keeps the edit; the derived sidecar and
        // XMP follow when it is relinked. Never write beside a missing file.
        let lib = Library::open(&dir).map_err(io_error)?;
        if let Some(asset) = lib.asset_at(&source).map_err(io_error)? {
            let state: Value = serde_json::from_slice(bytes).map_err(io_error)?;
            return crate::library_search::announcing_ai_facts(&lib, &asset.id, || {
                lib.save_editor_state(&asset.id, &state)
            })
            .map_err(|e| library_io_error(&dir, e));
        }
        // A virtual copy's sidecar or an unregistered file: a plain file.
        base.publish(path, bytes)
    } else if let Some(source) = source_for_sidecar(path)
        && let Some(dir) = library_for(&source)
    {
        let lib = Library::open(&dir).map_err(io_error)?;
        // A first library save adopts the file. Check before committing
        // it to SQLite as well as at publication beside the photograph.
        if let SidecarBase::File(expected) = base
            && rawtonic_fs::read_optional(path)?.as_deref()
                != expected.as_deref().map(str::as_bytes)
        {
            return Err(changed_edits(path));
        }
        let (state, bytes) = keep_sidecar_extensions(path, bytes, base)?;
        // An evicted original is not fingerprinted (macOS would download it):
        // only a photograph the library already has is saved for it.
        let asset = if crate::file_management::is_cloud_placeholder(&source) {
            lib.asset_at(&source).map_err(io_error)?.ok_or_else(|| {
                io::Error::other("original is in the cloud — download it to apply settings")
            })?
        } else {
            lib.add_asset(&source)
                .map_err(|e| library_io_error(&dir, e))?
        };
        // The first save of a photograph whose sidecar the library has not
        // adopted takes over that sidecar's snapshots (`save_editor_state`).
        crate::library_search::announcing_ai_facts(&lib, &asset.id, || {
            lib.save_editor_state(&asset.id, &state)
        })
        .map_err(|e| library_io_error(&dir, e))?;
        if let Some(recipe) = committed {
            recipe.clone_from(&state["adjustments"]);
        }
        let version = lib
            .primary_version(&asset.id)
            .map_err(io_error)
            .map_err(derived_unwritten)?;
        let bytes = with_library_snapshots(&lib, Some(&version), &bytes, &state)
            .map_err(derived_unwritten)?;
        // SQLite committed first. A failed derived write can be retried without losing edits.
        base.publish(path, &bytes).map_err(derived_unwritten)?;
        if let Err(e) = lib.sync_xmp(&asset.id) {
            log::warn!(
                "Edit saved in database; XMP pending for {}: {e}",
                source.display()
            );
        }
        Ok(())
    } else {
        base.publish(path, bytes)
    }
}

/// The editor sidecar `bytes` (`state`) of a library version as it is
/// written beside the photograph: with the library's snapshots of
/// `version`, which are authoritative, in place of those it carries; the
/// same bytes when they agree.
fn with_library_snapshots<'a>(
    lib: &Library,
    version: Option<&str>,
    bytes: &'a [u8],
    state: &Value,
) -> io::Result<std::borrow::Cow<'a, [u8]>> {
    use rawtonic_catalog::snapshots;
    let kept = match version {
        Some(version) => lib.snapshots(version).map_err(io_error)?,
        None => Vec::new(),
    };
    if kept.is_empty()
        && state.get(snapshots::SIDECAR_KEY).is_none()
        && state.get(snapshots::STRINGS_KEY).is_none()
    {
        return Ok(std::borrow::Cow::Borrowed(bytes));
    }
    let mut derived = state.clone();
    snapshots::set_in_state(&mut derived, &kept).map_err(io_error)?;
    let same = |key| state.get(key) == derived.get(key);
    if same(snapshots::SIDECAR_KEY) && same(snapshots::STRINGS_KEY) {
        return Ok(std::borrow::Cow::Borrowed(bytes));
    }
    Ok(std::borrow::Cow::Owned(
        serde_json::to_vec_pretty(&derived).map_err(io_error)?,
    ))
}

/// The folder an output is written into; "." for a bare file name (a relative
/// `--output` of the headless export), whose parent is the empty path.
pub use rawtonic_export::output::write_new_output;

/// The photographs in a session folder (its working folders, not caches,
/// Trash or outputs), in walk order. Hidden files and folders are skipped,
/// as in ingest: macOS writes `._name` companions on exFAT and network
/// drives, which carry a photo's extension but are not photographs.
fn session_photos(lib: &Library) -> anyhow::Result<Vec<PathBuf>> {
    let mut photos = Vec::new();
    for entry in walkdir::WalkDir::new(&lib.directory)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| {
            e.depth() == 0
                // The session's Output folders, current and former, whatever
                // their names, and its own-data folders (G38).
                || !lib.in_output_folder(e.path())
                    && !e.path().starts_with(lib.folder_path(rawtonic_catalog::session_folders::FolderRole::Output))
                    && !e.file_name().to_string_lossy().starts_with('.')
                    && !matches!(
                        e.file_name().to_str(),
                        Some(
                            "masks"
                                | "resources"
                                | "profiles"
                                | "Trash"
                                | "previews"
                                | "smart-previews"
                        )
                    )
        })
    {
        let entry = entry?;
        if !entry.file_type().is_file() {
            continue;
        }
        let ext = entry
            .path()
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if ![
            "arw", "dng", "cr3", "cr2", "nef", "raf", "rw2", "orf", "pef", "jpg", "jpeg", "png",
            "tif", "tiff", "heic", "heif", "hif", "webp", "avif", "jxl",
        ]
        .contains(&ext.as_str())
        {
            continue;
        }
        photos.push(entry.into_path());
    }
    Ok(photos)
}

/// Brings a session up to its folder: photographs renamed or moved inside
/// it are followed with their edits, new ones are added with what their
/// sidecars hold (all in one transaction, one import batch), and
/// registered ones never edited adopt sidecars that appeared later (each in
/// one transaction). A photograph whose sidecar cannot be read is left out
/// and logged, so it is never registered without its edits.
///
/// A catalog does not register a file whose content equals a photograph it
/// holds (the one duplicate rule of import, Add Folder and this scan,
/// `ingest::batch::add_batch`): the file is returned with the photograph it
/// copies, for the activity panel; Synchronize Folder lists it (unticked) for
/// whoever wants it anyway.
fn index_folder(lib: &Library) -> anyhow::Result<Vec<SkippedDuplicate>> {
    let known = lib.index_entries()?;
    let mut new = Vec::new();
    let sidecars = rawtonic_metadata::sidecars::Sidecars::new();
    for photo in session_photos(lib)? {
        if let Some(asset) = known.get(&photo) {
            // Removed from the library, its file kept: it stays out.
            if asset.removed || !asset.needs_metadata_adoption {
                continue;
            }
            // Neutral files without sidecars need no more per-asset DB
            // queries; `adopt_contents` checks again inside its transaction,
            // so an edit or explicit clear made since the index snapshot stays.
            match rawtonic_catalog::Contents::read_sidecars_with(&photo, &sidecars) {
                Ok(contents) => {
                    // In the photograph's turn: a save in Develop that found
                    // it unedited writes first, and nothing is adopted then.
                    let _turn = crate::library_search::photo_turn();
                    lib.adopt_contents(&asset.id, &contents)?;
                }
                Err(e) => log::warn!("Sidecar not adopted: {e:#}"),
            }
        } else if let Some(id) = lib.vanished_as(&photo)?
            && let Ok(report) = lib.relink(&id, &photo, true)
        {
            // The same photograph, renamed or moved here in Finder (a
            // renamed folder): followed with its edits rather than
            // registered again as an unedited duplicate.
            let _turn = write_turn();
            after_relink(lib, &report);
        } else {
            new.push(photo);
        }
    }
    if new.is_empty() {
        return Ok(Vec::new());
    }
    // Renamed (or moved and renamed) while the session was closed: a file
    // with the content hash on record for a missing photograph is that
    // photograph (Synchronize Folder's verified move), followed with its
    // edits instead of registered again unedited beside the missing one.
    // Files that may be a missing photograph without proof (probable or
    // contested matches) are not registered: Synchronize Folder settles
    // them (they are listed meanwhile, as every file of the folder).
    let mut duplicates = Vec::new();
    match follow_verified_moves(lib, &new) {
        Ok(taken) => {
            new.retain(|photo| !taken.moved.contains(photo));
            if lib.manifest.mode == rawtonic_catalog::Mode::Catalog {
                new.retain(|photo| match taken.copies.get(photo) {
                    Some(of) => {
                        duplicates.push(SkippedDuplicate {
                            path: photo.clone(),
                            of: of.clone(),
                        });
                        false
                    }
                    None => true,
                });
            }
        }
        Err(e) => log::warn!("Renamed photographs not followed: {e:#}"),
    }
    if lib.manifest.mode == rawtonic_catalog::Mode::Catalog {
        duplicates.extend(copies_among(&mut new));
    }
    if new.is_empty() {
        return Ok(duplicates);
    }
    let _batch = lib.import_batch(rawtonic_catalog::ImportKind::Add);
    loop {
        // A relink above may already have taken some of them.
        let report = lib.add_files(&new)?;
        for (path, error) in &report.failed {
            log::warn!("{} not added to the session: {error}", path.display());
        }
        // A copy is a duplicate only of a photograph that was added: when
        // the file it copies failed (an unreadable sidecar), the copy is
        // judged on its own, among the others left in the same state.
        let failed: HashSet<&Path> = report.failed.iter().map(|(p, _)| p.as_path()).collect();
        let mut again: Vec<PathBuf> = Vec::new();
        duplicates.retain(|d| {
            let retry = failed.contains(d.of.as_path()) && new.contains(&d.of);
            if retry {
                again.push(d.path.clone());
            }
            !retry
        });
        if again.is_empty() {
            return Ok(duplicates);
        }
        duplicates.extend(copies_among(&mut again));
        new = again;
    }
}

/// Files of `new` with the content of an earlier one (name order) are
/// removed from it and returned with that file: copies that arrive together
/// are one photograph, as `add_batch` makes them one. Only files of the
/// same size and sampled fingerprint are hashed.
fn copies_among(new: &mut Vec<PathBuf>) -> Vec<SkippedDuplicate> {
    use std::collections::HashMap;
    new.sort();
    let mut groups: HashMap<(u64, String), Vec<PathBuf>> = HashMap::new();
    for path in new.iter() {
        let key = fs::metadata(path)
            .ok()
            .map(|m| m.len())
            .zip(rawtonic_catalog::fingerprint(path).ok());
        if let Some(key) = key {
            groups.entry(key).or_default().push(path.clone());
        }
    }
    let mut copies = Vec::new();
    for group in groups.into_values().filter(|group| group.len() > 1) {
        let mut firsts: Vec<(String, PathBuf)> = Vec::new();
        for path in group {
            let Ok(hash) = rawtonic_ingest::sha256(&path) else {
                continue;
            };
            match firsts.iter().find(|(known, _)| *known == hash) {
                Some((_, of)) => copies.push(SkippedDuplicate {
                    path,
                    of: of.clone(),
                }),
                None => firsts.push((hash, path)),
            }
        }
    }
    new.retain(|path| !copies.iter().any(|copy| copy.path == *path));
    copies
}

/// A file of the library's folder left out of the catalog because its
/// content equals `of`, a photograph the catalog holds.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SkippedDuplicate {
    path: PathBuf,
    of: PathBuf,
}

/// Event: the opening scan left files out as duplicates
/// ([`DuplicatesReport`]); the activity panel says so once.
pub const DUPLICATES_SKIPPED: &str = "library-duplicates-skipped";

/// What [`report_skipped_duplicates`] tells the webview.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DuplicatesReport {
    /// The files left out, with the photograph each copies (name order).
    files: Vec<DuplicateFile>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct DuplicateFile {
    path: PathBuf,
    of: PathBuf,
}

/// The last report no webview has picked up yet. A library that opens
/// while the window starts (the last one, reopened) emits before the
/// activity panel listens, so the panel asks for what it missed once its
/// listener is there ([`session_missed_duplicates`]).
static UNREAD_DUPLICATES: Mutex<Option<DuplicatesReport>> = Mutex::new(None);

/// The report of the opening scan the panel has not seen, once.
#[tauri::command]
pub async fn session_missed_duplicates() -> Option<DuplicatesReport> {
    crate::state::lock::lock_recover(&UNREAD_DUPLICATES).take()
}

fn report_skipped_duplicates(app: &tauri::AppHandle, duplicates: &[SkippedDuplicate]) {
    use tauri::Emitter;
    if duplicates.is_empty() {
        return;
    }
    log::info!(
        "{} duplicate file(s) of the catalog's folder were not added",
        duplicates.len()
    );
    let mut files: Vec<DuplicateFile> = duplicates
        .iter()
        .map(|d| DuplicateFile {
            path: d.path.clone(),
            of: d.of.clone(),
        })
        .collect();
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let report = DuplicatesReport { files };
    *crate::state::lock::lock_recover(&UNREAD_DUPLICATES) = Some(report.clone());
    let _ = app.emit(DUPLICATES_SKIPPED, report);
}

/// Event: opening merged the rows of files registered twice
/// ([`MergedReport`]); the activity panel says so once.
pub const DUPLICATES_MERGED: &str = "library-duplicates-merged";

/// What [`report_merged_duplicates`] tells the webview.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MergedReport {
    /// The photographs whose rows were merged.
    files: Vec<MergedFile>,
    /// The catalog database as it was before (beside it).
    backup: Option<PathBuf>,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MergedFile {
    path: PathBuf,
    /// The metadata fields taken from the photograph's other record.
    fields: Vec<String>,
}

/// The merge report no webview has picked up yet (as
/// [`UNREAD_DUPLICATES`]: a library reopened at start merges before the
/// activity panel listens).
static UNREAD_MERGED: Mutex<Option<MergedReport>> = Mutex::new(None);

/// The merge report the panel has not seen, once.
#[tauri::command]
pub async fn session_missed_merged_duplicates() -> Option<MergedReport> {
    crate::state::lock::lock_recover(&UNREAD_MERGED).take()
}

/// Says once what the library's repair of files registered twice merged
/// (`Library::merge_duplicate_roots`, when it opened).
fn report_merged_duplicates(app: &tauri::AppHandle, lib: &Library) {
    use tauri::Emitter;
    match lib.take_duplicate_repair() {
        Ok(Some(repair)) if !repair.photos.is_empty() => {
            let report = MergedReport {
                files: repair
                    .photos
                    .into_iter()
                    .map(|p| MergedFile {
                        path: p.path,
                        fields: p
                            .taken
                            .iter()
                            .filter_map(|t| t.split(" <- ").next())
                            .map(str::to_string)
                            .collect(),
                    })
                    .collect(),
                backup: repair.backup,
            };
            *crate::state::lock::lock_recover(&UNREAD_MERGED) = Some(report.clone());
            let _ = app.emit(DUPLICATES_MERGED, report);
        }
        Ok(_) => {}
        Err(e) => log::warn!("Duplicate repair report not read: {e}"),
    }
}

/// What [`follow_verified_moves`] found among the new files.
#[derive(Default)]
struct FollowedFiles {
    /// Places taken or left for the user (moves, probable and contested).
    moved: HashSet<PathBuf>,
    /// Files that are byte-for-byte copies of a photograph still there,
    /// with it.
    copies: std::collections::HashMap<PathBuf, PathBuf>,
}

/// Applies the verified moves among `new` (Synchronize Folder's, for these
/// files only); returns the places taken by them and the places of `new`
/// left for the user (probable and contested moves). Lists no folder and
/// hashes only files with the size and sampled fingerprint of a photograph
/// of the library, so opening a library never reads the whole of it.
fn follow_verified_moves(lib: &Library, new: &[PathBuf]) -> anyhow::Result<FollowedFiles> {
    use rawtonic_catalog::folder_sync::{SyncAction, SyncOptions};
    let never = std::sync::atomic::AtomicBool::new(false);
    let plan = lib.scan_files_sync(
        new,
        &SyncOptions {
            accept: &|path| crate::formats::is_supported_image_file(path),
            cancel: &never,
            progress: &|_| {},
        },
    )?;
    let mut taken: HashSet<PathBuf> = plan
        .probable_moves
        .iter()
        .map(|change| change.to.clone())
        .chain(plan.contested.iter().map(|file| file.path.clone()))
        .collect();
    let actions: Vec<SyncAction> = plan
        .verified_moves
        .iter()
        .filter(|change| new.contains(&change.to))
        .map(SyncAction::from)
        .collect();
    if !actions.is_empty() {
        let applied = lib.apply_folder_sync(&actions)?;
        let _turn = write_turn();
        after_relink(lib, &applied.relinked());
        taken.extend(applied.moved.into_iter().map(|(_, to)| to));
    }
    let copies = plan
        .copies
        .iter()
        .filter_map(|file| Some((file.path.clone(), file.copy_of.first()?.clone())))
        .collect();
    Ok(FollowedFiles {
        moved: taken,
        copies,
    })
}

/// Registers the folders the session at `dir` keeps outside it (none for a
/// catalog), so its photographs there are its own (G38).
pub(crate) fn register_outside_folders(dir: &Path) {
    crate::photo_library::set_outside_folders(
        dir,
        rawtonic_catalog::session_folders::outside_folders_of(dir)
            .into_iter()
            .map(|folder| folder.canonical().unwrap_or(folder))
            .collect(),
    );
}

fn remember(app: &tauri::AppHandle, dir: &Path) -> Result<(), String> {
    let previous = active()
        .lock()
        .map_err(|e| e.to_string())?
        .replace(dir.into());
    if let Some(previous) = previous.filter(|p| p != dir) {
        crate::photo_library::set_outside_folders(&previous, Vec::new());
    }
    register_outside_folders(dir);
    let cache = app.path().app_config_dir().map_err(|e| e.to_string())?;
    fs::create_dir_all(&cache).map_err(|e| e.to_string())?;
    rawtonic_fs::atomic_write(
        &cache.join("last-library.json"),
        serde_json::to_vec(&dir).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())
}
/// Runs `f` holding the ingest gate (a session moving): no ingest, library
/// copy or other session move starts meanwhile; `busy` when one runs.
pub(crate) fn holding_import_gate<T, E: From<String>>(
    busy: &str,
    f: impl FnOnce() -> Result<T, E>,
) -> Result<T, E> {
    if IMPORT_RUNNING.swap(true, Ordering::AcqRel) {
        return Err(busy.to_string().into());
    }
    struct Release;
    impl Drop for Release {
        fn drop(&mut self) {
            IMPORT_RUNNING.store(false, Ordering::Release);
        }
    }
    let _release = Release;
    f()
}

/// The session folder `from` is at `to` now (moved, or its move undone or
/// redone). When it is the open library it is remembered at its new place
/// (the next start opens it there); returns whether it was.
pub(crate) fn session_moved(
    app: &tauri::AppHandle,
    from: &Path,
    to: &Path,
) -> Result<bool, String> {
    if active_library_directory().as_deref() != Some(from) {
        return Ok(false);
    }
    remember(app, to)?;
    Ok(true)
}
#[tauri::command]
pub async fn session_create(
    directory: String,
    name: String,
    catalog: bool,
    app: tauri::AppHandle,
) -> Result<Summary, String> {
    if IMPORT_RUNNING.load(Ordering::Acquire) {
        return Err("Wait for ingest to finish before creating a library".into());
    }
    tauri::async_runtime::spawn_blocking(move || {
        let lib = Library::create(
            Path::new(&directory),
            &name,
            if catalog {
                Mode::Catalog
            } else {
                Mode::Session
            },
        )
        .map_err(|e| e.to_string())?;
        remember(&app, &lib.directory)?;
        lib.summary().map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}
fn open_workspace_library(directory: &Path) -> Result<Library, String> {
    let lib = Library::open(directory).map_err(|e| e.to_string())?;
    // Smart Albums and filters can read suggestions before the culling
    // panel loads, including with the content pass paused.
    lib.forget_other_cull_scores(
        crate::content_search::MODEL_ID,
        &crate::culling::prompt_set_id(),
    )
    .map_err(|e| e.on_library_drive(directory).to_string())?;
    Ok(lib)
}

#[tauri::command]
pub async fn session_open(directory: String, app: tauri::AppHandle) -> Result<Summary, String> {
    if IMPORT_RUNNING.load(Ordering::Acquire) {
        return Err("Wait for ingest to finish before opening another library".into());
    }
    tauri::async_runtime::spawn_blocking(move || {
        #[cfg(feature = "performance-profiling")]
        let _open_stage = crate::performance::PerformanceStage::new("session_open");
        // A session lives with its photographs (Capture One): on a drive that
        // is not connected it cannot open; say so rather than a file error.
        if !Path::new(&directory).exists() {
            return Err(format!(
                "{directory} is not available. Its drive may be disconnected: connect it and open the library again."
            ));
        }
        let lib = {
            #[cfg(feature = "performance-profiling")]
            let _stage = crate::performance::PerformanceStage::new("session_db_open");
            open_workspace_library(Path::new(&directory))?
        };
        report_merged_duplicates(&app, &lib);
        // Previews a catalog brought from another computer (G39).
        crate::preview_proxy::adopt_carried(&lib.directory);
        {
            #[cfg(feature = "performance-profiling")]
            let _stage = crate::performance::PerformanceStage::new("session_index");
            let duplicates = index_folder(&lib).map_err(|e| {
                rawtonic_catalog::CatalogError::from(e).on_library_drive(&lib.directory).to_string()
            })?;
            report_skipped_duplicates(&app, &duplicates);
        }
        {
            #[cfg(feature = "performance-profiling")]
            let _stage = crate::performance::PerformanceStage::new("session_verify");
            let _turn = write_turn();
            check_files(&lib).map_err(|e| {
                rawtonic_catalog::CatalogError::from(e).on_library_drive(&lib.directory).to_string()
            })?;
        }
        {
            #[cfg(feature = "performance-profiling")]
            let _stage = crate::performance::PerformanceStage::new("session_remember");
            remember(&app, &lib.directory)?;
        }
        crate::folder_sync::start_checksum_pass(lib.directory.clone());
        crate::folder_sync::start_leftover_sweep(app.clone(), lib.directory.clone());
        crate::library_search::start_facts_pass(lib.directory.clone());
        #[cfg(feature = "performance-profiling")]
        let _stage = crate::performance::PerformanceStage::new("session_summary");
        lib.summary().map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}
#[tauri::command]
pub async fn session_last(app: tauri::AppHandle) -> Result<Option<Summary>, String> {
    let path = app
        .path()
        .app_config_dir()
        .map_err(|e| e.to_string())?
        .join("last-library.json");
    if !path.exists() {
        return Ok(None);
    }
    let dir: PathBuf = serde_json::from_slice(&fs::read(path).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    session_open(dir.to_string_lossy().into_owned(), app)
        .await
        .map(Some)
}
/// The remembered session folder, without opening it (for messages while it opens).
pub fn session_last_directory_blocking(app: tauri::AppHandle) -> Result<Option<PathBuf>, String> {
    let path = app
        .path()
        .app_config_dir()
        .map_err(|e| e.to_string())?
        .join("last-library.json");
    if !path.exists() {
        return Ok(None);
    }
    serde_json::from_slice(&fs::read(path).map_err(|e| e.to_string())?)
        .map(Some)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn session_last_directory(app: tauri::AppHandle) -> Result<Option<PathBuf>, String> {
    tauri::async_runtime::spawn_blocking(move || session_last_directory_blocking(app))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn session_summary(directory: String) -> Result<Summary, String> {
    tauri::async_runtime::spawn_blocking(move || {
        Library::open(Path::new(&directory))
            .and_then(|l| l.summary())
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}
/// The photographs whose XMP sidecar lags behind the library (the session
/// bar's count), for showing them in the grid.
#[tauri::command]
pub async fn session_pending_xmp(directory: String) -> Result<Vec<PathBuf>, String> {
    with_library(directory, false, |lib| {
        lib.pending_xmp_paths().map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}
/// Writes those sidecars again (the session bar's "Try again", all of
/// them; the write at library open, `paths` part by part); only XMP
/// sidecars are written, a sidecar changed elsewhere is never replaced.
#[tauri::command]
pub async fn session_write_pending_xmp(
    directory: String,
    paths: Option<Vec<PathBuf>>,
) -> Result<rawtonic_catalog::XmpRetry, String> {
    with_library(directory, true, move |lib| {
        lib.write_pending_xmp_of(paths.as_deref())
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}
/// One photograph found for the import dialog (`session_ingest_scan`).
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IngestCandidate {
    pub path: PathBuf,
    pub size: u64,
    /// The library already holds a file with this content (same size and
    /// content fingerprint); the import would skip it as a duplicate.
    pub duplicate: bool,
    /// Confirmed library copy; resolved only on explicit request.
    pub duplicate_path: Option<PathBuf>,
    /// On a memory card or on a drive (decides copy or add for a catalog).
    pub medium: rawtonic_ingest::batch::Medium,
    /// Whether `formats::is_raw_file` considers this file a RAW (including
    /// TIFF-based RAWs detected by content).
    pub is_raw: bool,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IngestScan {
    pub files: Vec<IngestCandidate>,
    /// More photographs were there than the dialog lists (`SCAN_LIMIT`).
    pub truncated: bool,
    /// Capture-time generation of this scan (`CAPTURE_GRID`).
    pub generation: u64,
}

/// The most photographs one import dialog lists (a drop of a whole drive
/// stops here rather than walking it for minutes).
const SCAN_LIMIT: usize = 20_000;

/// A small shared pool for the scan's latency-bound header reads. Keeping
/// these off the global pool leaves the editor's workers available.
fn ingest_scan_pool() -> Option<&'static rayon::ThreadPool> {
    static POOL: OnceLock<Option<rayon::ThreadPool>> = OnceLock::new();
    POOL.get_or_init(|| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(2)
            .thread_name(|index| format!("ingest-scan-{index}"))
            .start_handler(|_| {
                crate::export_processing::below_editor_priority();
                #[cfg(target_os = "macos")]
                // SAFETY: changes only this worker's scheduling class.
                unsafe {
                    libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_UTILITY, 0);
                }
            })
            .build()
            .inspect_err(|error| log::warn!("Import scan pool unavailable: {error}"))
            .ok()
    })
    .as_ref()
}

/// The photographs in what was chosen or dropped for an import: files as
/// they are, folders opened up recursively, only the formats the library
/// shows (`formats::is_supported_image_file`, as the file dialog's filter),
/// each with its size and whether the library at `directory` already holds
/// it. Reads only.
#[tauri::command]
pub async fn session_ingest_scan(
    directory: Option<String>,
    paths: Vec<String>,
    resolve_duplicates: Option<bool>,
) -> Result<IngestScan, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let paths: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
        let (files, truncated) = rawtonic_ingest::batch::expand_sources(
            &paths,
            |path| crate::formats::is_supported_image_file(path),
            SCAN_LIMIT,
        );
        let library = directory
            .as_ref()
            .map(|path| Library::open(Path::new(path)))
            .transpose()
            .map_err(|e| e.to_string())?;
        let duplicates = library
            .as_ref()
            .map(|lib| rawtonic_ingest::batch::known_in_library(lib, &files))
            .transpose()
            .map_err(|e| e.to_string())?
            .unwrap_or_else(|| vec![false; files.len()]);
        let mut files: Vec<_> = files
            .into_iter()
            .zip(duplicates)
            .map(|(path, duplicate)| {
                let duplicate_path = if duplicate && resolve_duplicates == Some(true) {
                    rawtonic_ingest::sha256(&path).ok().and_then(|hash| {
                        library
                            .as_ref()?
                            .content_candidates(&path)
                            .ok()?
                            .into_iter()
                            .find(|candidate| {
                                rawtonic_ingest::sha256(candidate).is_ok_and(|other| other == hash)
                            })
                    })
                } else {
                    None
                };
                IngestCandidate {
                    duplicate_path,
                    size: fs::metadata(&path).map(|m| m.len()).unwrap_or(0),
                    medium: rawtonic_ingest::batch::source_medium(&path),
                    is_raw: false,
                    path,
                    duplicate,
                }
            })
            .collect();
        // Update in place so the walk's order and duplicate matches stay
        // intact. Catalog work stays on its original blocking thread.
        let sniff = |file: &mut IngestCandidate| {
            file.is_raw = crate::formats::is_raw_file(&file.path);
        };
        if files.len() > 1
            && let Some(pool) = ingest_scan_pool()
        {
            pool.install(|| files.par_iter_mut().for_each(sniff));
        } else {
            files.iter_mut().for_each(sniff);
        }
        // Bump only after the scan succeeds so a failing scan (e.g. offline
        // catalog) does not make the still-open grid's generation stale.
        let generation = if resolve_duplicates != Some(true) {
            CAPTURE_GRID.fetch_add(1, Ordering::AcqRel) + 1
        } else {
            CAPTURE_GRID.load(Ordering::Acquire)
        };
        Ok(IngestScan {
            files,
            truncated,
            generation,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// What Folders › "Add Folder…" would register of `folder` (with its
/// subfolders when `subfolders`) in the catalog at `directory`, where the
/// files are (`ingest::folder_add::plan_folder_add`): the files go to
/// `session_ingest` with mode `add`, the one registration path. Reads only.
#[tauri::command]
pub async fn catalog_add_folder_scan(
    directory: String,
    folder: String,
    subfolders: bool,
) -> Result<rawtonic_ingest::folder_add::FolderPlan, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let lib = Library::open(Path::new(&directory)).map_err(|e| e.to_string())?;
        rawtonic_ingest::folder_add::plan_folder_add(
            &lib,
            Path::new(&folder),
            subfolders,
            |path| crate::formats::is_supported_image_file(path),
            pair_raw(None),
            SCAN_LIMIT,
        )
        .map_err(|e| format!("{e:#}"))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// A small JPEG preview of a photograph to import (the import dialog's
/// grid), from its embedded camera preview; empty when there is none quickly.
#[tauri::command]
pub async fn session_ingest_thumbnail(path: String) -> Result<tauri::ipc::Response, String> {
    tauri::async_runtime::spawn_blocking(move || {
        tauri::ipc::Response::new(
            crate::file_management::source_preview_jpeg(Path::new(&path), 320).unwrap_or_default(),
        )
    })
    .await
    .map_err(|e| e.to_string())
}

/// The import dialog's large view of a photograph to import: its largest
/// embedded camera JPEG (or the file itself for a JPEG), else its largest
/// preview scaled to `max_size`; empty when there is none. Read-only.
#[tauri::command]
pub async fn session_ingest_preview(
    path: String,
    max_size: Option<u32>,
) -> Result<tauri::ipc::Response, String> {
    let max_size = max_size.unwrap_or(2560).clamp(640, 8192);
    tauri::async_runtime::spawn_blocking(move || {
        tauri::ipc::Response::new(
            crate::file_management::source_loupe_jpeg(Path::new(&path), max_size)
                .unwrap_or_default(),
        )
    })
    .await
    .map_err(|e| e.to_string())
}

/// A photograph to import at its full size, for the import dialog's 100 %
/// view: JPEG bytes from the camera's embedded JPEG when it is full size,
/// else from the RAW decoded at full size (`source_full_size_jpeg`). Empty
/// when the file could not be read. Read-only.
#[tauri::command]
pub async fn session_ingest_full_preview(
    path: String,
    app: tauri::AppHandle,
) -> Result<tauri::ipc::Response, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let started = std::time::Instant::now();
        let regions = crate::ingest_zoom::regions();
        // The view's region first when one is wanted (`session_ingest_full_region`).
        let first = |size: (u32, u32), region: &crate::export_processing::RenderRegion<'_>| {
            regions.serve(&path, size, |rect| {
                let jpeg = region(rect)
                    .map_err(|e| log::warn!("Import 100 % region of {path}: {e}"))
                    .ok()
                    .and_then(|image| crate::file_management::encode_full_size(&image));
                log::info!(
                    "Import 100 % region of {path} ({} × {}) after {} ms",
                    rect[2],
                    rect[3],
                    started.elapsed().as_millis()
                );
                jpeg
            });
        };
        let render = |bytes: &[u8]| {
            crate::export_processing::render_unedited_full_size(&app, &path, bytes, &first)
                .map_err(|e| log::warn!("Import 100 % view of {path}: {e}"))
                .ok()
        };
        let full = crate::file_management::source_full_size_jpeg(Path::new(&path), &render);
        regions.finish(&path);
        if let Some((_, source)) = &full {
            log::info!(
                "Import 100 % view from {source:?} in {} ms",
                started.elapsed().as_millis()
            );
        }
        tauri::ipc::Response::new(full.map(|(bytes, _)| bytes).unwrap_or_default())
    })
    .await
    .map_err(|e| e.to_string())
}

/// The size of a RAW's 100 % view in the import dialog
/// (`session_ingest_full_preview`), read from its header: the large view
/// enlarges its preview to it until those pixels arrive. None for other
/// files and unreadable ones. Read-only.
#[tauri::command]
pub async fn session_ingest_full_size(path: String) -> Result<Option<(u32, u32)>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let started = std::time::Instant::now();
        let size =
            crate::file_management::source_full_size_dimensions(Path::new(&path), &|bytes| {
                crate::export_processing::unedited_size(&path, bytes)
            });
        log::info!(
            "Import 100 % size of {path}: {size:?} in {} ms",
            started.elapsed().as_millis()
        );
        size
    })
    .await
    .map_err(|e| e.to_string())
}

/// The part of a RAW's 100 % view the import dialog's large view shows (a
/// view of `view_width` × `view_height` image pixels centred at `focus_x`,
/// `focus_y`, shares of the photograph), rendered by its running full-size
/// render (`session_ingest_full_preview`) before the rest: six u32 (full
/// width and height, the region's x, y, width, height), then its JPEG.
/// Empty when that render does not make one (rendered whole first, not a
/// render, or replaced by a newer wish or `session_ingest_full_region_cancel`).
#[tauri::command]
pub async fn session_ingest_full_region(
    path: String,
    focus_x: f64,
    focus_y: f64,
    view_width: u32,
    view_height: u32,
) -> Result<tauri::ipc::Response, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let view = crate::ingest_zoom::regions().wait(
            &path,
            (focus_x, focus_y),
            (view_width, view_height),
        );
        tauri::ipc::Response::new(view.map(|view| view.to_bytes()).unwrap_or_default())
    })
    .await
    .map_err(|e| e.to_string())
}

/// Drops the large view's wish for a region of `path`
/// (`session_ingest_full_region`).
#[tauri::command]
pub fn session_ingest_full_region_cancel(path: String) {
    crate::ingest_zoom::regions().cancel(&path);
}

/// ISO, shutter speed, aperture and focal length of a photograph to import,
/// for the import dialog's large view. Read-only.
#[tauri::command]
pub async fn session_ingest_capture_info(
    path: String,
) -> Result<crate::file_management::SourceCaptureInfo, String> {
    tauri::async_runtime::spawn_blocking(move || {
        crate::file_management::source_capture_info(Path::new(&path))
    })
    .await
    .map_err(|e| e.to_string())
}

/// When each of `paths` was taken, in the same order, for the import grid's
/// sort and day groups: the EXIF capture time from the start of the file, else
/// the file's modification time (marked in `dateSource`); null for a file that
/// cannot be read. The grid asks in small batches in the background, so the
/// scan itself never waits for it. A batch stops between files once an import
/// begins or the card is ejected (`stop_capture_reads`), so a read never
/// keeps the card busy; paths after the stop are `null`. Read-only.
#[tauri::command]
pub async fn session_ingest_capture_times(
    paths: Vec<String>,
    generation: u64,
) -> Result<Vec<Option<rawtonic_ingest::capture::CaptureStamp>>, String> {
    if generation < CAPTURE_GRID.load(Ordering::Acquire) {
        return Err("stale".into());
    }
    if capture_read_stopped(generation) {
        return Ok(vec![None; paths.len()]);
    }
    let stamps = tauri::async_runtime::spawn_blocking(move || {
        let paths: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
        // Registered before the stop signal is looked at, so an eject that
        // stops the reads and then waits never misses this one.
        let _running = CAPTURE_READS.enter();
        rawtonic_ingest::capture::capture_stamps(&paths, || capture_read_stopped(generation))
    })
    .await
    .map_err(|e| e.to_string())?;
    if generation < CAPTURE_GRID.load(Ordering::Acquire) {
        return Err("stale".into());
    }
    Ok(stamps)
}

/// The name the ingest would give `source` with `template` (counter
/// `sequence`, first `sequence_start`) in a library named `job`, filled from
/// its EXIF and card sidecar, and where its capture date came from: the
/// import dialog's preview. Reads the file's header and sidecar, and, to
/// tell a RAW from a raster file for the pairing below, as much of the
/// files of its name as the import's own RAW test reads (a TIFF's
/// directories); no decode.
/// `same_name` are the chosen files that share `source`'s folder and name
/// (letter case aside): when the import brings `source` in as the companion
/// of a RAW among them, the example is made from that RAW, as the import
/// names the photograph (`example_photo`).
#[tauri::command]
pub async fn session_naming_preview(
    source: String,
    template: String,
    job: String,
    sequence: Option<u64>,
    sequence_start: Option<u64>,
    same_name: Option<Vec<String>>,
    separate_jpeg: Option<bool>,
) -> Result<rawtonic_ingest::NamePreview, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let start = sequence_start.unwrap_or(1);
        let source = example_photo(
            Path::new(&source),
            &same_name.unwrap_or_default(),
            pair_raw(separate_jpeg),
        );
        rawtonic_ingest::preview_name(&job, &source, &template, sequence.unwrap_or(start), start)
            .map_err(|e| format!("{e:#}"))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// The file the import names the photograph `source` belongs to after: the
/// RAW when `source` comes in as that RAW's companion (the import's own
/// pairing, `batch::pair_sources`, over the chosen files of its name), else
/// `source`.
fn example_photo(
    source: &Path,
    same_name: &[String],
    is_raw: Option<fn(&Path) -> bool>,
) -> PathBuf {
    let mut files: Vec<PathBuf> = same_name.iter().map(PathBuf::from).collect();
    if !files.iter().any(|file| file == source) {
        files.insert(0, source.to_path_buf());
    }
    rawtonic_ingest::batch::pair_sources(&files, is_raw)
        .into_iter()
        .find(|group| group.photo == source || group.companion.as_deref() == Some(source))
        .map_or_else(|| source.to_path_buf(), |group| group.photo)
}

/// What `session-ingest-imported` reports for each photograph of an ingest,
/// in order, as soon as it is in the library.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IngestedFile {
    pub index: usize,
    pub total: usize,
    pub source: PathBuf,
    /// The copy in the library (for a skipped duplicate: the photograph the
    /// library already holds).
    pub destination: Option<PathBuf>,
    pub asset_id: Option<String>,
    pub skipped: bool,
    pub error: Option<String>,
}

impl IngestedFile {
    fn new(done: &rawtonic_ingest::batch::FileDone<'_>) -> Self {
        Self {
            index: done.index,
            total: done.total,
            source: done.result.source.clone(),
            destination: done.result.destination.clone(),
            asset_id: done.result.asset_id.clone(),
            skipped: done.result.skipped,
            error: done.result.error.clone(),
        }
    }
}

/// The RAW test an ingest pairs RAW+JPEG with (`batch::pair_sources`);
/// none when the user imports such JPEGs as photographs of their own.
fn pair_raw(separate_jpeg: Option<bool>) -> Option<fn(&Path) -> bool> {
    fn is_raw(path: &Path) -> bool {
        crate::formats::is_raw_file(path)
    }
    (!separate_jpeg.unwrap_or(false)).then_some(is_raw as fn(&Path) -> bool)
}

/// How an ingest brings photographs in.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum IngestMode {
    /// Verified copies into the library (sessions always).
    #[default]
    Copy,
    /// A catalog registers them where they are (never from a card).
    Add,
}

/// Copies `sources` into the library (its capture folder, or `folder` of
/// it), verified, one after the other; with `mode` `add` a catalog
/// registers them where they are instead (`ingest::batch::add_batch`). Each photograph is announced with
/// `session-ingest-imported` as soon as it is in the library, so the grid
/// shows it while the rest copy; `session-ingest-progress` carries the
/// count and speed.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn session_ingest(
    directory: String,
    sources: Vec<String>,
    template: String,
    backup: Option<String>,
    sequence_start: Option<u32>,
    folder: Option<String>,
    mode: Option<IngestMode>,
    separate_jpeg: Option<bool>,
    album: Option<String>,
    metadata: Option<rawtonic_ingest::metadata::ImportMetadata>,
    app: tauri::AppHandle,
) -> Result<Vec<rawtonic_ingest::ImportResult>, String> {
    if IMPORT_RUNNING.swap(true, Ordering::AcqRel) {
        return Err("An ingest is already running".into());
    }
    // The import reads the card now; the grid's capture-time read must stop
    // between files, so eject (below) never finds the card busy.
    stop_capture_reads();
    // The cancel flag is cleared when a run ends, not when it starts: a
    // Cancel pressed while this call was on its way still stops it.
    let library = PathBuf::from(&directory);
    let result = tauri::async_runtime::spawn_blocking(move || {
        #[cfg(target_os = "macos")]
        let _activity = matches!(mode.unwrap_or_default(), IngestMode::Copy)
            .then(crate::photo_activity::PhotoActivity::import);
        let lib = Library::open(Path::new(&directory)).map_err(|e| e.to_string())?;
        let sources: Vec<PathBuf> = sources.into_iter().map(PathBuf::from).collect();
        // The folder list's top-level folders: below them a catalog's
        // photographs may be copied too (`ingest::destination_folder`).
        let roots: Vec<PathBuf> = crate::state::settings::try_current(&app)
            .map(|settings| settings.root_folders.iter().map(PathBuf::from).collect())
            .unwrap_or_default();
        let options = rawtonic_ingest::batch::BatchOptions {
            template: &template,
            sequence_start: u64::from(sequence_start.unwrap_or(1)),
            backup: backup.as_deref().map(Path::new),
            folder: folder.as_deref().map(Path::new),
            roots: &roots,
            pair_raw: pair_raw(separate_jpeg),
            album: album.as_deref(),
            metadata: metadata.as_ref(),
        };
        let report = ingest_reporter(&app);
        match mode.unwrap_or_default() {
            IngestMode::Copy => rawtonic_ingest::batch::import_batch_in_turn(
                &lib,
                &sources,
                &options,
                &CANCEL_IMPORT,
                &ingest_turn,
                report,
            ),
            IngestMode::Add => rawtonic_ingest::batch::add_batch_with_metadata(
                &lib,
                &sources,
                pair_raw(separate_jpeg),
                rawtonic_ingest::batch::source_medium,
                &CANCEL_IMPORT,
                metadata.as_ref(),
                report,
            ),
        }
        .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string());
    CANCEL_IMPORT.store(false, Ordering::Release);
    IMPORT_RUNNING.store(false, Ordering::Release);
    // Photographs added where they are get their content hashes later.
    if matches!(mode, Some(IngestMode::Add)) {
        crate::library_search::start_facts_pass(library.clone());
        crate::folder_sync::start_checksum_pass(library);
    }
    result?
}
/// The turn an import preset changes a photograph's metadata in: the one
/// of the app's rating, label, keyword and text edits
/// (`library_search::metadata_turn`).
fn ingest_turn() -> Box<dyn std::any::Any> {
    Box::new(crate::library_search::metadata_turn())
}

/// Announces each photograph of an ingest (`session-ingest-imported`) and
/// the count and speed (`session-ingest-progress`).
fn ingest_reporter(app: &tauri::AppHandle) -> impl FnMut(rawtonic_ingest::batch::FileDone<'_>) {
    let started = std::time::Instant::now();
    move |done| {
        let _ = app.emit("session-ingest-imported", IngestedFile::new(&done));
        let _ = app.emit(
            "session-ingest-progress",
            serde_json::json!({
                "current": done.index + 1,
                "total": done.total,
                "bytes": done.bytes,
                "mbps": done.bytes as f64
                    / 1_000_000.0
                    / started.elapsed().as_secs_f64().max(0.001),
            }),
        );
    }
}

/// The ingests a quit, crash or card taken out left unfinished in the
/// library at `directory` (`ingest::queue`), with how many photographs each
/// has left and how many of those are there now; jobs cut off after their
/// last photograph are marked done first. None while an ingest runs (it
/// may be one of them).
#[tauri::command]
pub async fn session_ingest_jobs(
    directory: String,
) -> Result<Vec<rawtonic_ingest::queue::JobSummary>, String> {
    if IMPORT_RUNNING.load(Ordering::Acquire) {
        return Ok(Vec::new());
    }
    tauri::async_runtime::spawn_blocking(move || {
        let lib = Library::open(Path::new(&directory)).map_err(|e| e.to_string())?;
        lib.settle_ingest_jobs().map_err(|e| e.to_string())?;
        lib.unfinished_ingest_jobs()
            .map(|jobs| {
                jobs.iter()
                    .map(rawtonic_ingest::queue::JobSummary::of)
                    .collect()
            })
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Finishes the unfinished ingests of the library at `directory` whose
/// photographs are there now, as `session_ingest` copies (same events, same
/// cancel); photographs whose card or drive is missing stay for later.
#[tauri::command]
pub async fn session_ingest_resume(
    directory: String,
    app: tauri::AppHandle,
) -> Result<Vec<rawtonic_ingest::ImportResult>, String> {
    if IMPORT_RUNNING.swap(true, Ordering::AcqRel) {
        return Err("An ingest is already running".into());
    }
    // The card is being read again; the grid's capture-time read stops between files.
    stop_capture_reads();
    let result = tauri::async_runtime::spawn_blocking(move || {
        #[cfg(target_os = "macos")]
        let _activity = crate::photo_activity::PhotoActivity::import();
        let lib = Library::open(Path::new(&directory)).map_err(|e| e.to_string())?;
        // No ingest runs: jobs cut off after their last photograph are done.
        lib.settle_ingest_jobs().map_err(|e| e.to_string())?;
        let mut results = Vec::new();
        for job in lib.unfinished_ingest_jobs().map_err(|e| e.to_string())? {
            if CANCEL_IMPORT.load(Ordering::Acquire) {
                break;
            }
            if rawtonic_ingest::queue::JobSummary::of(&job).available == 0 {
                continue;
            }
            let done = rawtonic_ingest::queue::run_job_in_turn(
                &lib,
                &job.id,
                &CANCEL_IMPORT,
                &ingest_turn,
                ingest_reporter(&app),
            )
            .map_err(|e| e.to_string())?;
            results.extend(done);
        }
        Ok(results)
    })
    .await
    .map_err(|e| e.to_string());
    CANCEL_IMPORT.store(false, Ordering::Release);
    IMPORT_RUNNING.store(false, Ordering::Release);
    result?
}

/// Gives up the unfinished ingest `id` of the library at `directory` (its
/// card is gone for good): it is not resumed, and copies it made but did
/// not record become photographs of their own when the folder is read.
#[tauri::command]
pub async fn session_ingest_forget(directory: String, id: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let lib = Library::open(Path::new(&directory)).map_err(|e| e.to_string())?;
        lib.set_ingest_job_state(&id, rawtonic_catalog::ingest_jobs::JobState::Cancelled)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn session_cancel_ingest() {
    CANCEL_IMPORT.store(true, Ordering::Release);
}

#[tauri::command]
pub async fn session_flags(
    directory: String,
) -> Result<std::collections::HashMap<PathBuf, i8>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        Library::open(Path::new(&directory))
            .and_then(|lib| lib.flags())
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn session_set_flag(
    directory: String,
    paths: Vec<String>,
    flag: i8,
) -> Result<Vec<crate::file_management::CullingChange>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        write_flag_values(
            &directory,
            paths.into_iter().map(|path| (path, flag)).collect(),
        )
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Whether the open library holds every photograph `paths` names (a virtual
/// copy counts as its photograph): the library keeps picks and rejects, so the
/// flag bar offers them only where this says yes (B6USEW12: for a photograph
/// opened from a file it offered them and every click only raised "not
/// registered in the open library"). Answers on the first path it does not
/// hold, so a large selection costs no more than one query.
#[tauri::command]
pub async fn session_has_assets(directory: String, paths: Vec<String>) -> Result<bool, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let lib = Library::open(Path::new(&directory)).map_err(|e| e.to_string())?;
        for path in paths {
            let source = crate::file_management::parse_virtual_path(&path).0;
            if lib.asset_at(&source).map_err(|e| e.to_string())?.is_none() {
                return Ok(false);
            }
        }
        Ok(true)
    })
    .await
    .map_err(|e| e.to_string())?
}

pub(crate) fn write_flag_values(
    directory: &str,
    values: Vec<(String, i8)>,
) -> Result<Vec<crate::file_management::CullingChange>, String> {
    use crate::file_management::{CullingChange, CullingValue};
    use rawtonic_metadata::photo_ref::PhotoRef;
    // A virtual copy's flag is its own (as in Lightroom): a copy a listing
    // has not recorded yet is recorded from its sidecar first.
    let unrecorded: Vec<(PathBuf, String, PathBuf)> = values
        .iter()
        .filter_map(|(path, _)| {
            let reference = PhotoRef::parse(path);
            let copy = reference.copy_id()?.to_string();
            let sidecar = reference.sidecar_path();
            Some((reference.source_path().to_path_buf(), copy, sidecar))
        })
        .collect();
    adopt_virtual_copies(&unrecorded);
    let _lock = WRITE_LOCK.lock().map_err(|e| e.to_string())?;
    let lib = Library::open(Path::new(directory)).map_err(|e| e.to_string())?;
    // One value per photograph or copy, including when one is named twice.
    let mut items = std::collections::BTreeMap::new();
    for (path, flag) in values {
        let reference = PhotoRef::parse(&path);
        let asset = lib
            .asset_at(reference.source_path())
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "This photograph is not registered in the open library".to_string())?;
        let copy = reference.copy_id().map(str::to_string);
        items.insert((asset.id, copy), (asset.path, flag));
    }
    let values: Vec<_> = items
        .iter()
        .map(|((id, copy), (_, flag))| (id.clone(), copy.clone(), *flag))
        .collect();
    let before = lib
        .set_item_flags(&values)
        .map_err(|e| e.on_library_drive(&lib.directory).to_string())?;
    let mut receipts = Vec::new();
    for (id, copy, flag) in before {
        let (path, after) = &items[&(id.clone(), copy.clone())];
        // A copy has no XMP of its own; the photograph's flag goes to its XMP.
        if copy.is_none()
            && let Err(error) = lib.sync_xmp(&id)
        {
            log::warn!("Flag saved; XMP pending: {error}");
        }
        receipts.push(CullingChange {
            path: PhotoRef::of_path(path, copy.as_deref()).format(),
            asset_id: Some(id),
            directory: Some(lib.directory.to_string_lossy().into_owned()),
            before: CullingValue::Flag(flag),
            after: CullingValue::Flag(*after),
        });
    }
    Ok(receipts)
}

/// Descriptive metadata of one photograph (IPTC core as Capture One's and
/// Lightroom's Metadata tools show it), stored in SQLite and the XMP sidecar.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextMetadata {
    pub title: String,
    pub description: String,
    pub creator: String,
    pub copyright: String,
    /// IPTC Core and Extension fields by key (`rawtonic_metadata::IPTC_FIELDS`), flat.
    #[serde(flatten)]
    pub iptc: std::collections::BTreeMap<String, String>,
}

/// Fields to change; absent fields keep each photograph's own value.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextMetadataUpdate {
    pub title: Option<String>,
    pub description: Option<String>,
    pub creator: Option<String>,
    pub copyright: Option<String>,
    /// IPTC fields to set (an empty value clears it in the session).
    #[serde(flatten)]
    pub iptc: std::collections::BTreeMap<String, String>,
}

/// The asset id of every path; the whole selection must be registered.
fn registered_assets(lib: &Library, paths: &[String]) -> Result<Vec<(String, String)>, String> {
    paths
        .iter()
        .map(|path| {
            let source = crate::file_management::parse_virtual_path(path).0;
            let asset = lib
                .asset_at(&source)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| {
                    "This photograph is not registered in the open library".to_string()
                })?;
            Ok((path.clone(), asset.id))
        })
        .collect()
}

impl From<rawtonic_metadata::Metadata> for TextMetadata {
    fn from(meta: rawtonic_metadata::Metadata) -> Self {
        Self {
            title: meta.title,
            description: meta.description,
            creator: meta.creator,
            copyright: meta.copyright,
            iptc: meta.iptc,
        }
    }
}

/// Title, description, creator and copyright per registered path (tests read
/// back what `write_text_metadata` stored).
#[cfg(test)]
fn read_text_metadata(
    lib: &Library,
    paths: Vec<String>,
) -> Result<HashMap<String, TextMetadata>, String> {
    let mut result = HashMap::new();
    for path in paths {
        let source = crate::file_management::parse_virtual_path(&path).0;
        let Some(asset) = lib.asset_at(&source).map_err(|e| e.to_string())? else {
            continue;
        };
        let meta = lib.metadata(&asset.id).map_err(|e| e.to_string())?;
        result.insert(path, meta.into());
    }
    Ok(result)
}

fn write_text_metadata(
    lib: &Library,
    paths: Vec<String>,
    update: &TextMetadataUpdate,
) -> Result<HashMap<String, TextMetadata>, String> {
    let assets = registered_assets(lib, &paths)?;
    let mut changed = HashMap::new();
    for (_, id) in &assets {
        if changed.contains_key(id) {
            continue;
        }
        // An edit only in its editor sidecar is the library's first, with
        // the rating, label and keywords the photograph shows.
        lib.adopt_editor_sidecar(id).map_err(|e| e.to_string())?;
        let mut meta = lib.metadata(id).map_err(|e| e.to_string())?;
        for (field, value) in [
            (&mut meta.title, &update.title),
            (&mut meta.description, &update.description),
            (&mut meta.creator, &update.creator),
            (&mut meta.copyright, &update.copyright),
        ] {
            if let Some(value) = value {
                *field = value.trim().to_string();
            }
        }
        for (key, value) in &update.iptc {
            if rawtonic_metadata::iptc_field(key).is_none() {
                return Err(format!("Unknown metadata field {key}"));
            }
            // Retain explicit clears: absence means "keep the sidecar's
            // value" to the preserving XMP writer.
            meta.iptc.insert(key.clone(), value.trim().to_string());
        }
        meta.validate().map_err(|e| e.to_string())?;
        changed.insert(id.clone(), meta);
    }
    for (id, meta) in &changed {
        lib.set_metadata(id, meta).map_err(|e| e.to_string())?;
    }
    for id in changed.keys() {
        if let Err(e) = lib.sync_xmp(id) {
            log::warn!("Metadata saved; XMP pending: {e}");
        }
    }
    Ok(assets
        .into_iter()
        .map(|(path, id)| (path, changed[&id].clone().into()))
        .collect())
}

/// An edit of a photograph's EXIF Artist or Copyright (`update_exif_of`):
/// for a photograph a library manages, the library's creator and copyright
/// take it, so the library stays the one place that says them (G42). Text
/// sets the field; an empty value clears it, also where the library never
/// held the camera's value the EXIF field showed. Nothing for a photograph
/// no library manages (its edit stays an EXIF override).
pub(crate) fn write_exif_rights(
    source: &Path,
    creator: Option<&str>,
    copyright: Option<&str>,
) -> Result<(), String> {
    if creator.is_none() && copyright.is_none() {
        return Ok(());
    }
    let Some(directory) = library_for(source) else {
        return Ok(());
    };
    let _lock = WRITE_LOCK.lock().map_err(|e| e.to_string())?;
    let lib = Library::open(&directory).map_err(|e| e.to_string())?;
    let Some(asset) = lib.asset_at(source).map_err(|e| e.to_string())? else {
        return Ok(());
    };
    lib.adopt_editor_sidecar(&asset.id)
        .map_err(|e| e.to_string())?;
    let mut meta = lib.metadata(&asset.id).map_err(|e| e.to_string())?;
    for (text, cleared, value) in [
        (&mut meta.creator, &mut meta.rights_cleared.creator, creator),
        (
            &mut meta.copyright,
            &mut meta.rights_cleared.copyright,
            copyright,
        ),
    ] {
        if let Some(value) = value {
            *text = value.trim().to_string();
            *cleared = text.is_empty();
        }
    }
    meta.validate().map_err(|e| e.to_string())?;
    lib.set_metadata(&asset.id, &meta)
        .map_err(|e| e.to_string())?;
    if let Err(e) = lib.sync_xmp(&asset.id) {
        log::warn!("Metadata saved; XMP pending: {e}");
    }
    Ok(())
}

/// Title, description, creator and copyright of every photograph in the
/// session, by path; `None` where all four are empty.
#[tauri::command]
pub async fn session_all_text_metadata(
    directory: String,
) -> Result<HashMap<PathBuf, Option<TextMetadata>>, String> {
    with_library(directory, false, |lib| {
        Ok(lib
            .all_metadata()
            .map_err(|e| e.to_string())?
            .into_iter()
            .map(|(path, meta)| {
                let empty = meta.title.is_empty()
                    && meta.description.is_empty()
                    && meta.creator.is_empty()
                    && meta.copyright.is_empty()
                    && meta.iptc.is_empty();
                (path, (!empty).then(|| meta.into()))
            })
            .collect())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Apply the given fields to every photograph of a selection: the whole
/// selection is resolved and validated before SQLite changes, then the XMP
/// sidecars follow (a failed sidecar stays pending, as with flags).
#[tauri::command]
pub async fn session_set_text_metadata(
    directory: String,
    paths: Vec<String>,
    update: TextMetadataUpdate,
) -> Result<HashMap<String, TextMetadata>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let _lock = WRITE_LOCK.lock().map_err(|e| e.to_string())?;
        let lib = Library::open(Path::new(&directory)).map_err(|e| e.to_string())?;
        write_text_metadata(&lib, paths, &update)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// `with_library` returning `E` errors: `String` for the commands not
/// converted yet, `CommandError` for those that are. The write lock and
/// the reopened library fail into `E`, so a typed command keeps the code
/// of its cause (a missing library is `not_found`).
pub(crate) fn typed_with_library<T: Send + 'static, E: Send + 'static>(
    directory: String,
    write: bool,
    work: impl FnOnce(&Library) -> Result<T, E> + Send + 'static,
    library_error: fn(rawtonic_catalog::CatalogError) -> E,
) -> tauri::async_runtime::JoinHandle<Result<T, E>>
where
    CommandError: Into<E>,
    String: Into<E>,
{
    tauri::async_runtime::spawn_blocking(move || {
        let _lock = if write {
            let locked = counted_turn(|| WRITE_LOCK.lock());
            let held: Result<_, E> = locked.map_err(|e| e.to_string()).map_err(Into::into);
            Some(held?)
        } else {
            None
        };
        // Opened as the work's own error type: a text command keeps the text
        // it always showed, a typed one gets the code of the cause.
        #[cfg(feature = "performance-profiling")]
        let opening = std::time::Instant::now();
        let lib: Result<Library, E> = Library::open(Path::new(&directory)).map_err(library_error);
        #[cfg(feature = "performance-profiling")]
        crate::performance::record_stage("library_open", opening, serde_json::json!({}));
        work(&lib?)
    })
}

pub(crate) fn with_library<T: Send + 'static>(
    directory: String,
    write: bool,
    work: impl FnOnce(&Library) -> Result<T, String> + Send + 'static,
) -> tauri::async_runtime::JoinHandle<Result<T, String>> {
    typed_with_library(directory, write, work, |error| error.to_string())
}

/// `with_library` for work already on a blocking thread: under the write
/// lock, in the library at `directory`.
pub(crate) fn with_library_blocking<T>(
    directory: &Path,
    work: impl FnOnce(&Library) -> Result<T, String>,
) -> Result<T, String> {
    let _lock = WRITE_LOCK.lock().map_err(|e| e.to_string())?;
    let lib = Library::open(directory).map_err(|e| e.to_string())?;
    work(&lib)
}

/// The album members `paths` name: a photograph, or a virtual copy by
/// itself (`<photo>?vc=<copy>`), as Lightroom's regular collections hold
/// a copy without its master.
pub(crate) fn album_items(
    lib: &Library,
    paths: &[String],
) -> Result<Vec<(String, Option<String>)>, String> {
    paths
        .iter()
        .map(|path| {
            let reference = rawtonic_metadata::photo_ref::PhotoRef::parse(path);
            let asset = lib
                .asset_at(reference.source_path())
                .map_err(|e| e.to_string())?
                .ok_or_else(|| {
                    "This photograph is not registered in the open library".to_string()
                })?;
            Ok((asset.id, reference.copy_id().map(str::to_string)))
        })
        .collect()
}

pub(crate) fn asset_ids(lib: &Library, paths: &[String]) -> Result<Vec<String>, String> {
    Ok(registered_assets(lib, paths)?
        .into_iter()
        .map(|(_, id)| id)
        .collect())
}

/// The session's albums with their photo counts.
#[tauri::command]
pub async fn session_albums(
    directory: String,
) -> Result<Vec<rawtonic_catalog::Collection>, String> {
    with_library(directory, false, |lib| {
        crate::library_search::start_facts_pass_if_needed(lib);
        lib.collections().map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// A new album holding `paths` (Capture One's "New Album from selection"),
/// or with `kind` "group" a group for albums; `parent` is a group or none.
#[tauri::command]
pub async fn session_create_album(
    directory: String,
    name: String,
    paths: Vec<String>,
    kind: Option<String>,
    parent: Option<String>,
) -> Result<rawtonic_catalog::Collection, String> {
    with_library(directory, true, move |lib| {
        let kind = kind.as_deref().unwrap_or(rawtonic_catalog::ALBUM);
        let ids = if kind == rawtonic_catalog::ALBUM {
            album_items(lib, &paths)?
        } else {
            Vec::new()
        };
        let mut album = lib
            .create_collection_of_kind(&name, parent.as_deref(), kind)
            .map_err(|e| e.to_string())?;
        if !ids.is_empty() {
            lib.add_items_to_collection(&album.id, &ids)
                .map_err(|e| e.to_string())?;
        }
        album.count = ids.iter().collect::<HashSet<_>>().len() as u32;
        Ok(album)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Moves an album or group into a group (or the top level) at `index`.
#[tauri::command]
pub async fn session_move_album(
    directory: String,
    id: String,
    parent: Option<String>,
    index: usize,
) -> Result<(), String> {
    with_library(directory, true, move |lib| {
        lib.move_collection(&id, parent.as_deref(), index)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn session_rename_album(
    directory: String,
    id: String,
    name: String,
) -> Result<(), String> {
    with_library(directory, true, move |lib| {
        lib.rename_collection(&id, &name).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Removes the album; its photographs stay in the session.
#[tauri::command]
pub async fn session_delete_album(directory: String, id: String) -> Result<(), String> {
    with_library(directory, true, move |lib| {
        lib.delete_collection(&id).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn session_album_add(
    directory: String,
    id: String,
    paths: Vec<String>,
) -> Result<(), String> {
    with_library(directory, true, move |lib| {
        let items = album_items(lib, &paths)?;
        lib.add_items_to_collection(&id, &items)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn session_album_remove(
    directory: String,
    id: String,
    paths: Vec<String>,
) -> Result<(), String> {
    with_library(directory, true, move |lib| {
        let items = album_items(lib, &paths)?;
        lib.remove_items_from_collection(&id, &items)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Absolute paths of the album's photographs, in path order (a smart
/// album's: those its rules match now, with the virtual copies they match
/// as `<photograph>?vc=<copy>`).
#[tauri::command]
pub async fn session_album_paths(directory: String, id: String) -> Result<Vec<PathBuf>, String> {
    with_library(directory, false, move |lib| {
        crate::library_search::start_facts_pass_if_needed(lib);
        crate::duplicates::start_pass_if_needed(lib, &rawtonic_catalog::Rule::album(&id));
        lib.collection_item_paths(&id).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// An offline photograph as the Library shows it: where it was, and the
/// disconnected drive it is on (None: the file itself is gone).
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct OfflineEntry {
    pub path: PathBuf,
    pub volume: Option<String>,
    /// Modification time (seconds) when it was registered.
    pub mtime: u64,
    /// Its folder is gone too (renamed, moved, or its drive disconnected):
    /// the Folders tool lists it as a missing folder.
    pub folder_missing: bool,
    /// Its virtual copies the library keeps (copy ids): listed with it,
    /// offline too.
    #[serde(default)]
    pub copies: Vec<String>,
}

impl From<rawtonic_catalog::OfflineAsset> for OfflineEntry {
    fn from(asset: rawtonic_catalog::OfflineAsset) -> Self {
        Self {
            volume: asset.volume,
            mtime: u64::try_from(asset.mtime).unwrap_or(0),
            folder_missing: asset.path.parent().is_none_or(|folder| !folder.is_dir()),
            path: asset.path,
            copies: Vec::new(),
        }
    }
}

/// The offline entry of `asset` with the virtual copies the library keeps.
fn offline_entry(lib: &Library, asset: rawtonic_catalog::OfflineAsset) -> OfflineEntry {
    let copies = lib.copies(&asset.id).unwrap_or_default();
    OfflineEntry {
        copies,
        ..OfflineEntry::from(asset)
    }
}

/// After a file operation touched a virtual copy's sidecar: while its
/// photograph is there, the library keeps the copy when the sidecar is
/// beside it and forgets it when it is not (deleted; put back by undo it is
/// kept again). Offline or moved photographs are left as they are.
pub(crate) fn reconcile_copy(sidecar: &Path) {
    let Some((source, copy)) = copy_for_sidecar(sidecar) else {
        return;
    };
    if !source.is_file() {
        return;
    }
    let Some(dir) = library_for(&source) else {
        return;
    };
    let Ok(_lock) = WRITE_LOCK.lock() else {
        return;
    };
    let Ok(lib) = Library::open(&dir) else {
        return;
    };
    let Ok(Some(asset)) = lib.asset_at(&source) else {
        return;
    };
    let state = fs::read(sidecar)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
    let result = crate::library_search::announcing_ai_facts(&lib, &asset.id, || match state {
        Some(state) => lib.save_copy_state(&asset.id, &copy, &state),
        None => lib.remove_copy(&asset.id, &copy).map(|_| ()),
    });
    if let Err(e) = result {
        log::warn!("Virtual copy {} not updated: {e}", sidecar.display());
    }
}

/// Records the virtual copies a folder listing found (`(photograph, copy
/// id, sidecar)`) that the library does not keep yet (made before it kept
/// them, or copied in from elsewhere), so they stay listed when the
/// photograph goes offline. Only registered photographs; reads the sidecars.
pub(crate) fn adopt_virtual_copies(found: &[(PathBuf, String, PathBuf)]) {
    let Some((first, _, _)) = found.first() else {
        return;
    };
    let Some(dir) = library_for(first) else {
        return;
    };
    let Ok(_lock) = WRITE_LOCK.lock() else {
        return;
    };
    let Ok(lib) = Library::open(&dir) else {
        return;
    };
    let mut known: HashMap<PathBuf, Option<(String, Vec<String>)>> = HashMap::new();
    for (source, copy, sidecar) in found {
        let entry = known.entry(source.clone()).or_insert_with(|| {
            let asset = lib.asset_at(source).ok()??;
            let copies = lib.copies(&asset.id).ok()?;
            Some((asset.id, copies))
        });
        let Some((id, copies)) = entry else { continue };
        if copies.contains(copy) {
            continue;
        }
        let Some(state) = fs::read(sidecar)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        else {
            continue;
        };
        if let Err(e) = crate::library_search::announcing_ai_facts(&lib, id, || {
            lib.save_copy_state(id, copy, &state)
        }) {
            log::warn!("Virtual copy {} not kept: {e}", sidecar.display());
        } else {
            copies.push(copy.clone());
        }
    }
}

/// The photographs a library holds in `folder` (and below it with
/// `recursive`) whose file is not there, so the folder keeps listing them
/// (Lightroom's missing-photo badge; Capture One's offline images).
pub(crate) fn offline_in_folder(folder: &Path, recursive: bool) -> Vec<OfflineEntry> {
    let Some(dir) = library_for(&folder.join("_")) else {
        return Vec::new();
    };
    let Ok(lib) = Library::open(&dir) else {
        return Vec::new();
    };
    lib.offline_in(folder, recursive)
        .map(|assets| {
            assets
                .into_iter()
                .map(|asset| offline_entry(&lib, asset))
                .collect()
        })
        .unwrap_or_default()
}

/// The companion files (a RAW's JPEG, `Library::companion`) a library
/// records in `folder` or below it, under `folder` as it was given (not
/// resolved), so a listing of it leaves them out: they are part of their
/// RAW's photograph. A companion's samples are read once per file version
/// (size and modification time), not on every listing (the grid lists the
/// folder again up to four times a second during an import).
pub(crate) fn companions_in_folder(folder: &Path) -> HashSet<PathBuf> {
    /// Per companion file and photograph: the size and modification time
    /// it was checked at, and whether it was the recorded one.
    type Checked = HashMap<(PathBuf, String), (u64, std::time::SystemTime, bool)>;
    static CHECKED: std::sync::LazyLock<Mutex<Checked>> =
        std::sync::LazyLock::new(Default::default);
    let Some(dir) = library_for(&folder.join("_")) else {
        return HashSet::new();
    };
    let (Ok(lib), Ok(canonical)) = (Library::open(&dir), folder.canonical()) else {
        return HashSet::new();
    };
    let Ok(records) = lib.companion_records_in(&canonical) else {
        return HashSet::new();
    };
    let mut checked = CHECKED.lock().unwrap_or_else(|e| e.into_inner());
    records
        .into_iter()
        .filter(|record| {
            let Some(stamp) = fs::metadata(&record.path)
                .ok()
                .and_then(|m| Some((m.len(), m.modified().ok()?)))
            else {
                return false;
            };
            let key = (record.path.clone(), record.owner.clone());
            match checked.get(&key) {
                Some(&(size, modified, present)) if (size, modified) == stamp => present,
                _ => {
                    let present = record.present();
                    checked.insert(key, (stamp.0, stamp.1, present));
                    present
                }
            }
        })
        .filter_map(|record| {
            record
                .path
                .strip_prefix(&canonical)
                .ok()
                .map(|below| folder.join(below))
        })
        .collect()
}

/// The files at or below `folder` whose photographs were removed from the
/// library managing it (Remove from Library, files kept): a listing leaves
/// them out. Under `folder` as given, as the listing's own paths.
pub(crate) fn removed_in_folder(folder: &Path) -> HashSet<PathBuf> {
    let Some(dir) = library_for(&folder.join("_")) else {
        return HashSet::new();
    };
    let Ok(lib) = Library::open(&dir) else {
        return HashSet::new();
    };
    lib.removed_below(folder)
        .unwrap_or_default()
        .into_iter()
        .map(|below| folder.join(below))
        .collect()
}

/// Resolve removal and primary edits together for an album. Only a containing
/// library is a property of the parent. Outside-folder ownership may depend
/// on the target of an individual link, even among siblings.
pub(crate) fn visit_album_sidecars<'a>(
    sources: impl Iterator<Item = (&'a Path, Option<&'a Path>, bool)>,
    mut visit: impl FnMut(&Path, Option<Value>),
) -> HashSet<PathBuf> {
    let mut directories = HashMap::new();
    let mut groups = HashMap::<PathBuf, Vec<_>>::new();
    let forced = WRITE_LIBRARY.with(|target| target.borrow().clone());
    for (source, canonical, primary) in sources {
        let owner = match &forced {
            Some(owner) => owner.clone(),
            None => directories
                .entry(source.parent())
                .or_insert_with(|| session_for(source))
                .clone()
                .or_else(|| library_for(source)),
        };
        if let Some(dir) = owner {
            groups
                .entry(dir)
                .or_default()
                .push((source, canonical, primary));
        }
    }
    let mut removed = HashSet::new();
    for (directory, photos) in groups {
        let Some(lib) = open_kept_library(&directory) else {
            continue;
        };
        let hidden = lib
            .removed_in_listing(photos.iter().filter_map(|&(_, path, _)| path))
            .ok();
        let mut aliases = HashMap::<PathBuf, Vec<PathBuf>>::new();
        for (source, canonical, primary) in photos {
            // Offline files need asset_at's nearest-existing-ancestor rule.
            let is_removed = match (canonical, &hidden) {
                (Some(path), Some(hidden)) => hidden.contains(path),
                _ => lib
                    .asset_at(source)
                    .ok()
                    .flatten()
                    .is_some_and(|a| a.removed),
            };
            if is_removed {
                removed.insert(source.to_owned());
            } else if primary {
                let path = canonical
                    .map(Path::to_owned)
                    .unwrap_or_else(|| registered_form(source));
                aliases.entry(path).or_default().push(source.to_owned());
            }
        }
        visit_resolved_sidecars(&lib, aliases, &mut visit);
    }
    removed
}

/// The companion file of the photograph at `photo` (it moves and goes to
/// the Trash with it), if its library records one and it is there.
pub(crate) fn companion_of(photo: &Path) -> Option<PathBuf> {
    let lib = Library::open(&library_for(photo)?).ok()?;
    let asset = lib.asset_at(photo).ok()??;
    // Its whole content checked: only the recorded JPEG moves with it.
    let verified = lib.companion_verified(&asset).ok()??;
    // Under the photograph's path as given, as the caller's other files,
    // and only when that is the verified file (a photograph reached
    // through a link has its companion beside its target, not the link).
    let companion = photo.with_file_name(verified.file_name()?);
    (companion.canonical().ok()? == verified).then_some(companion)
}

/// Which of `paths` (whose files are gone) a library holds, with the
/// disconnected drive each is on; unregistered paths are left out.
pub(crate) fn offline_status(paths: &[PathBuf]) -> HashMap<PathBuf, OfflineEntry> {
    let mut by_library = HashMap::<PathBuf, Vec<&PathBuf>>::new();
    for path in paths {
        if let Some(dir) = library_for(path) {
            by_library.entry(dir).or_default().push(path);
        }
    }
    let mut status = HashMap::new();
    for (dir, paths) in by_library {
        let Some(lib) = open_kept_library(&dir) else {
            continue;
        };
        for path in paths {
            // One the app moved to the Trash left the library: not offline.
            if let Ok(Some(asset)) = lib.asset_at(path)
                && !lib.is_trashed(&asset.id).unwrap_or(false)
                && let Ok(offline) = lib.offline_asset(&asset.id)
            {
                // Keyed by the path asked for (an album's stored form).
                let entry = OfflineEntry {
                    path: path.clone(),
                    ..offline_entry(&lib, offline)
                };
                status.insert(path.clone(), entry);
            }
        }
    }
    status
}

/// The registered modification time (seconds) of a managed photograph,
/// for its cached thumbnail while its file is offline.
pub(crate) fn registered_mtime(source: &Path) -> Option<u64> {
    let lib = open_kept_library(&library_for(source)?)?;
    let asset = lib.asset_at(source).ok()??;
    u64::try_from(asset.mtime).ok()
}

/// Every offline photograph of the library (files are checked first), for
/// the Missing Photographs view; nothing is removed.
#[tauri::command]
pub async fn session_offline(directory: String) -> Result<Vec<OfflineEntry>, String> {
    with_library(directory, true, |lib| {
        check_files(lib).map_err(|e| e.to_string())?;
        Ok(lib
            .offline_assets()
            .map_err(|e| e.to_string())?
            .into_iter()
            .map(|asset| offline_entry(lib, asset))
            .collect())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// The event the webview gets when a drive was connected, ejected or
/// mounted elsewhere: the open library checks its offline photographs and
/// its folders again (a drive mounted elsewhere is followed by that check).
pub const VOLUMES_CHANGED: &str = "volumes-changed";

/// The event the webview gets when a memory card (a volume with a `DCIM`
/// folder, `ingest::cards`) was connected while the app runs: payload a
/// `Card`. The webview decides whether to open the import (its preference,
/// nothing else running).
pub const CARD_INSERTED: &str = "card-inserted";

/// The memory cards connected now, for the import dialog's source list.
#[tauri::command]
pub async fn session_ingest_cards() -> Result<Vec<rawtonic_ingest::cards::Card>, String> {
    tauri::async_runtime::spawn_blocking(rawtonic_ingest::cards::connected_cards)
        .await
        .map_err(|e| e.to_string())
}

/// Ejects the memory card mounted at `mount_point` (after an import, when
/// the import dialog's option asks for it). Only a connected card; the
/// system refuses while a file on it is open. A capture-time read under
/// way is stopped and waited for (at most `EJECT_READ_WAIT`); other
/// programs' open files are not ours to wait for.
#[tauri::command]
pub async fn session_eject_card(mount_point: String) -> Result<(), String> {
    // Nothing may read the card while it is being ejected: the running
    // capture-time read stops between files (the import itself set the same
    // signal, in case the user ejects from elsewhere) and the eject waits
    // for the file it has open.
    stop_capture_reads();
    tauri::async_runtime::spawn_blocking(move || {
        stop_capture_reads_and_wait(EJECT_READ_WAIT);
        rawtonic_ingest::cards::eject(Path::new(&mount_point))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Watches the mounts for the whole run (system notifications where the
/// platform has them, else a poll of the mount list) and tells the webview.
pub fn start_mount_watch(app: tauri::AppHandle) {
    // Cards mounted at start-up are not "inserted": only a card connected
    // while the app runs opens the import. Only the mount list is read here
    // (nothing on the volumes, so no permission prompt at start-up, and on
    // this thread, never the main one); a newly mounted volume is looked
    // into on the watcher's thread.
    let mounts = std::sync::Mutex::new(rawtonic_ingest::cards::mount_points());
    let kind = rawtonic_fs::volume::watch_mounts(move || {
        let now = rawtonic_ingest::cards::mount_points();
        if let Ok(mut before) = mounts.lock() {
            for card in rawtonic_ingest::cards::inserted_cards(&before, &now) {
                log::info!("Memory card inserted: {}", card.name);
                let _ = app.emit(CARD_INSERTED, &card);
            }
            *before = now;
        }
        let seen = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0.0, |d| d.as_secs_f64() * 1000.0);
        log::info!("Mounted drives changed (seen at {seen:.0} ms since the epoch)");
        let _ = app.emit(
            VOLUMES_CHANGED,
            serde_json::json!({ "seen_epoch_ms": seen }),
        );
    });
    log::info!("Watching mounted drives by {kind:?}");
}

/// The catalog's folders grouped by drive (`catalog`), with the library's
/// top-level folders `roots` placed on theirs, for the Folders panel. Folders
/// on a disconnected drive stay listed; nothing is removed. For a session
/// (`catalog` false) the list is empty: a session's folders are its own.
#[derive(Debug, Clone, serde::Serialize)]
pub struct CatalogFoldersView {
    pub catalog: bool,
    pub volumes: Vec<rawtonic_catalog::folders::VolumeFolders>,
    /// Photographs copied into the catalog's own folder, by the folder they
    /// are in (their counts; `volumes` lists only folders added in place).
    pub internal: Vec<InternalFolder>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct InternalFolder {
    pub path: PathBuf,
    pub photos: usize,
}

#[tauri::command]
pub async fn catalog_folders(
    directory: String,
    roots: Vec<String>,
) -> Result<CatalogFoldersView, String> {
    with_library(directory, false, move |lib| {
        if lib.manifest.mode != Mode::Catalog {
            return Ok(CatalogFoldersView {
                catalog: false,
                volumes: Vec::new(),
                internal: Vec::new(),
            });
        }
        // As the Folders panel has them: it finds its trees by them.
        let roots: Vec<PathBuf> = roots.iter().map(PathBuf::from).collect();
        Ok(CatalogFoldersView {
            catalog: true,
            volumes: lib
                .folder_groups(&roots, &AppProbe)
                .map_err(|e| e.to_string())?,
            internal: lib
                .internal_folder_counts()
                .map_err(|e| e.to_string())?
                .into_iter()
                .map(|(path, photos)| InternalFolder { path, photos })
                .collect(),
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// The system probe, with free space from `sysinfo` where the catalog crate
/// has none (Windows).
struct AppProbe;

impl rawtonic_catalog::folders::Probe for AppProbe {
    fn mounted(&self) -> Vec<rawtonic_catalog::Volume> {
        rawtonic_catalog::folders::SystemProbe.mounted()
    }
    fn volume_of(&self, path: &Path) -> Option<rawtonic_catalog::Volume> {
        rawtonic_catalog::folders::SystemProbe.volume_of(path)
    }
    fn is_dir(&self, path: &Path) -> bool {
        path.is_dir()
    }
    fn space(&self, mount: &Path) -> Option<(u64, u64)> {
        rawtonic_catalog::folders::SystemProbe
            .space(mount)
            .or_else(|| {
                let disks = sysinfo::Disks::new_with_refreshed_list();
                disks
                    .list()
                    .iter()
                    .filter(|disk| mount.starts_with(disk.mount_point()))
                    .max_by_key(|disk| disk.mount_point().as_os_str().len())
                    .map(|disk| (disk.available_space(), disk.total_space()))
            })
    }
}

/// After a relink: previews move to the photograph's new place (cache files
/// only, never replacing one), and the derived editor sidecar and XMP are
/// written there from the library, as an edit writes them. The caller
/// holds the editor write turn.
pub(crate) fn after_relink(lib: &Library, report: &rawtonic_catalog::RelinkReport) {
    for (from, to) in &report.relinked {
        crate::preview_proxy::carry_over(from, to);
        if let Ok(Some(asset)) = lib.asset_at(to) {
            rederive(lib, &asset.id);
        }
    }
}

/// A photograph is back (relinked, found again, its drive reconnected) or
/// the library changed it itself (Import from Catalog): the derived editor
/// sidecars beside it, its own and its virtual copies', are brought up to
/// the library's state (edits made while it was offline; written only when
/// they differ) and its XMP follows, as after an edit. The original is not
/// touched. The caller holds the editor write turn.
pub(crate) fn rederive(lib: &Library, id: &str) {
    // The copies' sidecars whether or not the photograph has an edit of
    // its own (an untouched photograph can have edited copies).
    rederive_copies(lib, id);
    let Ok(asset) = lib.asset(id) else { return };
    let sidecar = asset.path.with_file_name(sidecar_name(&asset.path, None));
    let refreshed = refresh_derived_sidecar(&sidecar, |current| match lib.editor_state(id) {
        Ok(Some(state)) => Some(state),
        // Undoing an import can restore a photo with no edit or metadata.
        // An existing sidecar must reflect that for the next listing.
        Ok(None) if current.is_some() => {
            Some(serde_json::json!({"version": 1, "rating": 0, "tags": [], "adjustments": null}))
        }
        _ => None,
    });
    match refreshed {
        Ok(false) => return,
        Ok(true) => {}
        Err(e) => log::warn!("Editor sidecar pending for {}: {e}", asset.path.display()),
    }
    if let Err(e) = lib.sync_xmp(id) {
        log::warn!("XMP pending for {}: {e}", asset.path.display());
    }
}

/// The derived sidecars of the photograph's virtual copies
/// (`<file>.<copy>.rrdata`), which listings find copies by and which the
/// editor reads for a photograph that is online, brought up to the
/// library's state (written only when they differ): after the library
/// changed them while the photograph was offline, or itself (Import from
/// Catalog).
fn rederive_copies(lib: &Library, id: &str) {
    let (Ok(asset), Ok(copies)) = (lib.asset(id), lib.copies(id)) else {
        return;
    };
    for copy in copies {
        let sidecar = asset
            .path
            .with_file_name(sidecar_name(&asset.path, Some(&copy)));
        if let Err(e) =
            refresh_derived_sidecar(&sidecar, |_| lib.copy_state(id, &copy).ok().flatten())
        {
            log::warn!("Editor sidecar pending for {}: {e}", sidecar.display());
        }
    }
}

/// Read the on-disk snapshot before looking up the state to publish.
fn refresh_derived_sidecar(
    sidecar: &Path,
    state: impl FnOnce(Option<&Value>) -> Option<Value>,
) -> anyhow::Result<bool> {
    let snapshot = rawtonic_fs::read_optional(sidecar)?;
    let current: Option<Value> = snapshot
        .as_deref()
        .and_then(|bytes| serde_json::from_slice(bytes).ok());
    let Some(mut state) = state(current.as_ref()) else {
        return Ok(false);
    };
    if let Some(current) = &current {
        merge_sidecar_extensions(current, &mut state);
    }
    if current.as_ref() != Some(&state) {
        let bytes = serde_json::to_vec_pretty(&state)?;
        rawtonic_fs::write_if_unchanged(sidecar, snapshot.as_deref(), &bytes)?;
    }
    Ok(true)
}

/// `verify_paths` for an opened library, bringing the derived files of
/// photographs that came back up to date.
fn check_files(lib: &Library) -> anyhow::Result<usize> {
    let check = lib.check_files()?;
    // A drive followed to another mount point keeps its previews.
    for (from, to) in &check.followed {
        crate::preview_proxy::carry_over(from, to);
    }
    for id in &check.found {
        rederive(lib, id);
    }
    Ok(check.missing)
}

/// Relinks the offline photograph at `path` to the file the user located
/// (same size and content, any name); with `nearby` the other offline
/// photographs of its folder are found beside it (Lightroom's "find nearby
/// missing photos"). Originals are only read.
#[tauri::command]
pub async fn session_relink(
    directory: String,
    path: String,
    to: String,
    nearby: bool,
) -> Result<rawtonic_catalog::RelinkReport, String> {
    with_library(directory, true, move |lib| {
        let source = crate::file_management::parse_virtual_path(&path).0;
        let asset = lib
            .asset_at(&source)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "This photograph is not registered in the open library".to_string())?;
        let report = lib
            .relink(&asset.id, Path::new(&to), nearby)
            .map_err(|e| e.to_string())?;
        after_relink(lib, &report);
        Ok(report)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Relinks the offline photographs registered in or below the folder
/// `from` to the same places in or below `to` (a moved, renamed or copied
/// folder or drive). Originals are only read.
#[tauri::command]
pub async fn session_relink_folder(
    directory: String,
    from: String,
    to: String,
) -> Result<rawtonic_catalog::RelinkReport, String> {
    with_library(directory, true, move |lib| {
        let report = lib
            .relink_folder(Path::new(&from), Path::new(&to))
            .map_err(|e| e.to_string())?;
        after_relink(lib, &report);
        Ok(report)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    /// The capture-time statics are process-wide: the tests that stop and
    /// restart reads run one after the other.
    static CAPTURE_STATE: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn dialog_scan(dir: &std::path::Path, resolve_duplicates: Option<bool>) -> super::IngestScan {
        tauri::async_runtime::block_on(super::session_ingest_scan(
            None,
            vec![dir.to_string_lossy().into_owned()],
            resolve_duplicates,
        ))
        .unwrap()
    }

    /// An import or an eject stops the grid's capture-time read; the next
    /// dialog scan lets it read again, the duplicate check of a photograph
    /// opened in Develop does not (IMPD2, IMPD3).
    #[test]
    fn only_a_dialog_scan_lets_stopped_capture_time_reads_go_on() {
        let _serial = CAPTURE_STATE.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = tempfile::tempdir().unwrap();
        let photo = tmp.path().join("a.jpg");
        std::fs::write(&photo, b"not a real photograph").unwrap();
        let path = photo.to_string_lossy().into_owned();
        let times = |paths: Vec<String>, generation: u64| {
            tauri::async_runtime::block_on(super::session_ingest_capture_times(paths, generation))
                .unwrap()
        };
        let first = dialog_scan(tmp.path(), None);
        assert!(
            times(vec![path.clone()], first.generation)[0].is_some(),
            "a fresh dialog reads"
        );
        super::stop_capture_reads();
        assert_eq!(
            times(vec![path.clone()], first.generation),
            vec![None],
            "stopped: nothing read"
        );
        // Develop's duplicate check of an external photo is no dialog.
        dialog_scan(tmp.path(), Some(true));
        assert_eq!(
            times(vec![path.clone()], first.generation),
            vec![None],
            "a foreign scan does not lift the stop"
        );
        let second = dialog_scan(tmp.path(), None);
        assert!(
            times(vec![path], second.generation)[0].is_some(),
            "read again after a dialog's scan"
        );
    }

    /// A capture-time request queued under an older scan's generation is
    /// dropped without reading any files once a newer scan has started (IMPD5T).
    #[test]
    fn a_stale_generation_capture_time_request_reads_no_files() {
        let _serial = CAPTURE_STATE.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = tempfile::tempdir().unwrap();
        let photo = tmp.path().join("a.jpg");
        std::fs::write(&photo, b"not a real photograph").unwrap();
        let path = photo.to_string_lossy().into_owned();
        let old = dialog_scan(tmp.path(), None);
        let new = dialog_scan(tmp.path(), None);
        assert!(new.generation > old.generation);
        let stale = tauri::async_runtime::block_on(super::session_ingest_capture_times(
            vec![path.clone()],
            old.generation,
        ));
        assert_eq!(
            stale,
            Err("stale".to_string()),
            "stale token: dropped without reading"
        );
        let current = tauri::async_runtime::block_on(super::session_ingest_capture_times(
            vec![path],
            new.generation,
        ))
        .unwrap();
        assert!(current[0].is_some(), "current token: reads as normal");
    }

    /// A failing scan (for instance an offline catalog) leaves `CAPTURE_GRID`
    /// unchanged, so capture-time requests for the open grid do not turn stale.
    #[test]
    fn a_failing_scan_keeps_the_previous_capture_time_generation_valid() {
        let _serial = CAPTURE_STATE.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = tempfile::tempdir().unwrap();
        let photo = tmp.path().join("a.jpg");
        std::fs::write(&photo, b"not a real photograph").unwrap();
        let path = photo.to_string_lossy().into_owned();
        let first = dialog_scan(tmp.path(), None);
        let missing_library = tmp.path().join("missing-library");
        let failed = tauri::async_runtime::block_on(super::session_ingest_scan(
            Some(missing_library.to_string_lossy().into_owned()),
            vec![tmp.path().to_string_lossy().into_owned()],
            None,
        ));
        assert!(failed.is_err(), "missing library should fail the scan");
        let current = tauri::async_runtime::block_on(super::session_ingest_capture_times(
            vec![path],
            first.generation,
        ))
        .unwrap();
        assert!(
            current[0].is_some(),
            "previous generation stays valid after a failed scan"
        );
    }

    /// The example name of a RAW+JPEG pair is made from the RAW the import
    /// pairs it with, however the grid orders them or the RAW is told (the
    /// import's own classification, injected here), IMPD3.
    #[test]
    fn the_example_of_a_pair_takes_the_raw() {
        use std::path::{Path, PathBuf};
        fn is_raw(path: &Path) -> bool {
            // A `.tif` that is a camera RAW: told by content in the app,
            // by extension plus the name here.
            path.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "nef" | "tif"))
        }
        let same = |files: &[&str]| files.iter().map(|f| f.to_string()).collect::<Vec<_>>();
        let jpg = Path::new("/c/A.JPG");
        let pair = same(&["/c/A.JPG", "/c/a.TIF"]);
        assert_eq!(
            super::example_photo(jpg, &pair, Some(is_raw)),
            PathBuf::from("/c/a.TIF")
        );
        // The RAW's own example, and a source without a partner.
        assert_eq!(
            super::example_photo(Path::new("/c/a.TIF"), &pair, Some(is_raw)),
            PathBuf::from("/c/a.TIF")
        );
        assert_eq!(
            super::example_photo(jpg, &same(&["/c/A.JPG"]), Some(is_raw)),
            jpg
        );
        // Imported as separate photographs (no pairing): the JPEG is its own.
        assert_eq!(super::example_photo(jpg, &pair, None), jpg);
        // Two RAWs of the name are no pair.
        let two = same(&["/c/A.JPG", "/c/A.NEF", "/c/A.TIF"]);
        assert_eq!(super::example_photo(jpg, &two, Some(is_raw)), jpg);
    }

    /// A read asked in the stopped dialog stays stopped when another dialog
    /// has scanned meanwhile (IMPD3).
    #[test]
    fn a_read_of_a_stopped_dialog_stays_stopped_after_a_new_scan() {
        use std::sync::atomic::Ordering;
        let _serial = CAPTURE_STATE.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = tempfile::tempdir().unwrap();
        dialog_scan(tmp.path(), None);
        let old = super::CAPTURE_GRID.load(Ordering::Acquire);
        assert!(!super::capture_read_stopped(old));
        super::stop_capture_reads();
        dialog_scan(tmp.path(), None);
        let new = super::CAPTURE_GRID.load(Ordering::Acquire);
        assert!(super::capture_read_stopped(old), "the old dialog's read");
        assert!(!super::capture_read_stopped(new), "the new dialog's read");
    }

    /// An eject waits for the read under way, no longer than its limit
    /// (IMPD3).
    #[test]
    fn an_eject_waits_for_a_running_capture_time_read() {
        use std::time::{Duration, Instant};
        let _serial = CAPTURE_STATE.lock().unwrap_or_else(|e| e.into_inner());
        assert!(super::stop_capture_reads_and_wait(Duration::ZERO), "idle");
        // A read that holds its file past the limit: the eject goes on.
        let read = super::CAPTURE_READS.enter();
        let started = Instant::now();
        assert!(!super::stop_capture_reads_and_wait(Duration::from_millis(
            50
        )));
        assert!(started.elapsed() >= Duration::from_millis(50));
        // A read that ends meanwhile: the eject goes on as soon as it has.
        let started = Instant::now();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(50));
                drop(read);
            });
            assert!(super::stop_capture_reads_and_wait(Duration::from_secs(30)));
        });
        assert!(started.elapsed() < Duration::from_secs(20));
    }

    /// A delivered JPEG some library known to the app lists as a photo
    /// (registered in place in a catalog elsewhere) is someone's original:
    /// Replace if changed never replaces it, whichever library the export
    /// runs under.
    #[test]
    fn a_file_a_known_library_lists_is_a_photo() {
        let tmp = tempfile::tempdir().unwrap();
        let catalog_dir = tmp.path().join("Catalog");
        let catalog = rawtonic_catalog::Library::create(
            &catalog_dir,
            "Main",
            rawtonic_catalog::Mode::Catalog,
        )
        .unwrap();
        let delivery = tmp.path().join("Delivery");
        std::fs::create_dir_all(&delivery).unwrap();
        let jpg = delivery.join("a.jpg");
        image::RgbImage::new(4, 4).save(&jpg).unwrap();
        let known = vec![catalog_dir.clone()];
        assert!(!super::is_library_photo(&jpg, &known), "not listed yet");
        catalog.add_asset(&jpg).unwrap();
        assert!(super::is_library_photo(&jpg, &known));
        // Also under another library's write scope (an export from it).
        let other = tmp.path().join("Other");
        rawtonic_catalog::Library::create(&other, "Other", rawtonic_catalog::Mode::Catalog)
            .unwrap();
        assert!(super::with_culling_owner(other.to_str(), || {
            super::is_library_photo(&jpg, &known)
        }));
    }

    /// The camera JPEG a catalog keeps with its RAW (a RAW+JPEG pair) is
    /// not an asset of its own, yet Save As must never replace it.
    #[test]
    fn a_camera_jpeg_kept_with_a_raw_is_a_library_companion() {
        use rawtonic_fs::Canonical;
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonical().unwrap();
        let catalog_dir = root.join("Catalog");
        let catalog = rawtonic_catalog::Library::create(
            &catalog_dir,
            "Main",
            rawtonic_catalog::Mode::Catalog,
        )
        .unwrap();
        let shoot = root.join("Shoot");
        std::fs::create_dir_all(&shoot).unwrap();
        std::fs::write(shoot.join("A.NEF"), b"raw").unwrap();
        let jpg = shoot.join("A.JPG");
        std::fs::write(&jpg, b"camera jpeg").unwrap();
        let known = vec![catalog_dir];
        let asset = catalog.add_asset(&shoot.join("A.NEF")).unwrap();
        assert!(!super::is_library_companion(&jpg, &known), "not paired yet");
        catalog.set_companion(&asset.id, Some("A.JPG")).unwrap();
        assert!(super::is_library_companion(&jpg, &known));
        assert!(
            !super::is_library_photo(&jpg, &known),
            "no asset of its own"
        );
        // A caption added to it in another program changes its size and
        // fingerprint: still the pair's camera JPEG.
        std::fs::write(&jpg, b"camera jpeg with a caption added elsewhere").unwrap();
        assert!(super::is_library_companion(&jpg, &known));
        // Save As of another photo, named onto it, is refused.
        assert!(crate::export_processing::save_as_protected_in(
            &jpg,
            &root.join("elsewhere").join("B.NEF"),
            &known
        ));
    }

    use super::*;

    #[test]
    fn opening_a_library_hides_obsolete_scores_from_saved_smart_albums() {
        use rawtonic_catalog::{content::DIM, cull::PromptSet, query::Rule};

        let temp = tempfile::tempdir().unwrap();
        let lib = Library::create(&temp.path().join("Job"), "Job", Mode::Session).unwrap();
        let model = crate::content_search::MODEL_ID;
        let current = crate::culling::prompt_set_id();
        let unit = |axis| {
            let mut embedding = vec![0.0; DIM];
            embedding[axis] = 1.0;
            embedding
        };
        let add = |name, prompt_set| {
            let path = lib.directory.join("Capture").join(name);
            fs::write(&path, name).unwrap();
            let asset = lib.add_asset(&path).unwrap();
            lib.record_cull(
                &asset.id,
                model,
                &PromptSet {
                    id: prompt_set,
                    misfire: vec![unit(0)],
                    document: vec![unit(1)],
                    logit_scale: 10.0,
                    logit_bias: -5.0,
                },
                &asset.fingerprint,
                &unit(0),
            )
            .unwrap();
            (path, asset.id)
        };
        let (old_path, old_id) = add("old.jpg", "old".into());
        let (current_path, _) = add("current.jpg", current);
        lib.set_cull_dismissed(std::slice::from_ref(&old_id), "document", true)
            .unwrap();
        let rule: Rule = serde_json::from_value(serde_json::json!({
            "combine": "all",
            "rules": [{"field": "suggestion", "op": "is", "value": "misfire"}]
        }))
        .unwrap();
        let album = lib
            .create_smart_collection("Misfires", None, &rule)
            .unwrap();
        let directory = lib.directory.clone();
        assert!(lib.collection_paths(&album.id).unwrap().contains(&old_path));
        drop(lib);

        // Restoring the saved album asks before the panel or the content pass.
        let lib = open_workspace_library(&directory).unwrap();
        assert_eq!(lib.collection_paths(&album.id).unwrap(), [current_path]);
        assert_eq!(
            lib.cull_photos(std::slice::from_ref(&old_id)).unwrap()[&old_id].dismissed,
            ["document"]
        );
    }

    /// The import dialog's calls of the IMPD commands, as the webview sends
    /// them (ingestReview.ts, IngestLoupe.tsx, SessionWorkspace.tsx): the
    /// argument names Tauri matches in camelCase, each bound to its command.
    #[test]
    fn import_dialog_card_and_full_size_commands_take_the_webviews_json() {
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct FullPreview {
            path: String,
        }
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Eject {
            mount_point: String,
        }
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Cards {}
        fn bind<A, F: std::future::Future>(_: impl FnOnce(A) -> F) {}
        fn bind_app<A, F: std::future::Future>(_: impl FnOnce(A, tauri::AppHandle) -> F) {}
        bind_app(session_ingest_full_preview);
        bind(session_eject_card);
        let _: fn() -> _ = session_ingest_cards;
        let FullPreview { path } =
            serde_json::from_str(r#"{"path":"/Volumes/CARD/DCIM/100TEST/IMG_0006.ARW"}"#).unwrap();
        assert!(path.ends_with(".ARW"));
        let Eject { mount_point } =
            serde_json::from_str(r#"{"mountPoint":"/Volumes/CARD"}"#).unwrap();
        assert_eq!(mount_point, "/Volumes/CARD");
        let Cards {} = serde_json::from_str("{}").unwrap();
        // The ratings ride in `session_ingest`'s `metadata`.
        let metadata: rawtonic_ingest::metadata::ImportMetadata =
            serde_json::from_str(r#"{"ratings":{"/Volumes/CARD/DCIM/A.ARW":4}}"#).unwrap();
        assert_eq!(
            metadata.ratings.get(Path::new("/Volumes/CARD/DCIM/A.ARW")),
            Some(&4)
        );
        // The card list as the webview reads it (`MemoryCard`).
        assert_eq!(
            serde_json::to_value(rawtonic_ingest::cards::Card {
                mount_point: PathBuf::from("/Volumes/CARD"),
                name: "CARD".into(),
            })
            .unwrap(),
            serde_json::json!({ "mountPoint": "/Volumes/CARD", "name": "CARD" })
        );
    }

    /// The 100 % view's rule: an embedded JPEG is used only when it is
    /// (nearly) the sensor's size; measured on the IMPD card: Nikon/Canon/
    /// Pentax embed full size, Sony/Panasonic/Olympus about a third.
    #[test]
    fn a_small_embedded_jpeg_is_never_shown_as_100_percent() {
        use crate::file_management::embedded_is_full_size;
        assert!(embedded_is_full_size(6000, Some(6016)));
        assert!(embedded_is_full_size(7360, Some(7392)));
        assert!(!embedded_is_full_size(1616, Some(6048)));
        assert!(!embedded_is_full_size(4416, Some(6240)));
        assert!(!embedded_is_full_size(6000, None));
    }

    /// The derived sidecars of a photograph and its copies are named from
    /// the photograph's path: a copy's name produced where the photograph
    /// is a name that is not UTF-8 (`PhotoRef` would make it lossy) is the
    /// copy's own, and reading it back names the photograph again.
    /// (The library itself stores paths as strings.)
    #[cfg(unix)]
    #[test]
    fn derived_sidecars_keep_a_non_utf8_photo_name() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        let photo = Path::new("/Capture").join(OsStr::from_bytes(b"Gr\xfcn .ARW"));
        let copy = photo.with_file_name(sidecar_name(&photo, Some("c0ffee")));
        assert_eq!(
            copy.file_name().unwrap().as_encoded_bytes(),
            b"Gr\xfcn .ARW.c0ffee.rrdata"
        );
        assert_eq!(
            copy_for_sidecar(&copy),
            None,
            "a name that is not UTF-8 names no copy"
        );
        assert_eq!(copy.parent(), Some(Path::new("/Capture")));
        // The written-out form names the same files for a UTF-8 name.
        let plain = Path::new("/Capture/Grün .ARW");
        assert_eq!(
            plain.with_file_name(sidecar_name(plain, Some("c0ffee"))),
            Path::new("/Capture/Grün .ARW.c0ffee.rrdata")
        );
    }

    #[test]
    fn a_folder_renamed_in_finder_is_followed_with_its_edits_not_duplicated() {
        let temp = tempfile::tempdir().unwrap();
        let lib = Library::create(temp.path(), "Renamed", Mode::Session).unwrap();
        let day = lib.directory.join("Capture/Day 1");
        fs::create_dir_all(&day).unwrap();
        for (name, rating) in [("A.ARW", 3), ("B.ARW", 4)] {
            fs::write(day.join(name), format!("fixture {name}")).unwrap();
            write_editor_sidecar(
                day.join(format!("{name}.rrdata")),
                format!(r#"{{"rating":{rating},"tags":[],"adjustments":{{"exposure":1}}}}"#),
            )
            .unwrap();
        }
        index_folder(&lib).unwrap();
        let a = lib.asset_at(&day.join("A.ARW")).unwrap().unwrap().id;
        let renamed = lib.directory.join("Capture/Day one");
        fs::rename(&day, &renamed).unwrap();

        index_folder(&lib).unwrap();
        assert_eq!(check_files(&lib).unwrap(), 0);
        assert_eq!(lib.summary().unwrap().assets, 2, "no duplicates");
        let moved = lib.asset_at(&renamed.join("A.ARW")).unwrap().unwrap();
        assert_eq!(moved.id, a);
        assert_eq!(moved.rating, 3);
        assert_eq!(
            lib.asset_at(&renamed.join("B.ARW"))
                .unwrap()
                .unwrap()
                .rating,
            4
        );
    }

    /// A former Output folder inside another session folder still holds the
    /// exports made there; the session's photographs leave it out (no scan,
    /// no re-index), while a photograph folder beside it is listed (G38,
    /// review r3).
    fn manifest_output(lib: &Library) -> String {
        let bytes = fs::read(lib.directory.join("session.json")).unwrap();
        serde_json::from_slice::<serde_json::Value>(&bytes).unwrap()["output"]
            .as_str()
            .unwrap()
            .to_string()
    }

    #[test]
    fn catalog_exports_are_not_automatically_registered_but_can_be_imported() {
        let temp = tempfile::tempdir().unwrap();
        let lib = Library::create(temp.path(), "Catalog", Mode::Catalog).unwrap();
        let source = lib.directory.join("Photos/A.jpg");
        let export = lib.directory.join("Output/A.jpg");
        fs::write(&source, b"source").unwrap();
        fs::write(&export, b"export").unwrap();
        index_folder(&lib).unwrap();
        assert_eq!(lib.summary().unwrap().assets, 1);
        assert!(lib.asset_at(&export).unwrap().is_none());
        lib.add_asset(&export).unwrap();
        index_folder(&lib).unwrap();
        assert_eq!(lib.summary().unwrap().assets, 2);
    }

    /// DUPW: the scan of a catalog's folder follows the one duplicate rule:
    /// a copy of a photograph the catalog holds, whatever its name, is left
    /// out and reported; the same name with other content is a photograph;
    /// Synchronize Folder still offers the copy.
    #[test]
    fn a_catalog_scan_leaves_out_copies_of_its_photographs() {
        let temp = tempfile::tempdir().unwrap();
        let lib = Library::create(temp.path(), "Catalog", Mode::Catalog).unwrap();
        let original = lib.directory.join("Photos/Canon_R6.CR3");
        fs::write(&original, b"the original photograph").unwrap();
        assert!(index_folder(&lib).unwrap().is_empty());
        assert_eq!(lib.summary().unwrap().assets, 1);
        // A byte-identical copy under a new name, made while closed.
        let copy = lib.directory.join("Photos/Canon_R6_copy.CR3");
        fs::copy(&original, &copy).unwrap();
        // Another photograph that merely has a similar size.
        let other = lib.directory.join("Photos/Other.CR3");
        fs::write(&other, b"the original photographs").unwrap();
        let skipped = index_folder(&lib).unwrap();
        assert_eq!(
            skipped,
            vec![SkippedDuplicate {
                path: copy.clone(),
                of: original.clone()
            }]
        );
        assert_eq!(lib.summary().unwrap().assets, 2);
        assert!(lib.asset_at(&copy).unwrap().is_none());
        assert!(lib.asset_at(&other).unwrap().is_some());
        // Every opening says it again (the file is still there), and the
        // copy is never registered by it.
        assert_eq!(index_folder(&lib).unwrap().len(), 1);
        assert_eq!(lib.summary().unwrap().assets, 2);
        // Copies that arrive together are one photograph: the first (in name
        // order) is added, the others are duplicates of it.
        let one = lib.directory.join("Photos/New_A.CR3");
        let two = lib.directory.join("Photos/New_B.CR3");
        fs::write(&one, b"a newly arrived photograph").unwrap();
        fs::copy(&one, &two).unwrap();
        let skipped = index_folder(&lib).unwrap();
        assert!(skipped.contains(&SkippedDuplicate {
            path: two.clone(),
            of: one.clone()
        }));
        assert!(lib.asset_at(&one).unwrap().is_some());
        assert!(lib.asset_at(&two).unwrap().is_none());
        // A session keeps every file of its folder.
        let temp2 = tempfile::tempdir().unwrap();
        let session = Library::create(temp2.path(), "Session", Mode::Session).unwrap();
        let a = session.directory.join("Capture/A.ARW");
        fs::write(&a, b"shot").unwrap();
        index_folder(&session).unwrap();
        fs::copy(&a, session.directory.join("Capture/B.ARW")).unwrap();
        assert!(index_folder(&session).unwrap().is_empty());
        assert_eq!(session.summary().unwrap().assets, 2);
    }

    /// DUPW: an unreadable sidecar keeps back only its own file. A second,
    /// byte-identical new file is a duplicate only of a photograph that was
    /// added, so with the first one left out it is added itself.
    #[test]
    fn an_unreadable_sidecar_of_the_first_copy_does_not_hide_the_second() {
        let temp = tempfile::tempdir().unwrap();
        let lib = Library::create(temp.path(), "Catalog", Mode::Catalog).unwrap();
        let one = lib.directory.join("Photos/New_A.CR3");
        let two = lib.directory.join("Photos/New_B.CR3");
        let three = lib.directory.join("Photos/New_C.CR3");
        fs::write(&one, b"a newly arrived photograph").unwrap();
        fs::copy(&one, &two).unwrap();
        fs::copy(&one, &three).unwrap();
        fs::write(one.with_extension("CR3.rrdata"), b"{ not json").unwrap();
        let skipped = index_folder(&lib).unwrap();
        // A is reported (logged) and left out; B is the photograph, C its copy.
        assert!(lib.asset_at(&one).unwrap().is_none());
        assert!(lib.asset_at(&two).unwrap().is_some());
        assert!(lib.asset_at(&three).unwrap().is_none());
        assert_eq!(
            skipped,
            vec![SkippedDuplicate {
                path: three.clone(),
                of: two.clone()
            }]
        );
        assert_eq!(lib.summary().unwrap().assets, 1);
    }

    #[test]
    fn sony_hif_is_discovered_in_import_and_indexed_as_a_session_image() {
        // Its dialog scan starts a capture-time generation (`CAPTURE_STATE`).
        let _serial = CAPTURE_STATE.lock().unwrap_or_else(|e| e.into_inner());
        let temp = tempfile::tempdir().unwrap();
        let lib = Library::create(temp.path(), "Sony HEIF", Mode::Session).unwrap();
        let capture = lib.directory.join("Capture");
        let images = [capture.join("A.HIF"), capture.join("B.hif")];
        for path in &images {
            rawtonic_fs::atomic_write(path, path.file_name().unwrap().as_encoded_bytes()).unwrap();
            assert!(!pair_raw(None).unwrap()(path), "{}", path.display());
        }

        let scan = tauri::async_runtime::block_on(session_ingest_scan(
            None,
            vec![capture.to_str().unwrap().to_owned()],
            None,
        ))
        .unwrap();
        let mut imported: Vec<_> = scan.files.into_iter().map(|file| file.path).collect();
        imported.sort();
        assert_eq!(imported, images);

        assert!(index_folder(&lib).unwrap().is_empty());
        assert_eq!(lib.summary().unwrap().assets, images.len());
        for path in &images {
            assert!(lib.asset_at(path).unwrap().is_some(), "{}", path.display());
        }
    }

    #[test]
    fn ingest_scan_marks_tiff_raw_by_content() {
        let _serial = CAPTURE_STATE.lock().unwrap_or_else(|e| e.into_inner());
        let temp = tempfile::tempdir().unwrap();
        let raw_tif = temp.path().join("A.TIF");
        let jpg = temp.path().join("A.JPG");
        let rgb_tif = temp.path().join("B.TIF");
        // Phase One IIQ TIFF header so `formats::is_raw_file` detects it by content.
        let mut iiq = b"II*\0\x10\0\0\0IIIICwaR".to_vec();
        iiq.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
        fs::write(&raw_tif, iiq).unwrap();
        image::RgbImage::new(2, 2)
            .save_with_format(&jpg, image::ImageFormat::Jpeg)
            .unwrap();
        image::RgbImage::new(2, 2)
            .save_with_format(&rgb_tif, image::ImageFormat::Tiff)
            .unwrap();

        let scan = tauri::async_runtime::block_on(session_ingest_scan(
            None,
            vec![temp.path().to_str().unwrap().to_owned()],
            None,
        ))
        .unwrap();
        let files: Vec<_> = scan.files.into_iter().map(|f| (f.path, f.is_raw)).collect();
        assert_eq!(files, [(jpg, false), (raw_tif, true), (rgb_tif, false)]);
    }

    /// Times the import scan on the folder in `INGEST_PREVIEW_DIR` (use copies
    /// on a card): `INGEST_MEASURE=scan` runs the command as the dialog does,
    /// `parts` the per-file steps one after another (content sniff of the
    /// file's first 32 bytes, size, medium, RAW test), each over all files.
    /// Run it once per process on a cold card (unmount and mount between);
    /// `cargo test -p rawtonic-app --release --lib times_import_scan --
    /// --ignored --nocapture`.
    #[test]
    #[ignore = "needs INGEST_PREVIEW_DIR"]
    fn times_import_scan() {
        let directory = std::env::var("INGEST_PREVIEW_DIR").expect("INGEST_PREVIEW_DIR");
        if std::env::var("INGEST_MEASURE").is_ok_and(|mode| mode == "scan") {
            let started = std::time::Instant::now();
            let scan =
                tauri::async_runtime::block_on(session_ingest_scan(None, vec![directory], None))
                    .unwrap();
            println!(
                "scan {} files in {:.1} ms",
                scan.files.len(),
                started.elapsed().as_secs_f64() * 1000.0
            );
            return;
        }
        let started = std::time::Instant::now();
        let (files, _) = rawtonic_ingest::batch::expand_sources(
            &[PathBuf::from(&directory)],
            |path| crate::formats::is_supported_image_file(path),
            SCAN_LIMIT,
        );
        println!(
            "walk {} files in {:.1} ms",
            files.len(),
            started.elapsed().as_secs_f64() * 1000.0
        );
        let mut sniff: Vec<f64> = Vec::new();
        for path in &files {
            let started = std::time::Instant::now();
            let _ = crate::formats::raster_content_type(path);
            sniff.push(started.elapsed().as_secs_f64() * 1000.0);
        }
        let step = |name: &str, run: &dyn Fn(&Path)| {
            let started = std::time::Instant::now();
            for path in &files {
                run(path);
            }
            println!(
                "{name}: all {:.1} ms",
                started.elapsed().as_secs_f64() * 1000.0
            );
        };
        step("metadata", &|path| {
            let _ = fs::metadata(path);
        });
        step("medium", &|path| {
            let _ = rawtonic_ingest::batch::source_medium(path);
        });
        step("is_raw_file (sniff cached)", &|path| {
            let _ = crate::formats::is_raw_file(path);
        });
        let mut by_extension: std::collections::BTreeMap<String, Vec<f64>> = Default::default();
        for (path, ms) in files.iter().zip(&sniff) {
            by_extension
                .entry(
                    path.extension()
                        .map(|e| e.to_string_lossy().to_uppercase())
                        .unwrap_or_default(),
                )
                .or_default()
                .push(*ms);
        }
        for (extension, mut times) in by_extension {
            times.sort_by(f64::total_cmp);
            println!(
                "sniff {extension}: {} files, median {:.2} ms, max {:.2} ms",
                times.len(),
                times[times.len() / 2],
                times[times.len() - 1]
            );
        }
        let total: f64 = sniff.iter().sum();
        let mut sorted = sniff.clone();
        sorted.sort_by(f64::total_cmp);
        println!(
            "sniff (first 32 bytes, cold): {} files, all {:.1} ms, median {:.2} ms, p90 {:.2} ms, max {:.2} ms",
            sorted.len(),
            total,
            sorted.get(sorted.len() / 2).copied().unwrap_or(0.0),
            sorted.get(sorted.len() * 9 / 10).copied().unwrap_or(0.0),
            sorted.last().copied().unwrap_or(0.0)
        );
    }

    #[test]
    fn a_former_output_folder_holds_no_session_photographs() {
        use rawtonic_catalog::session_folders::FolderRole;
        let temp = tempfile::tempdir().unwrap();
        let mut lib = Library::create(temp.path(), "Outputs", Mode::Session).unwrap();
        let delivered = lib.directory.join("Delivered");
        fs::create_dir(&delivered).unwrap();
        lib.set_session_folder(FolderRole::Output, &delivered)
            .unwrap();
        fs::write(delivered.join("Export.jpg"), "an export").unwrap();
        fs::write(lib.directory.join("Capture/A.ARW"), "fixture A").unwrap();
        // Elsewhere on the same drive: the session folder shares its volume
        // on macOS (`/var` is a link to `/private/var`).
        let share = lib.directory.join("../Share/Output");
        fs::create_dir_all(&share).unwrap();
        lib.set_session_folder(FolderRole::Output, &share).unwrap();
        assert_eq!(
            manifest_output(&lib),
            share.canonical().unwrap().to_str().unwrap()
        );

        let photos = session_photos(&lib).unwrap();
        assert_eq!(photos, vec![lib.directory.join("Capture/A.ARW")]);
        index_folder(&lib).unwrap();
        assert_eq!(lib.summary().unwrap().assets, 1);
        assert!(delivered.join("Export.jpg").is_file());
    }

    /// macOS's `._` companions (exFAT, network drives) and other hidden
    /// files are not photographs of the session.
    #[test]
    fn hidden_files_are_not_registered_as_photographs() {
        let temp = tempfile::tempdir().unwrap();
        let lib = Library::create(temp.path(), "Hidden", Mode::Session).unwrap();
        let day = lib.directory.join("Capture");
        fs::create_dir_all(day.join(".Spotlight-V100")).unwrap();
        fs::write(day.join("A.ARW"), "fixture A").unwrap();
        fs::write(day.join("._A.ARW"), "AppleDouble").unwrap();
        fs::write(day.join(".Spotlight-V100/B.JPG"), "fixture B").unwrap();

        index_folder(&lib).unwrap();
        assert_eq!(session_photos(&lib).unwrap(), vec![day.join("A.ARW")]);
        assert_eq!(lib.summary().unwrap().assets, 1);
    }

    /// A photograph renamed while the session was closed is followed with
    /// its edits when the session opens (its content hash is on record), not
    /// registered again unedited beside the missing original. Two files
    /// that both may be a missing photograph wait for Synchronize Folder; a
    /// copy of a photograph that is there is a photograph of the folder.
    #[test]
    fn a_photograph_renamed_while_closed_is_followed_by_its_content_hash() {
        let temp = tempfile::tempdir().unwrap();
        let lib = Library::create(temp.path(), "Renamed", Mode::Session).unwrap();
        let capture = lib.directory.join("Capture");
        for (name, seed) in [("A.ARW", 1u8), ("B.ARW", 2), ("C.ARW", 3)] {
            let mut bytes = vec![seed; 300_000];
            bytes[150_000] = seed + 1;
            fs::write(capture.join(name), bytes).unwrap();
        }
        index_folder(&lib).unwrap();
        let id = |name: &str| lib.asset_at(&capture.join(name)).unwrap().unwrap().id;
        let (a, b, c) = (id("A.ARW"), id("B.ARW"), id("C.ARW"));
        for id in [&a, &b] {
            let mut meta = lib.metadata(id).unwrap();
            meta.rating = 4;
            lib.set_metadata(id, &meta).unwrap();
        }
        lib.fill_all_checksums(&std::sync::atomic::AtomicBool::new(false))
            .unwrap();
        // While closed: A renamed and moved; B renamed with a copy beside
        // it (either may be B); C copied.
        fs::create_dir(capture.join("Day 2")).unwrap();
        fs::rename(capture.join("A.ARW"), capture.join("Day 2/A final.ARW")).unwrap();
        fs::rename(capture.join("B.ARW"), capture.join("B renamed.ARW")).unwrap();
        fs::copy(capture.join("B renamed.ARW"), capture.join("B copy.ARW")).unwrap();
        fs::copy(capture.join("C.ARW"), capture.join("C copy.ARW")).unwrap();

        index_folder(&lib).unwrap();
        let moved = lib
            .asset_at(&capture.join("Day 2/A final.ARW"))
            .unwrap()
            .unwrap();
        assert_eq!((moved.id.as_str(), moved.rating), (a.as_str(), 4));
        for name in ["B renamed.ARW", "B copy.ARW"] {
            assert!(
                lib.asset_at(&capture.join(name)).unwrap().is_none(),
                "{name}"
            );
        }
        assert_eq!(check_files(&lib).unwrap(), 1, "B waits for the user");
        assert_eq!(lib.asset(&b).unwrap().rating, 4);
        assert_ne!(id("C copy.ARW"), c);
        assert_eq!(lib.summary().unwrap().assets, 4);
        // Synchronize Folder offers B's choice.
        let plan = lib
            .scan_folder_sync(
                None,
                &rawtonic_catalog::folder_sync::SyncOptions {
                    accept: &|p| crate::formats::is_supported_image_file(p),
                    cancel: &std::sync::atomic::AtomicBool::new(false),
                    progress: &|_| {},
                },
            )
            .unwrap();
        assert_eq!(plan.contested.len(), 2, "{plan:#?}");
        assert!(plan.contested.iter().all(|f| f.moves[0].asset_id == b));
    }

    /// A crash or full disk while a session indexes new photographs leaves
    /// none of them half added (without the edits of their sidecars); the
    /// next open adds them complete.
    #[test]
    fn indexing_new_photographs_is_all_or_nothing_and_a_retry_completes_them() {
        let temp = tempfile::tempdir().unwrap();
        let lib = Library::create(temp.path(), "Atomic", Mode::Session).unwrap();
        let capture = lib.directory.join("Capture");
        fs::write(capture.join("A.ARW"), b"fixture A").unwrap();
        fs::write(
            capture.join("A.ARW.rrdata"),
            br#"{"rating":4,"tags":["user:pier"],"adjustments":{"exposure":1}}"#,
        )
        .unwrap();
        fs::write(capture.join("B.ARW"), b"fixture B").unwrap();
        fs::write(capture.join("B.xmp"), r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmp:Rating="2"/></rdf:RDF></x:xmpmeta>"#).unwrap();
        fs::write(capture.join("C.ARW"), b"fixture C").unwrap();
        lib.inject_write_failure("recipes").unwrap();
        assert!(index_folder(&lib).is_err());
        assert_eq!(lib.summary().unwrap().assets, 0);
        lib.clear_write_failures().unwrap();
        index_folder(&lib).unwrap();
        let a = lib.asset_at(&capture.join("A.ARW")).unwrap().unwrap();
        assert_eq!(a.rating, 4);
        assert_eq!(lib.metadata(&a.id).unwrap().keywords, ["pier"]);
        assert_eq!(
            lib.editor_state(&a.id).unwrap().unwrap()["adjustments"]["exposure"],
            1
        );
        assert_eq!(
            lib.asset_at(&capture.join("B.ARW"))
                .unwrap()
                .unwrap()
                .rating,
            2
        );
        assert_eq!(lib.summary().unwrap().assets, 3);
        let batch = lib.previous_import().unwrap().unwrap();
        assert_eq!(
            (batch.kind, batch.count),
            (rawtonic_catalog::ImportKind::Add, 3)
        );
        // Reopening adds nothing and starts no new batch.
        index_folder(&lib).unwrap();
        assert_eq!(lib.previous_import().unwrap().unwrap().id, batch.id);
        assert_eq!(fs::read(capture.join("A.ARW")).unwrap(), b"fixture A");
    }

    #[test]
    fn virtual_copies_stay_listed_and_editable_while_their_photograph_is_offline() {
        let temp = tempfile::tempdir().unwrap();
        let lib = Library::create(temp.path(), "Copies", Mode::Session).unwrap();
        let day = lib.directory.join("Capture");
        let source = day.join("A.ARW");
        fs::write(&source, b"copies fixture").unwrap();
        write_editor_sidecar(
            day.join("A.ARW.rrdata"),
            br#"{"version":1,"rating":3,"tags":[],"adjustments":{}}"#,
        )
        .unwrap();
        index_folder(&lib).unwrap();
        // A copy made before the library kept copies: only its sidecar.
        let old = day.join("A.ARW.0a0a0a.rrdata");
        fs::write(
            &old,
            br#"{"version":1,"rating":2,"tags":[],"adjustments":{}}"#,
        )
        .unwrap();
        // A copy made now is kept by the library as it is written.
        let new = day.join("A.ARW.b1b2b3.rrdata");
        write_editor_sidecar(
            &new,
            br#"{"version":1,"rating":4,"tags":[],"adjustments":{}}"#,
        )
        .unwrap();
        assert!(new.is_file());
        assert_eq!(
            copy_for_sidecar(&new),
            Some((source.clone(), "b1b2b3".to_string()))
        );
        assert_eq!(copy_for_sidecar(&day.join("A.ARW.rrdata")), None);
        // A folder listing finds the old one and the library keeps it too.
        adopt_virtual_copies(&[
            (source.clone(), "0a0a0a".into(), old.clone()),
            (source.clone(), "b1b2b3".into(), new.clone()),
        ]);
        let id = lib.asset_at(&source).unwrap().unwrap().id;
        assert_eq!(lib.copies(&id).unwrap(), ["0a0a0a", "b1b2b3"]);

        // The drive goes: photograph, sidecars and XMP with it.
        let away = temp.path().join("away");
        fs::create_dir_all(&away).unwrap();
        for entry in fs::read_dir(&day).unwrap().flatten() {
            fs::rename(entry.path(), away.join(entry.file_name())).unwrap();
        }
        lib.verify_paths().unwrap();
        let listed = offline_in_folder(&day, false);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].copies, ["0a0a0a", "b1b2b3"]);
        let files =
            crate::file_management::offline_image_files(listed, &crate::AppSettings::default());
        let shown: Vec<_> = files
            .iter()
            .map(|f| (f.path.clone(), f.is_virtual_copy, f.is_offline, f.rating))
            .collect();
        let path = source.to_string_lossy().into_owned();
        assert_eq!(
            shown,
            [
                (path.clone(), false, true, 3),
                (format!("{path}?vc=0a0a0a"), true, true, 2),
                (format!("{path}?vc=b1b2b3"), true, true, 4),
            ]
        );
        assert_eq!(
            offline_status(std::slice::from_ref(&source))[&source]
                .copies
                .len(),
            2
        );

        // Edited offline: the library keeps the edit, no file is written.
        write_editor_sidecar(
            &new,
            br#"{"version":1,"rating":1,"tags":[],"adjustments":{}}"#,
        )
        .unwrap();
        assert!(!new.exists());
        assert_eq!(read_editor_sidecar(&new).unwrap()["rating"], 1);

        // Back; a copy deleted from disk afterwards is forgotten.
        for entry in fs::read_dir(&away).unwrap().flatten() {
            fs::rename(entry.path(), day.join(entry.file_name())).unwrap();
        }
        check_files(&lib).unwrap();
        assert_eq!(
            read_editor_sidecar(&new),
            None,
            "online, the sidecar decides"
        );
        fs::remove_file(&old).unwrap();
        reconcile_copy(&old);
        assert_eq!(lib.copies(&id).unwrap(), ["b1b2b3"]);
        assert_eq!(fs::read(&source).unwrap(), b"copies fixture");
    }

    #[test]
    fn a_photograph_coming_back_gets_the_edits_made_while_it_was_offline() {
        let temp = tempfile::tempdir().unwrap();
        let lib = Library::create(temp.path(), "Back", Mode::Session).unwrap();
        let source = lib.directory.join("Capture/A.ARW");
        fs::write(&source, b"back fixture").unwrap();
        let sidecar = lib.directory.join("Capture/A.ARW.rrdata");
        write_editor_sidecar(&sidecar, br#"{"rating":2,"tags":[],"adjustments":{}}"#).unwrap();
        index_folder(&lib).unwrap();
        // The drive goes away (here: the file and its sidecars are moved off).
        let away = temp.path().join("away");
        fs::create_dir_all(&away).unwrap();
        fs::rename(&source, away.join("A.ARW")).unwrap();
        fs::rename(&sidecar, away.join("A.ARW.rrdata")).unwrap();
        fs::rename(source.with_extension("xmp"), away.join("A.xmp")).unwrap();
        assert_eq!(check_files(&lib).unwrap(), 1);
        // A renamed folder: its photograph lists under a missing folder.
        fs::rename(lib.directory.join("Capture"), lib.directory.join("Renamed")).unwrap();
        assert!(offline_in_folder(&lib.directory.join("Capture"), false)[0].folder_missing);
        fs::rename(lib.directory.join("Renamed"), lib.directory.join("Capture")).unwrap();
        write_editor_sidecar(&sidecar, br#"{"rating":5,"tags":[],"adjustments":{}}"#).unwrap();
        // It comes back with its old sidecar.
        fs::rename(away.join("A.ARW"), &source).unwrap();
        fs::rename(away.join("A.ARW.rrdata"), &sidecar).unwrap();
        fs::rename(away.join("A.xmp"), source.with_extension("xmp")).unwrap();
        assert_eq!(check_files(&lib).unwrap(), 0);
        let derived: Value = serde_json::from_slice(&fs::read(&sidecar).unwrap()).unwrap();
        assert_eq!(derived["rating"], 5);
        assert_eq!(fs::read(&source).unwrap(), b"back fixture");
        // Nothing came back the second time: nothing is rewritten.
        let before = fs::metadata(&sidecar).unwrap().modified().unwrap();
        assert_eq!(check_files(&lib).unwrap(), 0);
        assert_eq!(fs::metadata(&sidecar).unwrap().modified().unwrap(), before);
    }

    #[test]
    fn offline_photographs_keep_their_edits_listing_and_relink_without_stray_files() {
        let temp = tempfile::tempdir().unwrap();
        let lib = Library::create(temp.path(), "Offline", Mode::Session).unwrap();
        let day = lib.directory.join("Capture/Day 1");
        fs::create_dir_all(&day).unwrap();
        let source = day.join("A.ARW");
        fs::write(&source, b"offline fixture").unwrap();
        let sidecar = day.join("A.ARW.rrdata");
        write_editor_sidecar(
            &sidecar,
            br#"{"rating":3,"tags":[],"adjustments":{"exposure":1}}"#,
        )
        .unwrap();
        index_folder(&lib).unwrap();

        // The file leaves the session in Finder, with its sidecars.
        let away = temp.path().join("away");
        fs::create_dir_all(&away).unwrap();
        fs::rename(&source, away.join("A.ARW")).unwrap();
        fs::rename(&sidecar, away.join("A.ARW.rrdata")).unwrap();
        fs::rename(day.join("A.xmp"), away.join("A.xmp")).unwrap();
        lib.verify_paths().unwrap();

        // Still read from the library and listed in its folder and albums.
        let state = read_editor_sidecar(&sidecar).unwrap();
        assert_eq!(state["rating"], 3);
        let listed = offline_in_folder(&day, false);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].path, source);
        assert!(!listed[0].folder_missing, "Day 1 is still there");
        assert_eq!(offline_in_folder(&lib.directory, true).len(), 1);
        assert!(offline_status(std::slice::from_ref(&source)).contains_key(&source));
        assert!(offline_status(&[day.join("Unknown.ARW")]).is_empty());
        assert!(registered_mtime(&source).is_some_and(|t| t > 0));
        let mut visited = Vec::new();
        visit_editor_sidecars(std::slice::from_ref(&source), |path, _, state| {
            visited.push((path.to_path_buf(), state.map(|s| s["rating"].clone())));
        });
        assert_eq!(visited, [(source.clone(), Some(serde_json::json!(3)))]);

        // Edited on its preview: the library keeps it, nothing is written
        // beside the missing file.
        write_editor_sidecar(
            &sidecar,
            br#"{"rating":5,"tags":[],"adjustments":{"exposure":2}}"#,
        )
        .unwrap();
        assert!(!sidecar.exists());
        assert!(!source.with_extension("xmp").exists());
        assert_eq!(read_editor_sidecar(&sidecar).unwrap()["rating"], 5);

        // Back into the session under another folder: relinked, the derived
        // sidecar follows; the original is untouched.
        let back = lib.directory.join("Selects/A.ARW");
        fs::rename(away.join("A.ARW"), &back).unwrap();
        let asset = lib.asset_at(&source).unwrap().unwrap();
        let report = lib.relink(&asset.id, &back, false).unwrap();
        after_relink(&lib, &report);
        assert_eq!(fs::read(&back).unwrap(), b"offline fixture");
        let derived: Value =
            serde_json::from_slice(&fs::read(lib.directory.join("Selects/A.ARW.rrdata")).unwrap())
                .unwrap();
        assert_eq!(derived["adjustments"]["exposure"], 2);
        assert!(offline_in_folder(&lib.directory, true).is_empty());
    }

    #[test]
    fn reindex_adopts_late_sidecars_discovers_new_sources_and_keeps_saved_clears() {
        let temp = tempfile::tempdir().unwrap();
        let lib = Library::create(temp.path(), "Reindex", Mode::Session).unwrap();
        let source = lib.directory.join("Capture/existing.arw");
        fs::write(&source, b"existing fixture").unwrap();
        index_folder(&lib).unwrap();
        let existing = lib.asset_at(&source).unwrap().unwrap();
        let sidecar = source.with_file_name("existing.arw.rrdata");
        fs::write(
            &sidecar,
            br#"{"rating":4,"tags":["late"],"adjustments":{"exposure":1}}"#,
        )
        .unwrap();
        index_folder(&lib).unwrap();
        assert_eq!(lib.asset_at(&source).unwrap().unwrap().id, existing.id);
        assert_eq!(lib.metadata(&existing.id).unwrap().rating, 4);

        let cleared = serde_json::json!({"rating":0,"tags":[],"adjustments":{}});
        lib.save_editor_state(&existing.id, &cleared).unwrap();
        let saved = lib.editor_state(&existing.id).unwrap();
        let version = lib.primary_version(&existing.id).unwrap();
        let recipe = lib.recipe(&version).unwrap();
        fs::write(
            &sidecar,
            br#"{"rating":5,"tags":["stale"],"adjustments":{"exposure":2}}"#,
        )
        .unwrap();
        let new_source = lib.directory.join("Capture/new.arw");
        fs::write(&new_source, b"new fixture").unwrap();
        index_folder(&lib).unwrap();
        assert!(lib.asset_at(&new_source).unwrap().is_some());
        assert_eq!(lib.summary().unwrap().assets, 2);
        assert_eq!(lib.editor_state(&existing.id).unwrap(), saved);
        assert_eq!(lib.recipe(&version).unwrap(), recipe);
        assert_eq!(fs::read(source).unwrap(), b"existing fixture");
        assert_eq!(fs::read(new_source).unwrap(), b"new fixture");
    }

    #[test]
    fn iptc_fields_apply_to_a_selection_reach_the_xmp_and_unknown_ones_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::create(&dir.path().join("Job"), "Job", Mode::Session).unwrap();
        let photo = lib.directory.join("Capture/A.ARW");
        fs::write(&photo, b"a").unwrap();
        lib.add_asset(&photo).unwrap();
        let path = photo.to_string_lossy().into_owned();
        let mut update = TextMetadataUpdate::default();
        update.iptc.insert("city".into(), " Ascona ".into());
        update
            .iptc
            .insert("creatorEmail".into(), "n@example.org".into());
        let written = write_text_metadata(&lib, vec![path.clone()], &update).unwrap();
        assert_eq!(
            written[&path].iptc.get("city").map(String::as_str),
            Some("Ascona")
        );
        let xmp = fs::read_to_string(photo.with_extension("xmp")).unwrap();
        assert!(
            xmp.contains("<photoshop:City>Ascona</photoshop:City>"),
            "{xmp}"
        );
        assert!(xmp.contains("<Iptc4xmpCore:CiEmailWork>n@example.org</Iptc4xmpCore:CiEmailWork>"));
        // The frontend reads them flat beside the title.
        let json = serde_json::to_value(&written[&path]).unwrap();
        assert_eq!(json["city"], "Ascona");
        let mut extension = TextMetadataUpdate::default();
        extension
            .iptc
            .insert("personInImage".into(), "Person A\nPerson B".into());
        extension.iptc.insert("event".into(), "Event".into());
        write_text_metadata(&lib, vec![path.clone()], &extension).unwrap();
        extension.iptc.insert("personInImage".into(), String::new());
        extension.iptc.insert("city".into(), String::new());
        write_text_metadata(&lib, vec![path.clone()], &extension).unwrap();
        let read =
            rawtonic_metadata::read_xmp(&fs::read_to_string(photo.with_extension("xmp")).unwrap())
                .unwrap()
                .0;
        assert!(!read.iptc.contains_key("personInImage"));
        assert!(!read.iptc.contains_key("city"));
        assert_eq!(read.iptc["event"], "Event");
        let mut bad = TextMetadataUpdate::default();
        bad.iptc.insert("nonsense".into(), "x".into());
        assert!(write_text_metadata(&lib, vec![path], &bad).is_err());
    }

    #[test]
    fn a_title_keeps_the_rating_label_keywords_and_look_of_an_edit_only_beside_the_photo() {
        let temp = tempfile::tempdir().unwrap();
        let lib = Library::create(temp.path(), "Text", Mode::Session).unwrap();
        let source = lib.directory.join("Capture/e.arw");
        fs::write(&source, b"original").unwrap();
        let id = lib.add_asset(&source).unwrap().id;
        let source = source.canonical().unwrap();
        // An edit that appeared beside it after it was registered.
        fs::write(
            source.with_file_name("e.arw.rrdata"),
            br#"{"version":1,"rating":3,"tags":["color:red","user:Harbour"],"adjustments":{"exposure":1.25}}"#,
        )
        .unwrap();
        let update = TextMetadataUpdate {
            title: Some("Evening".into()),
            ..Default::default()
        };
        write_text_metadata(&lib, vec![source.to_string_lossy().into_owned()], &update).unwrap();
        let meta = lib.metadata(&id).unwrap();
        assert_eq!(meta.title, "Evening");
        assert_eq!(
            (meta.rating, meta.label.as_str(), meta.keywords.clone()),
            (3, "Red", vec!["Harbour".to_string()]),
            "what the photo showed"
        );
        let state = lib.editor_state(&id).unwrap().unwrap();
        assert_eq!(state["adjustments"]["exposure"], 1.25);
        assert_eq!(fs::read(&source).unwrap(), b"original");
    }

    #[test]
    fn text_metadata_applies_to_a_selection_and_reaches_xmp() {
        let temp = tempfile::tempdir().unwrap();
        let lib = Library::create(temp.path(), "Text", Mode::Session).unwrap();
        let mut paths = Vec::new();
        for name in ["a", "b"] {
            let source = lib.directory.join(format!("Capture/{name}.arw"));
            fs::write(&source, b"original").unwrap();
            lib.add_asset(&source).unwrap();
            paths.push(source.to_string_lossy().into_owned());
        }
        let first = TextMetadataUpdate {
            title: Some(" Harbour ".into()),
            creator: Some("N. F.".into()),
            ..Default::default()
        };
        write_text_metadata(&lib, paths.clone(), &first).unwrap();
        // A second update keeps fields it does not name; a virtual copy
        // resolves to its original.
        let copy = format!("{}?vc=abc123", paths[1]);
        let second = TextMetadataUpdate {
            copyright: Some("© 2026".into()),
            ..Default::default()
        };
        let written = write_text_metadata(&lib, vec![copy.clone()], &second).unwrap();
        assert_eq!(written[&copy].title, "Harbour");
        assert_eq!(written[&copy].copyright, "© 2026");
        let read = read_text_metadata(&lib, paths.clone()).unwrap();
        assert_eq!(read[&paths[0]].copyright, "");
        assert_eq!(read[&paths[1]].creator, "N. F.");
        let xmp = fs::read_to_string(Path::new(&paths[1]).with_extension("xmp")).unwrap();
        let (meta, _) = rawtonic_metadata::read_xmp(&xmp).unwrap();
        assert_eq!(
            (meta.title.as_str(), meta.copyright.as_str()),
            ("Harbour", "© 2026")
        );
        assert_eq!(fs::read(&paths[1]).unwrap(), b"original");
        // Nothing changes when one path of the selection is unknown.
        let unknown = lib.directory.join("Capture/unknown.arw");
        let error = write_text_metadata(
            &lib,
            vec![paths[0].clone(), unknown.to_string_lossy().into_owned()],
            &TextMetadataUpdate {
                title: Some("Changed".into()),
                ..Default::default()
            },
        );
        assert!(error.is_err());
        assert_eq!(
            read_text_metadata(&lib, paths.clone()).unwrap()[&paths[0]].title,
            "Harbour"
        );
    }

    #[test]
    fn exports_carry_session_creator_copyright_and_description() {
        let temp = tempfile::tempdir().unwrap();
        let lib = Library::create(temp.path(), "Export", Mode::Session).unwrap();
        let source = lib.directory.join("Capture/photo.jpg");
        let encode = || {
            let mut bytes = Vec::new();
            image::DynamicImage::new_rgb8(8, 8)
                .write_to(&mut io::Cursor::new(&mut bytes), image::ImageFormat::Jpeg)
                .unwrap();
            bytes
        };
        fs::write(&source, encode()).unwrap();
        let asset = lib.add_asset(&source).unwrap();
        let path = source.to_string_lossy().into_owned();
        // The metadata sources the app's export passes (EXIF cache, catalog).
        let app_export_metadata = |path: &str| {
            let source = Path::new(path);
            crate::exif_processing::export_metadata_with(
                path,
                "jpeg",
                rawtonic_engine::output_color_space::OutputColorSpace::Srgb,
                true,
                false,
                false,
                8,
                8,
                false,
                &|| crate::exif_processing::read_rrexif_sidecar(source),
                &|| catalog_metadata(source),
            )
        };
        let exported = |path: &str| {
            let mut bytes = encode();
            let metadata = app_export_metadata(path).unwrap();
            crate::exif_processing::embed_export_metadata(&mut bytes, "jpeg", &metadata).unwrap();
            let exif = exif::Reader::new()
                .read_from_container(&mut io::Cursor::new(&bytes))
                .unwrap();
            [
                exif::Tag::Artist,
                exif::Tag::Copyright,
                exif::Tag::ImageDescription,
            ]
            .map(|tag| {
                exif.get_field(tag, exif::In::PRIMARY)
                    .map(|f| f.display_value().to_string().trim_matches('"').to_string())
            })
        };
        assert_eq!(exported(&path), [None, None, None]);
        write_text_metadata(
            &lib,
            vec![path.clone()],
            &TextMetadataUpdate {
                title: Some("Pier".into()),
                description: Some("Evening at the pier".into()),
                creator: Some("N. F.".into()),
                copyright: Some("© 2026 N. F.".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let [artist, copyright, description] = exported(&path);
        assert_eq!(artist.as_deref(), Some("N. F."));
        assert!(copyright.unwrap().contains("2026 N. F."));
        assert_eq!(description.as_deref(), Some("Evening at the pier"));
        assert_eq!(lib.metadata(&asset.id).unwrap().title, "Pier");
        // The same fields, with the title, travel in the embedded XMP packet.
        let xmp = app_export_metadata(&path).unwrap().xmp.unwrap();
        let (read, _) = rawtonic_metadata::read_xmp(&xmp).unwrap();
        assert_eq!(
            (read.title.as_str(), read.creator.as_str()),
            ("Pier", "N. F.")
        );
        assert!(xmp.contains(crate::exif_processing::SOFTWARE));
    }

    /// G42 from the Metadata tool to the file: a creator and copyright the
    /// camera wrote and import copied into the library, cleared there, are
    /// not exported again from the camera's EXIF, and not named again.
    #[test]
    fn a_creator_and_copyright_cleared_in_the_library_stay_out_of_exports() {
        use little_exif::exif_tag::ExifTag;
        let temp = tempfile::tempdir().unwrap();
        let lib = Library::create(temp.path(), "Cleared", Mode::Session).unwrap();
        let source = lib.directory.join("Capture/camera.jpg");
        let mut bytes = Vec::new();
        image::DynamicImage::new_rgb8(8, 8)
            .write_to(&mut io::Cursor::new(&mut bytes), image::ImageFormat::Jpeg)
            .unwrap();
        let mut exif = little_exif::metadata::Metadata::new();
        exif.set_tag(ExifTag::Artist("Camera Artist".into()));
        exif.set_tag(ExifTag::Copyright("Camera Copyright".into()));
        crate::exif_processing::embed_export_metadata(
            &mut bytes,
            "jpeg",
            &crate::exif_processing::ExportMetadata {
                exif,
                xmp: None,
                generated: false,
            },
        )
        .unwrap();
        fs::write(&source, &bytes).unwrap();
        let asset = lib.add_asset(&source).unwrap();
        let path = source.to_string_lossy().into_owned();
        let rights = || {
            let source = Path::new(&path);
            let metadata = crate::exif_processing::export_metadata_with(
                &path,
                "jpeg",
                rawtonic_engine::output_color_space::OutputColorSpace::Srgb,
                true,
                false,
                false,
                8,
                8,
                false,
                &|| crate::exif_processing::read_rrexif_sidecar(source),
                &|| catalog_metadata(source),
            )
            .unwrap();
            let mut found = (None, None);
            for ifd in metadata.exif.get_ifds() {
                for tag in ifd.get_tags() {
                    match tag {
                        ExifTag::Artist(text) => found.0 = Some(text.clone()),
                        ExifTag::Copyright(text) => found.1 = Some(text.clone()),
                        _ => {}
                    }
                }
            }
            let capture =
                crate::export_processing::naming_capture(source, catalog_metadata(source).as_ref());
            (found, (capture.creator, capture.copyright))
        };
        let camera = |text: &str| Some(text.to_string());
        // Registered, the fields as import left them (here empty): the
        // camera's values apply, in the file and in names.
        assert_eq!(
            rights(),
            (
                (camera("Camera Artist"), camera("Camera Copyright")),
                (camera("Camera Artist"), camera("Camera Copyright"))
            )
        );
        // Import copied them once; the user clears the copyright.
        write_text_metadata(
            &lib,
            vec![path.clone()],
            &TextMetadataUpdate {
                creator: Some("Camera Artist".into()),
                copyright: Some("Camera Copyright".into()),
                ..Default::default()
            },
        )
        .unwrap();
        write_text_metadata(
            &lib,
            vec![path.clone()],
            &TextMetadataUpdate {
                copyright: Some(String::new()),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(lib.metadata(&asset.id).unwrap().rights_cleared.copyright);
        assert_eq!(
            rights(),
            (
                (camera("Camera Artist"), None),
                (camera("Camera Artist"), None)
            )
        );
    }

    #[test]
    fn albums_from_a_selection_resolve_virtual_copies_and_list_their_photographs() {
        use tauri::async_runtime::block_on;
        let temp = tempfile::tempdir().unwrap();
        let lib = Library::create(temp.path(), "Albums", Mode::Session).unwrap();
        let directory = lib.directory.to_string_lossy().into_owned();
        let mut paths = Vec::new();
        for name in ["b", "a"] {
            let source = lib.directory.join(format!("Capture/{name}.arw"));
            fs::write(&source, b"original").unwrap();
            lib.add_asset(&source).unwrap();
            paths.push(source.to_string_lossy().into_owned());
        }
        drop(lib);
        let selection = vec![
            paths[0].clone(),
            format!("{}?vc=abc123", paths[0]),
            paths[1].clone(),
        ];
        let album = block_on(session_create_album(
            directory.clone(),
            "Picks".into(),
            selection,
            None,
            None,
        ))
        .unwrap();
        // A group holds albums: the selection is not added to it.
        let group = block_on(session_create_album(
            directory.clone(),
            "Client".into(),
            paths.clone(),
            Some("group".into()),
            None,
        ))
        .unwrap();
        assert_eq!((group.kind.as_str(), group.count), ("group", 0));
        block_on(session_move_album(
            directory.clone(),
            album.id.clone(),
            Some(group.id.clone()),
            0,
        ))
        .unwrap();
        let moved = block_on(session_albums(directory.clone())).unwrap();
        assert_eq!(
            moved.iter().find(|a| a.id == album.id).unwrap().parent,
            Some(group.id.clone())
        );
        block_on(session_delete_album(directory.clone(), group.id.clone())).unwrap();
        let album = block_on(session_create_album(
            directory.clone(),
            "Picks".into(),
            vec![paths[0].clone(), paths[1].clone()],
            None,
            None,
        ))
        .unwrap();
        assert_eq!(album.count, 2);
        let listed = block_on(session_album_paths(directory.clone(), album.id.clone())).unwrap();
        assert_eq!(
            listed
                .iter()
                .map(|p| p.file_name().unwrap().to_owned())
                .collect::<Vec<_>>(),
            ["a.arw", "b.arw"]
        );
        // An unregistered photograph rejects the whole request.
        let outside = temp.path().join("Capture/outside.arw");
        fs::write(&outside, b"x").unwrap();
        let mixed = vec![paths[0].clone(), outside.to_string_lossy().into_owned()];
        assert!(
            block_on(session_album_remove(
                directory.clone(),
                album.id.clone(),
                mixed
            ))
            .is_err()
        );
        block_on(session_album_remove(
            directory.clone(),
            album.id.clone(),
            vec![paths[1].clone()],
        ))
        .unwrap();
        block_on(session_rename_album(
            directory.clone(),
            album.id.clone(),
            "Final".into(),
        ))
        .unwrap();
        let albums = block_on(session_albums(directory.clone())).unwrap();
        assert_eq!((albums[0].name.as_str(), albums[0].count), ("Final", 1));
        block_on(session_delete_album(directory.clone(), album.id)).unwrap();
        assert!(block_on(session_albums(directory)).unwrap().is_empty());
        assert_eq!(fs::read(&paths[0]).unwrap(), b"original");
    }

    #[test]
    fn outputs_with_a_bare_file_name_are_written_into_the_current_folder() {
        assert_eq!(
            rawtonic_export::output::output_folder(Path::new("out.jpg")),
            Some(Path::new("."))
        );
        assert_eq!(
            rawtonic_export::output::output_folder(Path::new("a/out.jpg")),
            Some(Path::new("a"))
        );
        assert_eq!(rawtonic_export::output::output_folder(Path::new("/")), None);
    }

    /// UXR3 D2 review round 1: Undo of an import puts a photograph back to
    /// no edit and default metadata; its derived sidecar must not keep
    /// showing the imported rating in listings.
    #[test]
    fn rederive_brings_a_sidecar_back_to_no_edit() {
        let temp = tempfile::tempdir().unwrap();
        let lib = Library::create(temp.path(), "Undo", Mode::Catalog).unwrap();
        let source = temp.path().join("Shoot/a.arw");
        fs::create_dir_all(source.parent().unwrap()).unwrap();
        fs::write(&source, b"original").unwrap();
        let asset = lib.add_asset(&source).unwrap();
        let mut rated = lib.metadata(&asset.id).unwrap();
        rated.rating = 4;
        lib.set_metadata(&asset.id, &rated).unwrap();
        rederive(&lib, &asset.id);
        let sidecar = source.with_file_name("a.arw.rrdata");
        let read = || -> Value { serde_json::from_slice(&fs::read(&sidecar).unwrap()).unwrap() };
        assert_eq!(read()["rating"], 4);
        let mut cleared = rated.clone();
        cleared.rating = 0;
        lib.set_metadata(&asset.id, &cleared).unwrap();
        rederive(&lib, &asset.id);
        assert_eq!(read()["rating"], 0);
        assert!(read()["adjustments"].is_null());
        assert_eq!(fs::read(&source).unwrap(), b"original");
    }

    #[test]
    fn initial_xmp_label_survives_editor_adoption() {
        let temp = tempfile::tempdir().unwrap();
        let lib = Library::create(temp.path(), "Labels", Mode::Session).unwrap();
        let source = lib.directory.join("Capture/chart.arw");
        fs::write(&source, b"original").unwrap();
        let asset = lib.add_asset(&source).unwrap();
        fs::write(source.with_extension("xmp"), r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmp:Label="Red" xmp:Rating="3"/></rdf:RDF></x:xmpmeta>"#).unwrap();
        index_folder(&lib).unwrap();
        let metadata = lib.metadata(&asset.id).unwrap();
        assert_eq!(metadata.label, "Red");
        assert_eq!(metadata.rating, 3);
        assert_eq!(
            lib.editor_state(&asset.id).unwrap().unwrap()["tags"],
            serde_json::json!(["color:red"])
        );
        assert_eq!(fs::read(source).unwrap(), b"original");
    }

    #[tokio::test]
    async fn reopening_unedited_flagged_assets_does_not_adopt_conflicting_xmp() {
        let temp = tempfile::tempdir().unwrap();
        let lib = Library::create(temp.path(), "Pending flags", Mode::Session).unwrap();
        let source = lib.directory.join("Capture/chart.arw");
        fs::write(&source, b"original").unwrap();
        let asset = lib.add_asset(&source).unwrap();
        assert!(!lib.metadata_initialized(&asset.id).unwrap());
        let path = source.to_string_lossy().into_owned();
        let directory = lib.directory.to_string_lossy().into_owned();
        session_set_flag(directory.clone(), vec![path.clone()], 1)
            .await
            .unwrap();
        let xmp_path = source.with_extension("xmp");
        // A valid external edit retains the old flag while changing the digest.
        let external = format!(
            "{}<!-- external edit -->",
            fs::read_to_string(&xmp_path).unwrap()
        );
        fs::write(&xmp_path, &external).unwrap();
        session_set_flag(directory, vec![path], 0).await.unwrap();
        assert!(lib.metadata_initialized(&asset.id).unwrap());
        assert!(lib.editor_state(&asset.id).unwrap().is_none());
        assert_eq!(lib.summary().unwrap().xmp_pending, 1);
        index_folder(&lib).unwrap();
        assert_eq!(lib.metadata(&asset.id).unwrap().flag, 0);
        assert_eq!(lib.summary().unwrap().xmp_pending, 1);
        assert_eq!(fs::read_to_string(xmp_path).unwrap(), external);
        assert_eq!(fs::read(source).unwrap(), b"original");
    }

    /// The flag bar reads this before it offers Pick and Reject: only the
    /// photographs the library holds (a copy as its photograph) can be
    /// flagged, and the bar asks about everything it would act on (B6USEW12).
    #[tokio::test]
    async fn only_photographs_the_library_holds_can_be_flagged() {
        let temp = tempfile::tempdir().unwrap();
        let lib = Library::create(temp.path(), "Culling", Mode::Session).unwrap();
        let source = lib.directory.join("Capture/chart.arw");
        let elsewhere = lib.directory.join("Capture/other.arw");
        let outside = temp.path().join("outside.arw");
        for file in [&source, &elsewhere, &outside] {
            fs::write(file, b"original").unwrap();
        }
        let asset = lib.add_asset(&source).unwrap();
        lib.save_copy_state(&asset.id, "abc123", &serde_json::json!({"rating": 0}))
            .unwrap();
        let directory = lib.directory.to_string_lossy().into_owned();
        let has = |paths: Vec<String>| {
            let directory = directory.clone();
            async move { session_has_assets(directory, paths).await.unwrap() }
        };
        let path = source.to_string_lossy().into_owned();
        let copy = format!("{path}?vc=abc123");
        let unrelated = elsewhere.to_string_lossy().into_owned();
        let away = outside.to_string_lossy().into_owned();
        assert!(has(vec![path.clone()]).await);
        assert!(has(vec![copy.clone()]).await);
        assert!(has(vec![path.clone(), copy]).await);
        assert!(!has(vec![unrelated.clone()]).await);
        assert!(!has(vec![away]).await);
        assert!(!has(vec![format!("{unrelated}?vc=abc123")]).await);
        // One the library does not hold decides the whole selection.
        assert!(!has(vec![path, unrelated]).await);
    }

    #[tokio::test]
    async fn flag_batch_rejects_unregistered_sources_and_deduplicates_virtual_copies() {
        let temp = tempfile::tempdir().unwrap();
        let lib = Library::create(temp.path(), "Culling", Mode::Session).unwrap();
        let source = lib.directory.join("Capture/chart.arw");
        let unregistered = lib.directory.join("Capture/unregistered.arw");
        fs::write(&source, b"original").unwrap();
        fs::write(&unregistered, b"unregistered original").unwrap();
        let asset = lib.add_asset(&source).unwrap();
        let directory = lib.directory.to_string_lossy().into_owned();
        let path = source.to_string_lossy().into_owned();
        assert!(
            session_set_flag(
                directory.clone(),
                vec![path.clone(), unregistered.to_string_lossy().into_owned()],
                1
            )
            .await
            .is_err()
        );
        assert_eq!(lib.metadata(&asset.id).unwrap().flag, 0);
        assert!(lib.asset_at(&unregistered).unwrap().is_none());
        // A virtual copy's flag is its own (as in Lightroom); one named
        // twice is set once.
        lib.save_copy_state(&asset.id, "abc123", &serde_json::json!({"rating": 0}))
            .unwrap();
        let copy = format!("{path}?vc=abc123");
        let changed = session_set_flag(
            directory.clone(),
            vec![path.clone(), copy.clone(), copy.clone()],
            1,
        )
        .await
        .unwrap();
        assert_eq!(changed.len(), 2);
        assert!(changed.iter().any(|c| c.path == copy));
        assert!(
            changed
                .iter()
                .all(|c| c.after == crate::file_management::CullingValue::Flag(1))
        );
        let rejected = session_set_flag(directory.clone(), vec![copy.clone()], -1)
            .await
            .unwrap();
        assert_eq!(
            (rejected.len(), rejected[0].path.as_str()),
            (1, copy.as_str())
        );
        assert_eq!(
            session_flags(directory.clone()).await.unwrap(),
            std::collections::HashMap::from([(source.clone(), 1), (PathBuf::from(&copy), -1)])
        );
        // A copy the library does not know (no sidecar either) changes nothing.
        assert!(
            session_set_flag(
                directory.clone(),
                vec![path.clone(), format!("{path}?vc=fff999")],
                0
            )
            .await
            .is_err()
        );
        assert_eq!(lib.metadata(&asset.id).unwrap().flag, 1);
        assert_eq!(fs::read(source).unwrap(), b"original");
        assert_eq!(fs::read(unregistered).unwrap(), b"unregistered original");
    }

    #[test]
    fn managed_edits_have_one_xmp_writer() {
        let temp = tempfile::tempdir().unwrap();
        let lib = Library::create(temp.path(), "XMP bridge", Mode::Session).unwrap();
        let source = temp.path().join("Capture/chart.jpg");
        fs::write(&source, b"synthetic source").unwrap();
        let sidecar = source.with_file_name("chart.jpg.rrdata");
        let state = serde_json::json!({"rating":4,"tags":["test"],"adjustments":{"exposure":0.5}});
        write_editor_sidecar(&sidecar, serde_json::to_vec(&state).unwrap()).unwrap();
        let xmp = source.with_extension("xmp");
        let saved = fs::read(&xmp).unwrap();
        let metadata = crate::exif_processing::load_sidecar(&sidecar);
        crate::file_management::sync_metadata_to_xmp(&source, &metadata, true);
        assert_eq!(saved, fs::read(&xmp).unwrap());
        assert_eq!(lib.summary().unwrap().xmp_pending, 0);
        assert_eq!(read_editor_sidecar(&sidecar).unwrap()["rating"], 4);
        assert_eq!(fs::read(&source).unwrap(), b"synthetic source");
    }

    #[test]
    fn rendered_output_never_replaces_an_existing_file() {
        let temp = tempfile::tempdir().unwrap();
        let output = temp.path().join("original.png");
        fs::write(&output, b"existing original").unwrap();
        assert!(write_new_output(&output, b"replacement").is_err());
        assert_eq!(fs::read(&output).unwrap(), b"existing original");
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
    }

    /// Only the file's time changes (`touch`, a copy without times, a cloud
    /// mount rounding times): the photograph is the same bytes, so saving
    /// keeps working, the edit stays on its asset and nothing is registered
    /// again.
    #[test]
    fn a_file_whose_only_change_is_its_time_keeps_its_edit_and_asset() {
        let temp = tempfile::tempdir().unwrap();
        let lib = Library::create(temp.path(), "Touch", Mode::Session).unwrap();
        let source = lib.directory.join("Capture/A.ARW");
        fs::write(&source, b"touch fixture").unwrap();
        let sidecar = lib.directory.join("Capture/A.ARW.rrdata");
        write_editor_sidecar(
            &sidecar,
            br#"{"rating":2,"tags":[],"adjustments":{"exposure":1}}"#,
        )
        .unwrap();
        index_folder(&lib).unwrap();
        let id = lib.asset_at(&source).unwrap().unwrap().id;
        assert!(!note_file_opened(&source));

        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(3 * 3600);
        fs::File::options()
            .write(true)
            .open(&source)
            .unwrap()
            .set_modified(later)
            .unwrap();

        write_editor_sidecar(
            &sidecar,
            br#"{"rating":4,"tags":[],"adjustments":{"exposure":2}}"#,
        )
        .expect("saving after a time-only change");
        index_folder(&lib).unwrap();
        assert_eq!(check_files(&lib).unwrap(), 0);
        let kept = lib.asset_at(&source).unwrap().unwrap();
        assert_eq!(kept.id, id, "same asset");
        assert_eq!(
            lib.assets(None).unwrap().len(),
            1,
            "nothing registered again"
        );
        let state = read_editor_sidecar(&sidecar).unwrap();
        assert_eq!(state["adjustments"]["exposure"], 2);
        assert_eq!(state["rating"], 4);
    }

    /// An export queued for a photograph is pinned to the file the user saw:
    /// reopening the replaced photograph later does not make the new file
    /// pass for it. A snapshot an earlier build kept has no identity.
    #[test]
    fn a_queued_export_is_pinned_to_the_file_it_was_queued_for() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("Q.ARW");
        fs::write(&source, b"queued image A").unwrap();
        note_file_opened(&source);
        let identity = source_identity(&source).unwrap();
        assert!(file_is(&source, &identity));

        fs::write(temp.path().join(".incoming"), b"another image").unwrap();
        fs::rename(temp.path().join(".incoming"), &source).unwrap();
        assert!(!file_is(&source, &identity));
        // Reopened: the open record moves on, the queued job's pin does not.
        assert!(note_file_opened(&source));
        assert!(!file_is(&source, &identity));
        assert_ne!(source_identity(&source).unwrap(), identity);

        let older: crate::export_processing::PinnedPhoto =
            serde_json::from_str(r#"{"adjustments":{},"metadata":null}"#).unwrap();
        assert_eq!(older.source_identity, None);
    }

    /// A sync tool replaces the open photograph's file by another image
    /// with the same name (atomic rename). Saving an edit made on the old
    /// image must not be written onto the new file as its edit: the save is
    /// refused (the user is told), the library keeps the old edit.
    #[test]
    fn an_edit_of_a_replaced_file_is_not_saved_onto_the_new_file() {
        let temp = tempfile::tempdir().unwrap();
        let lib = Library::create(temp.path(), "Replaced", Mode::Session).unwrap();
        let source = lib.directory.join("Capture/A.ARW");
        fs::write(&source, b"original image A").unwrap();
        let sidecar = lib.directory.join("Capture/A.ARW.rrdata");
        write_editor_sidecar(
            &sidecar,
            br#"{"rating":2,"tags":[],"adjustments":{"exposure":1}}"#,
        )
        .unwrap();
        index_folder(&lib).unwrap();
        assert!(!note_file_opened(&source));

        let incoming = lib.directory.join("Capture/.incoming");
        fs::write(&incoming, b"a different image entirely, longer").unwrap();
        fs::rename(&incoming, &source).unwrap();

        let saved = write_editor_sidecar(
            &sidecar,
            br#"{"rating":5,"tags":[],"adjustments":{"exposure":3}}"#,
        );
        assert!(saved.is_err(), "the edit of image A went onto the new file");
        let state = read_editor_sidecar(&sidecar).unwrap();
        assert_eq!(state["adjustments"]["exposure"], 1);
        assert_eq!(
            fs::read(&source).unwrap(),
            b"a different image entirely, longer"
        );

        // Reload opens the new file: the edit is saved onto it then.
        assert!(note_file_opened(&source), "the caches of the old image go");
        write_editor_sidecar(
            &sidecar,
            br#"{"rating":5,"tags":[],"adjustments":{"exposure":3}}"#,
        )
        .expect("saving after the reload");
        assert_eq!(
            read_editor_sidecar(&sidecar).unwrap()["adjustments"]["exposure"],
            3
        );
    }

    /// Indexing takes over the rating of an XMP sidecar while a change in
    /// Develop, checked before, is being saved: the save must not write its
    /// own over it, in the library and then in the sidecar. It stays in one
    /// of them, as when the save came first.
    #[test]
    fn a_save_under_way_does_not_write_over_adopted_sidecars() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = Library::create(tmp.path(), "Index", Mode::Session).unwrap();
        let photo = tmp.path().join("Capture/a.nef");
        fs::write(&photo, b"synthetic original").unwrap();
        let id = lib.add_asset(&photo).unwrap().id;
        // Written by another program after the photograph was registered.
        fs::write(
            photo.with_extension("xmp"),
            r#"<?xml version="1.0" encoding="UTF-8"?><x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmp:Rating="5"/></rdf:RDF></x:xmpmeta>"#,
        )
        .unwrap();
        let (indexed, save) =
            crate::file_management::save_under_way(&photo, &serde_json::Value::Null, || {
                index_folder(&lib).map(|_| ())
            });
        indexed.unwrap();
        save.unwrap();
        // The XMP writer runs after every edit; a conflict stays one.
        let _ = lib.sync_xmp(&id);
        let state = lib.editor_state(&id).unwrap().unwrap();
        assert_eq!(state["adjustments"]["exposure"], -2.5, "{state}");
        let sidecar = fs::read_to_string(photo.with_extension("xmp")).unwrap();
        assert!(sidecar.contains(r#"xmp:Rating="5""#), "{sidecar}");
    }
}

/// A full snapshot for transfer/backup, or a verified restoration into a new
/// folder. Shares the ingest gate so originals cannot be imported concurrently.
#[tauri::command]
pub async fn library_copy(
    source: String,
    destination: String,
    purpose: String,
    app: tauri::AppHandle,
) -> Result<rawtonic_ingest::transfer::Receipt, String> {
    if crate::hot_folder::hot_folder_status().is_some() {
        return Err("Stop the watched folder before copying a library".into());
    }
    if IMPORT_RUNNING.swap(true, Ordering::AcqRel) {
        return Err("Wait for the current import or library copy to finish".into());
    }
    // Cleared when the copy ends (as for an ingest), so an early Cancel counts.
    tauri::async_runtime::spawn_blocking(move || {
        struct Release;
        impl Drop for Release {
            fn drop(&mut self) {
                CANCEL_IMPORT.store(false, Ordering::Release);
                IMPORT_RUNNING.store(false, Ordering::Release);
            }
        }
        let _release = Release;
        rawtonic_ingest::transfer::copy_library(
            Path::new(&source),
            Path::new(&destination),
            &purpose,
            &CANCEL_IMPORT,
            |progress| {
                let _ = app.emit("library-copy-progress", progress);
            },
        )
        .map_err(|e| format!("{e:#}"))
    })
    .await
    .map_err(|e| e.to_string())?
}
