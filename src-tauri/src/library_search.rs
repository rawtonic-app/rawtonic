//! Library search and smart albums (G36/G37): Tauri glue over
//! `rawtonic_catalog::query`. Each command opens the library in a blocking
//! worker (`session_bridge::with_library`); nothing here reads photographs
//! except the capture-facts pass, which reads each one's header (at most
//! its first 16 MiB) once.
use crate::session_bridge::with_library;
use rawtonic_catalog::declared_keywords::DeclaredChange;
use rawtonic_catalog::{Collection, Field, Library, Rated, Rule, query::FacetValue};
use rawtonic_fs::Canonical;
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tauri::Emitter;

/// Paths of the photographs `rule` matches, in path order. The catalog
/// holds real paths; `listed`, the folder the grid lists (perhaps through a
/// symlink), gets them in its own form, so the grid finds them.
#[tauri::command]
pub async fn session_search(
    directory: String,
    rule: Rule,
    listed: Option<String>,
) -> Result<Vec<PathBuf>, String> {
    with_library(directory, false, move |lib| {
        #[cfg(feature = "performance-profiling")]
        let _stage = crate::performance::PerformanceStage::new("session_search");
        start_facts_pass_if_needed(lib);
        crate::duplicates::start_pass_if_needed(lib, &rule);
        let paths = lib
            .search_items_for_listing(&rule, listed.as_deref().map(Path::new))
            .map_err(|e| e.to_string())?;
        Ok(match listed {
            Some(listed) => as_listed(paths, Path::new(&listed)),
            None => paths,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// The virtual copies whose own keywords hold `path` or one under it, as
/// photo references (`<photograph>?vc=<copy>`), wherever they are listed:
/// a library-wide keyword rename writes them too.
#[tauri::command]
pub async fn session_keyword_copies(
    directory: String,
    path: String,
) -> Result<Vec<String>, String> {
    with_library(directory, false, move |lib| {
        Ok(lib
            .copies_with_keyword(&path)
            .map_err(|e| e.to_string())?
            .into_iter()
            .map(|(photo, copy)| {
                rawtonic_metadata::photo_ref::PhotoRef::new(
                    photo.to_string_lossy().into_owned(),
                    Some(rawtonic_metadata::photo_ref::CopyId::new(copy)),
                )
                .to_string()
            })
            .collect())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// The keywords made without photographs (Keyword List, New Keyword).
#[tauri::command]
pub async fn session_keywords_declared(directory: String) -> Result<Vec<String>, String> {
    with_library(directory, false, |lib| {
        lib.declared_keywords().map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Makes the keyword `path` in the library without photographs; the change
/// says whether it was new.
#[tauri::command]
pub async fn session_keyword_declare(
    directory: String,
    path: String,
) -> Result<DeclaredChange, String> {
    with_library(directory, true, move |lib| {
        lib.declare_keyword(&path).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Takes `remove` off the declared keywords and puts `add` on (Undo, Redo
/// and Delete unused keywords).
#[tauri::command]
pub async fn session_keywords_declared_apply(
    directory: String,
    remove: Vec<String>,
    add: Vec<String>,
) -> Result<DeclaredChange, String> {
    with_library(directory, true, move |lib| {
        lib.apply_declared_keywords(&remove, &add)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Renames, moves or merges the declared keywords within `from` to `to`.
#[tauri::command]
pub async fn session_keywords_declared_rename(
    directory: String,
    from: String,
    to: String,
) -> Result<DeclaredChange, String> {
    with_library(directory, true, move |lib| {
        lib.rename_declared_keywords(&from, &to)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Deletes the declared keyword `path`; those below it move up one level.
#[tauri::command]
pub async fn session_keywords_declared_delete(
    directory: String,
    path: String,
) -> Result<DeclaredChange, String> {
    with_library(directory, true, move |lib| {
        lib.delete_declared_keyword(&path)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// `paths` as the catalog holds them (real paths) in the form of `listed`,
/// the folder the grid lists (perhaps through a symlink); those outside it
/// as they are.
pub(crate) fn as_listed(paths: Vec<PathBuf>, listed: &Path) -> Vec<PathBuf> {
    match listed.canonical() {
        Ok(real) if real != listed => paths
            .into_iter()
            .map(|path| match path.strip_prefix(&real) {
                Ok(rest) => listed.join(rest),
                Err(_) => path,
            })
            .collect(),
        _ => paths,
    }
}

/// `paths` the catalog announced (real paths, `CAMERA_RATINGS`) in the
/// form the grid lists them in when it lists `listed`.
#[tauri::command]
pub async fn session_paths_as_listed(
    paths: Vec<PathBuf>,
    listed: String,
) -> Result<Vec<PathBuf>, String> {
    tauri::async_runtime::spawn_blocking(move || as_listed(paths, Path::new(&listed)))
        .await
        .map_err(|e| e.to_string())
}

/// One value list the Library filter shows: the values of `field` among
/// the photographs `rule` matches.
#[derive(Debug, Deserialize)]
pub struct FacetRequest {
    field: Field,
    rule: Rule,
}

/// The value lists asked for, each with its own rule (a column's counts
/// leave out its own selection, so choosing another value of it shows what
/// that adds).
#[tauri::command]
pub async fn session_facets(
    directory: String,
    requests: Vec<FacetRequest>,
    listed: Option<String>,
) -> Result<BTreeMap<Field, Vec<FacetValue>>, String> {
    with_library(directory, false, move |lib| {
        #[cfg(feature = "performance-profiling")]
        let _stage = crate::performance::PerformanceStage::new("session_facets");
        start_facts_pass_if_needed(lib);
        // Lists asked with the same rule (all of them while nothing is
        // chosen) are counted in one scan.
        let mut by_rule: Vec<(Rule, Vec<Field>)> = Vec::new();
        for request in requests {
            match by_rule.iter_mut().find(|(rule, _)| *rule == request.rule) {
                Some((_, fields)) => fields.push(request.field),
                None => by_rule.push((request.rule, vec![request.field])),
            }
        }
        let mut result = BTreeMap::new();
        for (rule, fields) in by_rule {
            result.extend(
                lib.facets_for_listing(&rule, &fields, listed.as_deref().map(Path::new))
                    .map_err(|e| e.to_string())?,
            );
        }
        Ok(result)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// A new smart album with `rules` in `parent` (a group) or at the top level.
#[tauri::command]
pub async fn session_create_smart_album(
    directory: String,
    name: String,
    parent: Option<String>,
    rules: Rule,
) -> Result<Collection, String> {
    with_library(directory, true, move |lib| {
        lib.create_smart_collection(&name, parent.as_deref(), &rules)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Replaces a smart album's rules.
#[tauri::command]
pub async fn session_set_smart_album_rules(
    directory: String,
    id: String,
    rules: Rule,
) -> Result<(), String> {
    with_library(directory, true, move |lib| {
        lib.set_collection_rules(&id, &rules)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// The running capture-facts pass: its library and its stop switch.
static FACTS_PASS: Mutex<Option<(PathBuf, Arc<AtomicBool>)>> = Mutex::new(None);

/// The library of the last pass that read to its end, with how many of
/// its photographs it left unread (files it could not read) and when. A
/// search or value list does not start a pass again while that is still
/// the backlog, for `RETRY_UNREAD_AFTER`: the pass would only try the same
/// files again at every click (XMPQ1). After that it tries them again (a
/// file server that answers again, a drive back from sleep).
static LEFT_UNREAD: Mutex<Option<LeftUnread>> = Mutex::new(None);

/// What a full pass left unread: the library, how many, when.
type LeftUnread = (PathBuf, usize, Instant);

/// How long searches leave the files the last full pass could not read.
const RETRY_UNREAD_AFTER: Duration = Duration::from_secs(5 * 60);

/// Where the pass announces facts it recorded (the app: `FACTS_RECORDED`).
static FACTS_ANNOUNCED: OnceLock<tauri::AppHandle> = OnceLock::new();

/// Emitted with the library's directory after the pass recorded facts, so
/// the Library searches, counts its lists and smart albums again: at most
/// once per `FACTS_ANNOUNCE_EVERY` while the pass runs, and once at its end
/// for what it recorded since (each announcement drops the browser's kept
/// counts, so the next click asks them again).
pub const FACTS_RECORDED: &str = "library-facts-recorded";

/// Emitted with the (path, rating) pairs of a batch of photographs that
/// took their camera's rating, paths as the catalog holds them.
pub const CAMERA_RATINGS: &str = "library-camera-ratings";

/// Emitted with the library's directory after an edit changed what a
/// photograph's recipe says about AI (`rawtonic_catalog::Field::Ai`), so the
/// Library searches, counts its lists and smart albums again.
pub const AI_FACTS_CHANGED: &str = "library-ai-facts-changed";

/// Runs `save` (a recipe write of asset `id` in `lib`) and announces when
/// it changed the photograph's AI facts (`AI_FACTS_CHANGED`).
pub(crate) fn announcing_ai_facts<T, E>(
    lib: &Library,
    id: &str,
    save: impl FnOnce() -> Result<T, E>,
) -> Result<T, E> {
    let before = lib.ai_facts(id).ok();
    let saved = save()?;
    if before != lib.ai_facts(id).ok()
        && let Some(app) = FACTS_ANNOUNCED.get()
    {
        let _ = app.emit(AI_FACTS_CHANGED, &lib.directory);
    }
    Ok(saved)
}

/// The app, once it is there: background passes announce through it.
pub(crate) fn announcer() -> Option<&'static tauri::AppHandle> {
    FACTS_ANNOUNCED.get()
}

/// The app hears of facts the background pass records from now on.
pub fn announce_facts_to(app: tauri::AppHandle) {
    let _ = FACTS_ANNOUNCED.set(app);
}

/// How long a pass waits before reading files (opening the library and its
/// first previews come first), and between two files.
const PASS_DELAY: Duration = Duration::from_secs(3);
const PASS_PAUSE: Duration = Duration::from_millis(2);
/// Photographs read in one batch (one library connection).
const PASS_BATCH: usize = 256;
/// The shortest time between two `FACTS_RECORDED` of one pass.
const FACTS_ANNOUNCE_EVERY: Duration = Duration::from_secs(10);
/// How long the pass waits before it tries a batch again that found the
/// write lock held longer than `busy_timeout`, and for how long in all
/// before it stops ("Capture facts paused"). The content-hash pass waits the same way (`folder_sync`).
pub(crate) const BUSY_WAIT: Duration = Duration::from_secs(1);
pub(crate) const BUSY_PATIENCE: Duration = Duration::from_secs(120);

/// When a pass announces what it recorded: the first batch at once, later
/// ones at most once per `every`, and what is left unannounced at the end.
struct Throttle {
    every: Duration,
    last: Option<Instant>,
    pending: bool,
}

impl Throttle {
    fn new(every: Duration) -> Self {
        Self {
            every,
            last: None,
            pending: false,
        }
    }

    /// A batch recorded facts at `now`: whether to announce now.
    fn recorded(&mut self, now: Instant) -> bool {
        if self
            .last
            .is_some_and(|last| now.duration_since(last) < self.every)
        {
            self.pending = true;
            return false;
        }
        self.last = Some(now);
        self.pending = false;
        true
    }

    /// The pass ended: whether facts are left to announce.
    fn finish(&mut self) -> bool {
        std::mem::take(&mut self.pending)
    }
}

/// Reads the capture facts of every photograph of the library at
/// `directory` not read yet (`rawtonic_ingest::capture::capture_facts`, the
/// header of each file, once), `PASS_BATCH` at a time, calling `recorded`
/// after each batch that recorded any (with the photographs that took
/// their camera's rating), until done or `cancel` is set. Returns how many
/// were recorded.
fn read_facts(
    directory: &Path,
    pause: Duration,
    cancel: &AtomicBool,
    recorded: &dyn Fn(usize, &Rated),
) -> anyhow::Result<usize> {
    let mut cursor = 0;
    let mut total = 0;
    let mut waited = Duration::ZERO;
    while !cancel.load(Ordering::Acquire) {
        let lib = Library::open(directory)?;
        let (looked, done, rated) = match lib.fill_facts(
            &mut cursor,
            PASS_BATCH,
            pause,
            cancel,
            &rawtonic_ingest::capture::capture_facts,
            &metadata_turn,
        ) {
            Ok(batch) => {
                waited = Duration::ZERO;
                batch
            }
            // Another writer held the library longer than the batch waits
            // (a long XMP check): the pass goes on from where it was.
            Err(e) if e.is_busy() && waited < BUSY_PATIENCE => {
                drop(lib);
                std::thread::sleep(BUSY_WAIT);
                waited += BUSY_WAIT;
                continue;
            }
            Err(e) => return Err(e.into()),
        };
        if done > 0 {
            total += done;
            recorded(done, &rated);
        }
        if looked == 0 {
            break;
        }
    }
    Ok(total)
}

/// A camera's rating is taken in the turn of the app's metadata writers:
/// the rating, label, keyword and recipe edits that read a photograph's
/// metadata, change it and write it back (`sidecar_field_edit`), and the
/// catalog commands (`session_bridge::write_turn`), in that order as they
/// take them. None of them then writes back metadata read before the
/// camera's rating was taken. An import preset takes it too
/// (`session_bridge::session_ingest`).
pub(crate) fn metadata_turn() -> (MutexGuard<'static, ()>, MutexGuard<'static, ()>) {
    (
        crate::file_management::sidecar_field_edit(),
        crate::session_bridge::write_turn(),
    )
}

/// `metadata_turn` for one photograph of a writer of many (an import, XMP
/// review), held from reading what it replaces until that and its sidecar
/// are written, so a save in Develop comes before (and is read) or after
/// (and is refused). A waiting save goes first.
pub(crate) fn photo_turn() -> PhotoTurn {
    crate::session_bridge::let_waiting_turns_go();
    metadata_turn()
}

pub(crate) type PhotoTurn = (MutexGuard<'static, ()>, MutexGuard<'static, ()>);

/// Starts `read_facts` for the library at `directory` in the background,
/// after a delay. A pass for another library is stopped; one already
/// running for this library goes on.
pub fn start_facts_pass(directory: PathBuf) {
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let Ok(mut running) = FACTS_PASS.lock() else {
            return;
        };
        if let Some((library, previous)) = running.as_ref() {
            if *library == directory && !previous.load(Ordering::Acquire) {
                return;
            }
            previous.store(true, Ordering::Release);
        }
        *running = Some((directory.clone(), cancel.clone()));
    }
    let spawned = std::thread::Builder::new()
        .name("capture-facts".into())
        .spawn(move || {
            let started = Instant::now();
            std::thread::sleep(PASS_DELAY);
            crate::gpu_processing::after_first_display_variant();
            let throttle = Mutex::new(Throttle::new(FACTS_ANNOUNCE_EVERY));
            let announce = |_: usize, rated: &Rated| {
                if let Some(app) = FACTS_ANNOUNCED.get() {
                    // Ratings taken from the camera show in the grid as ones
                    // read from a sidecar do, one event per batch; the
                    // camera's, so the grid does not take one over a rating
                    // set since (the batch is announced after it was read).
                    if !rated.is_empty() {
                        let _ = app.emit(CAMERA_RATINGS, rated);
                    }
                    if throttle
                        .lock()
                        .is_ok_and(|mut t| t.recorded(Instant::now()))
                    {
                        let _ = app.emit(FACTS_RECORDED, &directory);
                    }
                }
            };
            let read = read_facts(&directory, PASS_PAUSE, &cancel, &announce);
            if throttle.lock().is_ok_and(|mut t| t.finish())
                && let Some(app) = FACTS_ANNOUNCED.get()
            {
                let _ = app.emit(FACTS_RECORDED, &directory);
            }
            match read {
                Ok(recorded) => {
                    if recorded > 0 {
                        log::info!(
                            "Read the capture facts of {recorded} photographs in {:.1} s",
                            started.elapsed().as_secs_f64()
                        );
                    }
                    // Read to its end (not stopped): what it left unread
                    // are files it could not read.
                    if !cancel.load(Ordering::Acquire)
                        && let Ok(left) =
                            Library::open(&directory).and_then(|lib| lib.facts_backlog())
                        && let Ok(mut kept) = LEFT_UNREAD.lock()
                    {
                        *kept = Some((directory.clone(), left, Instant::now()));
                    }
                }
                Err(e) => log::warn!("Capture facts paused: {e:#}"),
            }
            // Done (or stopped): a later start begins a new pass.
            cancel.store(true, Ordering::Release);
        });
    if let Err(e) = spawned {
        log::warn!("Capture facts not read: {e}");
    }
}

/// Stops the running pass, if any (its library is about to move).
pub fn stop_facts_pass() {
    if let Ok(running) = FACTS_PASS.lock()
        && let Some((_, cancel)) = running.as_ref()
    {
        cancel.store(true, Ordering::Release);
    }
}

/// Starts the pass when photographs of `lib` were added without their
/// facts (by an edit, an import from another catalog, …) and none runs:
/// asked by every search, value list and album read, so whatever registered
/// them (an edit, an import), the Library's next look fills them in.
///
/// Not again while the backlog is what the last full pass of this library
/// left (files it could not read): every metadata click would otherwise
/// start a pass over them (XMPQ1).
pub(crate) fn start_facts_pass_if_needed(lib: &Library) {
    let Ok(backlog) = lib.facts_backlog() else {
        return;
    };
    let left = LEFT_UNREAD.lock().ok().and_then(|kept| kept.clone());
    if pass_needed(backlog, left.as_ref(), &lib.directory, Instant::now()) {
        start_facts_pass(lib.directory.clone());
    }
}

/// Whether photographs wait for their facts that the last full pass of
/// `directory` (`left`: its library, what it left unread and when) did
/// not try, or tried longer than `RETRY_UNREAD_AFTER` before `now`.
fn pass_needed(backlog: usize, left: Option<&LeftUnread>, directory: &Path, now: Instant) -> bool {
    backlog > 0
        && left.is_none_or(|(library, unread, at)| {
            library != directory
                || *unread != backlog
                || now.duration_since(*at) >= RETRY_UNREAD_AFTER
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rawtonic_catalog::Mode;
    use serde_json::json;
    use tauri::async_runtime::block_on;

    /// Tests that start the (one, process-wide) facts pass run one at a time.
    static PASS: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn the_pass_announces_its_first_batch_then_at_most_every_interval_and_the_rest_at_its_end() {
        let start = Instant::now();
        let every = Duration::from_secs(10);
        let mut throttle = Throttle::new(every);
        assert!(throttle.recorded(start));
        assert!(!throttle.recorded(start + Duration::from_secs(1)));
        assert!(!throttle.recorded(start + Duration::from_secs(9)));
        assert!(throttle.recorded(start + every));
        // Nothing recorded since the last announcement: none at the end.
        assert!(!throttle.finish());
        assert!(!throttle.recorded(start + every + Duration::from_secs(2)));
        assert!(throttle.finish());
        assert!(!throttle.finish());
    }

    #[test]
    fn a_search_starts_no_pass_over_the_files_the_last_full_pass_could_not_read() {
        let library = PathBuf::from("/Library");
        let other = PathBuf::from("/Other");
        let ended = Instant::now();
        let soon = ended + Duration::from_secs(30);
        assert!(!pass_needed(0, None, &library, soon));
        assert!(pass_needed(3, None, &library, soon));
        let left = (library.clone(), 3, ended);
        // The same three files the last pass could not read.
        assert!(!pass_needed(3, Some(&left), &library, soon));
        // Photographs were added (or marked unread) since.
        assert!(pass_needed(4, Some(&left), &library, soon));
        assert!(pass_needed(2, Some(&left), &library, soon));
        assert!(pass_needed(3, Some(&left), &other, soon));
        // A while later they are tried again (a read error may have passed).
        assert!(pass_needed(
            3,
            Some(&left),
            &library,
            ended + RETRY_UNREAD_AFTER
        ));
    }

    #[test]
    fn smart_album_ipc_round_trips_exact_exposure_rules() {
        let temp = tempfile::tempdir().unwrap();
        let lib = Library::create(temp.path(), "Shutter speeds", Mode::Session).unwrap();
        let directory = lib.directory.to_string_lossy().into_owned();
        let payload = json!({"combine":"all","rules":[
            {"field":"exposure","op":"is","value":0.01},
            {"field":"exposureExact","op":"is","value":(-6.6_f64).exp2()}
        ]});
        let rules: Rule = serde_json::from_value(payload.clone()).unwrap();
        let album = block_on(session_create_smart_album(
            directory,
            "Exposure".into(),
            None,
            rules,
        ))
        .unwrap();
        let stored = lib
            .collections()
            .unwrap()
            .into_iter()
            .find(|c| c.id == album.id)
            .unwrap();
        assert_eq!(serde_json::to_value(stored).unwrap()["rules"], payload);
    }

    #[test]
    fn filters_in_the_session_trash_keep_catalog_metadata() {
        let _one = PASS.lock().unwrap_or_else(|e| e.into_inner());
        let temp = tempfile::tempdir().unwrap();
        let lib = Library::create(temp.path(), "Trash", Mode::Session).unwrap();
        let folder = lib.directory.join("Trash");
        let photo = folder.join("A.ARW");
        std::fs::write(&photo, b"synthetic photo").unwrap();
        let asset = lib.add_asset(&photo).unwrap();
        let mut metadata = lib.metadata(&asset.id).unwrap();
        metadata.rating = 4;
        metadata.label = "Red".into();
        metadata.keywords = vec!["kept".into()];
        lib.set_metadata(&asset.id, &metadata).unwrap();
        let rule: Rule = serde_json::from_value(json!({"combine":"all","rules":[
            {"field":"rating","op":"is","value":4},
            {"field":"label","op":"is","value":"red"},
            {"field":"keyword","op":"is","value":"kept"}
        ]}))
        .unwrap();
        let directory = lib.directory.to_string_lossy().into_owned();
        assert!(
            block_on(session_search(directory.clone(), rule.clone(), None))
                .unwrap()
                .is_empty()
        );
        let listed = Some(folder.to_string_lossy().into_owned());
        assert_eq!(
            block_on(session_search(
                directory.clone(),
                rule.clone(),
                listed.clone()
            ))
            .unwrap(),
            [photo]
        );
        let facets = block_on(session_facets(
            directory,
            vec![FacetRequest {
                field: Field::Rating,
                rule,
            }],
            listed,
        ))
        .unwrap();
        assert_eq!(
            facets[&Field::Rating]
                .iter()
                .map(|v| v.count)
                .sum::<usize>(),
            1
        );
    }

    #[test]
    fn search_facets_and_smart_albums_reach_the_catalog() {
        let _one = PASS.lock().unwrap_or_else(|e| e.into_inner());
        let temp = tempfile::tempdir().unwrap();
        let lib = Library::create(temp.path(), "Search", Mode::Session).unwrap();
        let capture = lib.directory.join("Capture");
        for (name, rating) in [("A.ARW", 5), ("B.ARW", 2), ("C.JPG", 0)] {
            std::fs::write(capture.join(name), name).unwrap();
            let asset = lib.add_asset(&capture.join(name)).unwrap();
            let mut meta = lib.metadata(&asset.id).unwrap();
            meta.rating = rating;
            lib.set_metadata(&asset.id, &meta).unwrap();
        }
        let directory = lib.directory.to_string_lossy().into_owned();
        let rule: Rule =
            serde_json::from_value(json!({"field":"rating","op":"ge","value":2})).unwrap();
        let found = block_on(session_search(directory.clone(), rule.clone(), None)).unwrap();
        assert_eq!(found, [capture.join("A.ARW"), capture.join("B.ARW")]);
        let facets = block_on(session_facets(
            directory.clone(),
            vec![
                FacetRequest {
                    field: Field::FileType,
                    rule: Rule::everything(),
                },
                FacetRequest {
                    field: Field::Rating,
                    rule: Rule::everything(),
                },
                FacetRequest {
                    field: Field::Camera,
                    rule: rule.clone(),
                },
            ],
            None,
        ))
        .unwrap();
        let types: Vec<_> = facets[&Field::FileType]
            .iter()
            .map(|v| (v.value.as_str(), v.count))
            .collect();
        assert_eq!(types, [("raw", 2), ("jpeg", 1)]);
        assert_eq!(facets[&Field::Rating].len(), 3);
        // Within its own rule: the two photographs rated 2 or more.
        assert_eq!(facets[&Field::Camera][0].count, 2);
        let smart = block_on(session_create_smart_album(
            directory.clone(),
            "Good".into(),
            None,
            rule,
        ))
        .unwrap();
        assert_eq!(smart.count, 2);
        let five: Rule =
            serde_json::from_value(json!({"field":"rating","op":"is","value":5})).unwrap();
        block_on(session_set_smart_album_rules(
            directory.clone(),
            smart.id.clone(),
            five,
        ))
        .unwrap();
        let paths = block_on(crate::session_bridge::session_album_paths(
            directory.clone(),
            smart.id,
        ))
        .unwrap();
        assert_eq!(paths, [capture.join("A.ARW")]);
        // Bad rules are refused with a reason, not run.
        let bad: Rule =
            serde_json::from_value(json!({"field":"rating","op":"ge","value":9})).unwrap();
        assert!(
            block_on(session_search(directory, bad, None))
                .unwrap_err()
                .contains("0–5")
        );
    }

    /// The pass reads every photograph not read yet and says so after each
    /// batch it recorded, so the Library searches again.
    #[test]
    fn the_facts_pass_announces_what_it_recorded() {
        let temp = tempfile::tempdir().unwrap();
        let lib = Library::create(temp.path(), "Facts", Mode::Session).unwrap();
        let capture = lib.directory.join("Capture");
        for i in 0..(PASS_BATCH + 3) {
            let path = capture.join(format!("{i}.ARW"));
            std::fs::write(&path, b"no exif").unwrap();
            lib.add_asset(&path).unwrap();
        }
        let announced = std::sync::Mutex::new(Vec::new());
        let recorded = read_facts(
            &lib.directory,
            Duration::ZERO,
            &AtomicBool::new(false),
            &|n, _| announced.lock().unwrap().push(n),
        )
        .unwrap();
        assert_eq!(recorded, PASS_BATCH + 3);
        assert_eq!(*announced.lock().unwrap(), [PASS_BATCH, 3]);
        assert_eq!(lib.facts_backlog().unwrap(), 0);
        // Nothing left: nothing announced.
        read_facts(
            &lib.directory,
            Duration::ZERO,
            &AtomicBool::new(false),
            &|_, _| panic!("nothing to say"),
        )
        .unwrap();
    }

    /// A value list asked of a library with photographs not read yet starts
    /// the pass for it (an import after the startup pass finished).
    #[test]
    fn value_lists_start_the_facts_pass_for_unread_photographs() {
        let _one = PASS.lock().unwrap_or_else(|e| e.into_inner());
        let temp = tempfile::tempdir().unwrap();
        let lib = Library::create(temp.path(), "Later", Mode::Session).unwrap();
        let photo = lib.directory.join("Capture/A.ARW");
        std::fs::write(&photo, b"a").unwrap();
        lib.add_asset(&photo).unwrap();
        let directory = lib.directory.clone();
        block_on(session_facets(
            directory.to_string_lossy().into_owned(),
            vec![FacetRequest {
                field: Field::Camera,
                rule: Rule::everything(),
            }],
            None,
        ))
        .unwrap();
        let running = FACTS_PASS
            .lock()
            .unwrap()
            .as_ref()
            .map(|(dir, _)| dir.clone());
        assert_eq!(running, Some(directory));
    }

    /// A folder browsed through a symlink: its rule finds the photographs
    /// registered by their real place, and the answer comes back in the
    /// listed form.
    #[cfg(unix)]
    #[test]
    fn a_symlinked_folder_is_searched_and_answered_as_listed() {
        let temp = tempfile::tempdir().unwrap();
        let lib = Library::create(&temp.path().join("Job"), "Alias", Mode::Session).unwrap();
        let photo = lib.directory.join("Capture/A.ARW");
        std::fs::write(&photo, b"a").unwrap();
        lib.add_asset(&photo).unwrap();
        let alias = temp.path().join("alias");
        std::os::unix::fs::symlink(lib.directory.join("Capture"), &alias).unwrap();
        let rule: Rule = serde_json::from_value(json!(
            {"field":"folder","op":"is","value":alias.to_string_lossy()}
        ))
        .unwrap();
        let found = block_on(session_search(
            lib.directory.to_string_lossy().into_owned(),
            rule,
            Some(alias.to_string_lossy().into_owned()),
        ))
        .unwrap();
        assert_eq!(found, [alias.join("A.ARW")]);
    }

    /// Paths the pass announces (real ones) come back in the form of a
    /// folder listed through a symlink; others as they are.
    #[cfg(unix)]
    #[test]
    fn announced_paths_take_the_listed_form() {
        let temp = tempfile::tempdir().unwrap();
        let real = temp.path().join("real");
        std::fs::create_dir_all(real.join("Day 2")).unwrap();
        let alias = temp.path().join("alias");
        std::os::unix::fs::symlink(&real, &alias).unwrap();
        let real = real.canonical().unwrap();
        let other = temp.path().join("other/B.ARW");
        let mapped = block_on(session_paths_as_listed(
            vec![real.join("A.ARW"), real.join("Day 2/C.ARW"), other.clone()],
            alias.to_string_lossy().into_owned(),
        ))
        .unwrap();
        assert_eq!(
            mapped,
            [alias.join("A.ARW"), alias.join("Day 2/C.ARW"), other]
        );
    }

    /// The catalog and grid agree for extension-based classification.
    /// TIFFs are classified by content in the grid and by extension here.
    #[test]
    fn file_types_agree_with_the_formats_the_app_reads() {
        use rawtonic_catalog::query::file_type;
        for (extension, _) in rawtonic_engine::formats::RAW_EXTENSIONS {
            assert!(matches!(file_type(extension), "raw" | "dng"), "{extension}");
        }
        for extension in rawtonic_engine::formats::NON_RAW_EXTENSIONS {
            assert!(
                !matches!(file_type(extension), "raw" | "dng"),
                "{extension}"
            );
        }
    }
}
