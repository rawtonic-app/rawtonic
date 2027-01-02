//! Shared portable session/catalog storage, independent of Tauri and rendering.
pub mod portable;
use crate::error::{bail, ensure};
use anyhow::{Context, Result};
use rawtonic_fs::Canonical;
use rawtonic_fs::atomic_write;
use rawtonic_metadata::culling::{Flag, Rating, RatingOutOfRange};
use rawtonic_metadata::{Metadata, labels};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{Read, Seek, SeekFrom},
    path::{Component, Path, PathBuf},
    time::Duration,
};
use uuid::Uuid;

use layout::{LibraryLayout, database_name, manifest_name};

pub mod add;
pub mod capture_time;
pub mod catalog_import;
pub mod checksum;
pub mod companion;
pub mod content;
pub mod cull;
pub mod declared_keywords;
pub mod derived;
pub mod duplicates;
mod error;
pub mod face_eyes;
pub mod facts;
pub mod folder_sync;
pub mod folders;
pub mod hot_folder;
pub mod image_hash;
pub mod imported;
pub mod ingest_jobs;
pub mod layout;
mod migrations;
pub mod one_root;
pub mod query;
pub mod removal;
pub mod sensor_kind;
pub mod session_folders;
pub mod session_move;
pub mod snapshots;
pub mod stacks;
pub mod subset;
pub mod temp_sweep;
#[cfg(test)]
mod trash_blob_tests;
pub mod volume;
pub mod xmp_review;
pub mod xmp_state;
pub use add::{AddReport, Contents, ImportBatchInfo, ImportKind, PlannedAsset};
pub use error::CatalogError;
pub use facts::{CaptureFacts, Rated};
pub use hot_folder::{HotFolderConfig, HotFolderFile};
pub use imported::ImportRecord;
pub use query::{Combine, Field, Op, Rule};
pub use snapshots::Snapshot;
pub use volume::Volume;
pub use xmp_review::{XmpEntry, XmpUndo};
pub use xmp_state::{SidecarStamps, UnsavedXmp, XmpCheck, XmpProblem, XmpRetry};

/// Version of the session/catalog manifest (`session.json`).
pub const SCHEMA_VERSION: u32 = 1;
/// Photos visible in normal library views: not trashed, not removed from
/// the library (`remove_photos`). Explicit library Trash listings use
/// `visible_assets_for_listing` so their metadata remains filterable.
const VISIBLE_ASSETS: &str = "a.trashed=0 AND a.removed=0 AND NOT (a.root_id='session' AND (a.rel_path='Trash' OR substr(replace(a.rel_path,char(92),'/'),1,6)='Trash/'))";

/// Version of the SQLite schema (the last of `migrations::MIGRATIONS`);
/// older databases are migrated when opened.
pub const DB_SCHEMA_VERSION: u32 = migrations::LATEST;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Session,
    Catalog,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub schema_version: u32,
    pub id: String,
    pub name: String,
    pub mode: Mode,
    /// The session's Capture, Selects and Output folders: relative to the
    /// library folder when inside it, absolute when outside
    /// (`session_folders`). Catalogs keep `Photos` and `Output`.
    pub capture: String,
    pub output: String,
    /// Absent in manifests written before configurable folders (schema 23).
    #[serde(default = "session_folders::default_selects")]
    pub selects: String,
    /// Folders outside the session that were its Capture, Selects or Output
    /// folder before (absolute): the photographs registered there, and
    /// those an Undo of "Move contents" puts back there, stay its own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub former_folders: Vec<String>,
    /// Every folder the session had as its Output folder, the current one
    /// included (relative inside the session, absolute outside): the
    /// Capture One exports in them are no photographs, so no scan takes
    /// them for any, wherever they lie (`session_folders`). A folder named
    /// "Output" that never was the Output folder is not one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub output_folders: Vec<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Asset {
    pub id: String,
    pub rel_path: String,
    pub path: PathBuf,
    pub size: u64,
    pub fingerprint: String,
    pub rating: u8,
    pub label: String,
    pub flag: i8,
    pub missing: bool,
    /// The file's modification time (seconds) when it was registered.
    #[serde(default)]
    pub mtime: i64,
    /// Removed from the library, its file kept (`removal`): an import of
    /// its file brings it back rather than skipping it as held already.
    #[serde(default)]
    pub removed: bool,
}

/// A session album (Capture One) / collection (Lightroom): a named set of
/// assets; removing it never touches the assets.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Collection {
    pub id: String,
    pub name: String,
    pub parent: Option<String>,
    pub count: u32,
    /// "album" (holds photographs) or "group" (holds albums and groups).
    pub kind: String,
    /// Place among the albums of the same parent.
    pub position: i64,
    /// A smart album's rules (kind "smart"): which photographs it shows,
    /// evaluated whenever it is shown or counted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rules: Option<Rule>,
}

pub const ALBUM: &str = "album";
pub const GROUP: &str = "group";
pub const SMART: &str = "smart";
/// The SQL function the search folds case with (`Library::configure`).
pub(crate) const FOLD: &str = "rawtonic_fold";

/// How the search folds case: Unicode lower case (`École` → `école`).
pub(crate) fn fold(text: &str) -> String {
    text.to_lowercase()
}

/// Lightweight startup read model. Recipe payloads stay in SQLite; opening a
/// library does not need to deserialize every existing photo's editor history.
pub struct AssetIndexEntry {
    pub id: String,
    pub needs_metadata_adoption: bool,
    /// Removed from the library, its file kept (`remove_photos`): known,
    /// so an index of the folder does not add it again, but no photo of
    /// the library's views.
    pub removed: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
/// Counts of visible library photographs; registry reads (`assets`) also
/// retain hidden Trash records for backup, metadata and undo.
pub struct Summary {
    pub directory: PathBuf,
    pub manifest: Manifest,
    pub assets: usize,
    pub picked: usize,
    pub rated: usize,
    pub xmp_pending: usize,
    /// Photographs whose file is missing or on a disconnected drive; they
    /// stay in the library with their edits until relinked.
    #[serde(default)]
    pub missing: usize,
    /// The session's Capture, Selects and Output folders, where they are
    /// and whether they are there (`session_folders`); none for a catalog.
    #[serde(default)]
    pub folders: Vec<session_folders::SessionFolder>,
}

/// What `check_files` found.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FileCheck {
    /// Photographs whose file is missing now.
    pub missing: usize,
    /// Ids of photographs whose file is back (found again or followed).
    pub found: Vec<String>,
    /// (old place, new place) of photographs whose drive was followed to
    /// another mount point (their previews follow).
    pub followed: Vec<(PathBuf, PathBuf)>,
}

/// A registered photograph whose file cannot be found. It keeps its id,
/// edits, metadata and albums; nothing removes it automatically.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct OfflineAsset {
    pub id: String,
    /// Where the file was registered.
    pub path: PathBuf,
    pub size: u64,
    /// Its modification time (seconds) when it was registered.
    pub mtime: i64,
    /// The disconnected drive it is on (None: the drive is there and the
    /// file is gone, or the drive is not known).
    pub volume: Option<String>,
}

/// What a relink found and did. Nothing is moved or modified on disk; only
/// the library's record of where each photograph is changes.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct RelinkReport {
    /// (registered place, new place) of every photograph found again.
    pub relinked: Vec<(PathBuf, PathBuf)>,
    /// Files with a missing photograph's name but other content (another
    /// photograph): left alone.
    pub mismatched: Vec<PathBuf>,
    /// Files that are already another photograph of this library.
    pub taken: Vec<PathBuf>,
    /// Missing photographs below the old folder with no file in the new one.
    pub not_found: usize,
}

pub struct Library {
    pub directory: PathBuf,
    pub manifest: Manifest,
    conn: Connection,
    batch_reads: bool,
    /// The import batch new assets join (`Library::import_batch`): its kind
    /// and, once its first asset is in, its id.
    import: std::cell::Cell<Option<(ImportKind, Option<i64>)>>,
    /// A test's step inside `mark_changed_elsewhere`'s transaction
    /// (`Library::fail_when_marking`): nothing, unless a test armed one.
    #[cfg(any(test, feature = "test-support"))]
    markings: std::sync::Mutex<Option<MarkStep>>,
    /// Armed by `Library::crash_after_next_xmp_publish`: the next sidecar
    /// write stops between its publish and the commit of its digest.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) crash_after_publish: std::sync::atomic::AtomicBool,
}

/// A test's step inside `mark_changed_elsewhere`'s transaction, after a mark
/// (`Library::fail_when_marking`): `Err` fails the mark as a write would.
#[cfg(any(test, feature = "test-support"))]
pub type MarkStep = Box<dyn Fn() -> Result<()> + Send>;

pub fn validate_relative(path: &Path) -> Result<(), CatalogError> {
    ensure!(
        !path.as_os_str().is_empty()
            && path.components().all(|c| matches!(c, Component::Normal(_))),
        "Path must be relative and cannot traverse parents"
    );
    ensure!(
        !path.to_string_lossy().contains('\\'),
        "Backslashes are not portable path separators"
    );
    Ok(())
}

/// The stored form of the relative path `path` of a file in its root
/// (`assets.rel_path`): its names joined with `/`, validated. Callers pass
/// a native path (`strip_prefix` of a canonical path, `Path::join`), whose
/// separators are then the platform's; stored paths always use `/`, so a
/// library made on Windows can be reopened on Unix and back. The separator
/// comes from the path's components, never from replacing characters in
/// the result: on Unix a backslash is an ordinary character of a file
/// name and stays one (or is refused, see below).
///
/// Absolute paths, drive and UNC prefixes and `..` are refused, as is an
/// empty path and a Unix name containing a backslash, which would read as
/// two folders on Windows. `Path::components` normalises interior `.` and
/// repeated separators in these native paths. A remaining `CurDir`
/// component is refused; dot-prefixed file names are allowed.
pub fn portable_relative(path: &Path) -> Result<String, CatalogError> {
    let mut names = Vec::new();
    for component in path.components() {
        let Component::Normal(name) = component else {
            bail!("Path must be relative and cannot traverse parents");
        };
        let name = name.to_str().context("Paths must be valid UTF-8")?;
        ensure!(
            !name.contains('\\'),
            "Backslashes are not portable path separators"
        );
        names.push(name);
    }
    ensure!(
        !names.is_empty(),
        "Path must be relative and cannot traverse parents"
    );
    Ok(names.join("/"))
}

/// The native path of the stored relative path `relative` (`assets.rel_path`,
/// see `portable_relative`) in `base`: each `/`-separated name is pushed as
/// a component, so the result uses the platform's separator throughout.
/// `base.join("a/b")` would keep the `/` on Windows (`C:\lib\Photos/a.CR3`):
/// a different string from the `C:\lib\Photos\a.CR3` a folder listing
/// returns, so path-keyed state (flags, thumbnails) no longer matches, and
/// invalid under a `\\?\` prefix, where Windows does not read `/` as a
/// separator. Empty names (a doubled or trailing `/`) add nothing.
pub fn native_join(base: &Path, relative: &str) -> PathBuf {
    let mut path = base.to_path_buf();
    for name in relative.split('/').filter(|name| !name.is_empty()) {
        path.push(name);
    }
    path
}

pub fn fingerprint(path: &Path) -> Result<String, CatalogError> {
    let mut file = fs::File::open(path)?;
    let meta = file.metadata()?;
    ensure!(meta.is_file(), "Asset must be a regular file");
    let size = meta.len();
    let mut data = Vec::with_capacity(131_080);
    data.extend_from_slice(&size.to_le_bytes());
    (&mut file).take(65_536).read_to_end(&mut data)?;
    if size > 65_536 {
        file.seek(SeekFrom::Start(size.saturating_sub(65_536)))?;
        file.read_to_end(&mut data)?;
    }
    Ok(format!("{:032x}", xxhash_rust::xxh3::xxh3_128(&data)))
}

impl Library {
    /// Sessions and catalogs both move deleted photos into their own
    /// `Trash/` folder (the desktop's `plan_trash`), so both leave it out of
    /// albums, Previous Import, searches and counts (UXR4L-05).
    fn visible_assets(&self) -> &'static str {
        VISIBLE_ASSETS
    }

    /// An explicit folder listing in the library's Trash may inspect its
    /// metadata, while albums/searches elsewhere continue to exclude trashed
    /// photos.
    fn visible_assets_for_listing(&self, listed: Option<&Path>) -> &'static str {
        if listed
            .and_then(|p| p.canonical().ok())
            .is_some_and(|p| p.starts_with(self.directory.join("Trash")))
        {
            "a.trashed=0 AND a.removed=0"
        } else {
            self.visible_assets()
        }
    }

    /// `mark_present` for an explicit import of the file (Import, Add
    /// Folder, Synchronize Folder): a photograph removed from the library
    /// comes back with its records (`removal`).
    /// Returns whether it brought a removed photograph back.
    fn mark_added(conn: &Connection, id: &str) -> Result<bool> {
        Self::mark_present(conn, id)?;
        Ok(conn.execute(
            "UPDATE assets SET removed=0 WHERE id=? AND removed!=0",
            [id],
        )? > 0)
    }

    fn mark_present(conn: &Connection, id: &str) -> Result<()> {
        conn.execute(
            "UPDATE assets SET missing=0,trashed=0 WHERE id=? AND (missing!=0 OR trashed!=0)",
            [id],
        )?;
        Ok(())
    }

    pub fn create(directory: &Path, name: &str, mode: Mode) -> Result<Self, CatalogError> {
        ensure!(
            !name.trim().is_empty() && name.len() <= 255,
            "Library name must be 1–255 bytes"
        );
        fs::create_dir_all(directory)?;
        let directory = directory.canonical()?;
        ensure!(
            LibraryLayout::at(&directory).is_none()
                && !directory.join(database_name(mode)).exists(),
            "A library already exists here; open it instead"
        );
        let manifest = Manifest {
            schema_version: SCHEMA_VERSION,
            id: Uuid::new_v4().to_string(),
            name: name.into(),
            mode,
            capture: if mode == Mode::Catalog {
                "Photos"
            } else {
                "Capture"
            }
            .into(),
            output: "Output".into(),
            selects: session_folders::default_selects(),
            former_folders: Vec::new(),
            output_folders: if mode == Mode::Session {
                vec!["Output".into()]
            } else {
                Vec::new()
            },
        };
        let mut conn = Connection::open(directory.join(database_name(mode)))?;
        Self::configure(&mut conn)?;
        migrations::create(&conn)?;
        conn.execute(
            "INSERT INTO roots(id,path,external) VALUES('session','.',0)",
            [],
        )?;
        for sub in [
            manifest.capture.as_str(),
            manifest.selects.as_str(),
            manifest.output.as_str(),
            "Trash",
            "masks",
            ".cache",
            "previews",
            "smart-previews",
        ] {
            if mode == Mode::Session && ["previews", "smart-previews"].contains(&sub) {
                continue;
            }
            fs::create_dir_all(directory.join(sub))?;
        }
        atomic_write(
            &directory.join(manifest_name(mode)),
            serde_json::to_vec_pretty(&manifest)?,
        )?;
        Ok(Self {
            directory,
            manifest,
            conn,
            batch_reads: false,
            import: Default::default(),
            #[cfg(any(test, feature = "test-support"))]
            markings: Default::default(),
            #[cfg(any(test, feature = "test-support"))]
            crash_after_publish: Default::default(),
        })
    }

    /// For a connection retained across a batch of asset lookups. Caching
    /// the statements costs more on single-photo opens than preparing once.
    pub fn open_for_batch(directory: &Path) -> Result<Self, CatalogError> {
        let mut library = Self::open(directory)?;
        library.batch_reads = true;
        library.conn.pragma_update(None, "cache_size", -16384)?;
        Ok(library)
    }

    pub fn open(directory: &Path) -> Result<Self, CatalogError> {
        let directory = directory.canonical()?;
        Self::open_canonical(&directory).map_err(|e| e.on_library_drive(&directory))
    }

    fn open_canonical(directory: &Path) -> Result<Self, CatalogError> {
        let manifest_path = LibraryLayout::at(directory)
            .context("No Rawtonic session or catalog in this folder")?
            .manifest();
        let manifest: Manifest = serde_json::from_slice(
            &fs::read(&manifest_path).context("No Rawtonic session or catalog in this folder")?,
        )?;
        ensure!(
            manifest.schema_version == SCHEMA_VERSION,
            "Unsupported manifest version {}",
            manifest.schema_version
        );
        session_folders::validate_manifest(&manifest)?;
        let db = directory.join(database_name(manifest.mode));
        ensure!(
            db.is_file(),
            "Library database is missing; refusing to create an empty replacement"
        );
        ensure!(
            !fs::symlink_metadata(&db)?.file_type().is_symlink(),
            "Library database cannot be a symlink"
        );
        let mut conn =
            Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        Self::configure(&mut conn).map_err(|e| CatalogError::from(e).on_wal_drive(directory))?;
        migrations::upgrade(&conn)?;
        let library = Self {
            directory: directory.to_path_buf(),
            manifest,
            conn,
            batch_reads: false,
            import: Default::default(),
            #[cfg(any(test, feature = "test-support"))]
            markings: Default::default(),
            #[cfg(any(test, feature = "test-support"))]
            crash_after_publish: Default::default(),
        };
        library.plain_stored_paths()?;
        library.merge_duplicate_roots()?;
        facts::one_camera_names(&library.conn)?;
        Ok(library)
    }

    /// Libraries written on Windows before G77 store absolute paths in the
    /// verbatim form the standard library canonicalized to (`\\?\C:\…`);
    /// paths are plain now (`rawtonic_fs::canonicalize`), so those records
    /// would no longer be found. Rewritten once, when the library opens:
    /// each external folder's record takes the plain spelling and the id
    /// that spelling gives (its drive kept); its photographs' rows move to
    /// it unchanged; the hot folder and drive paths follow. Drive-cache rows
    /// whose keys simplify are discarded and can be rebuilt under plain keys.
    fn plain_stored_paths(&self) -> Result<()> {
        const VERBATIM: &str = r"\\?\";
        let plain = |text: &str| {
            rawtonic_fs::simplified(Path::new(text))
                .to_string_lossy()
                .into_owned()
        };
        let mut select_roots = self.conn.prepare(
            "SELECT id,path,volume_path FROM roots
             WHERE external=1 AND (substr(path,1,4)=?1 OR substr(volume_path,1,4)=?1)",
        )?;
        let mut roots = Vec::new();
        let mut rows = select_roots.query([VERBATIM])?;
        while let Some(row) = rows.next()? {
            let id: String = row.get(0)?;
            let path: String = row.get(1)?;
            let volume_path: Option<String> = row.get(2)?;
            let new_path = plain(&path);
            let new_volume_path = volume_path.as_deref().map(plain);
            let new_id = external_root_key(Path::new(&new_path));
            // Preserve the existing repair of a mismatched id even when
            // the stored path has no plain spelling.
            if new_id != id || new_path != path || new_volume_path != volume_path {
                roots.push((id, new_id, new_path, new_volume_path));
            }
        }
        let hot_folder: Option<String> = self
            .conn
            .query_row(
                "SELECT folder FROM hot_folder WHERE substr(folder,1,4)=?",
                [VERBATIM],
                |r| r.get(0),
            )
            .optional()?;
        let hot_folder = hot_folder.and_then(|folder| {
            let new_folder = plain(&folder);
            (new_folder != folder).then_some(new_folder)
        });
        let mut select_cached = self
            .conn
            .prepare("SELECT path FROM folder_root_volumes WHERE substr(path,1,4)=?")?;
        let mut obsolete_cache_keys = Vec::new();
        let mut rows = select_cached.query([VERBATIM])?;
        while let Some(row) = rows.next()? {
            let path: String = row.get(0)?;
            if plain(&path) != path {
                obsolete_cache_keys.push(path);
            }
        }
        if roots.is_empty() && hot_folder.is_none() && obsolete_cache_keys.is_empty() {
            return Ok(());
        }
        let tx = self.conn.unchecked_transaction()?;
        let columns: Vec<String> = tx
            .prepare("SELECT name FROM pragma_table_info('roots') WHERE name NOT IN ('id','path','volume_path')")?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let columns = columns.join(",");
        for (id, new_id, new_path, volume_path) in roots {
            if new_id == id {
                // The root may already be plain while its recorded mount is
                // still verbatim. Keep its identity and all photo rows intact.
                tx.execute(
                    "UPDATE roots SET path=?,volume_path=? WHERE id=?",
                    params![new_path, volume_path, id],
                )?;
                continue;
            }
            // Only the folder's record changes: every photograph keeps its
            // row as it is (trashed, missing, edits, albums), moved to the
            // record under the new id.
            let taken: bool =
                tx.query_row("SELECT count(*) FROM roots WHERE id=?", [&new_id], |r| {
                    r.get::<_, i64>(0)
                })? > 0;
            if !taken {
                tx.execute(
                    &format!(
                        "INSERT INTO roots(id,path,volume_path,{columns}) \
                         SELECT ?,?,?,{columns} FROM roots WHERE id=?"
                    ),
                    params![new_id, new_path, volume_path, id],
                )?;
            }
            tx.execute(
                "UPDATE assets SET root_id=?1 WHERE root_id=?2 AND NOT EXISTS
                 (SELECT 1 FROM assets b WHERE b.root_id=?1 AND b.rel_path=assets.rel_path)",
                params![new_id, id],
            )?;
            let left: i64 =
                tx.query_row("SELECT count(*) FROM assets WHERE root_id=?", [&id], |r| {
                    r.get(0)
                })?;
            if left == 0 {
                tx.execute("DELETE FROM roots WHERE id=?", [&id])?;
            } else {
                // A photograph registered under both spellings: its
                // record takes the plain path too, and the two rows
                // become one photograph (`merge_duplicate_roots`, run
                // right after).
                tx.execute(
                    "UPDATE roots SET path=?,volume_path=? WHERE id=?",
                    params![new_path, volume_path, id],
                )?;
            }
        }
        if let Some(folder) = hot_folder {
            tx.execute("UPDATE hot_folder SET folder=?", [folder])?;
        }
        for path in obsolete_cache_keys {
            tx.execute("DELETE FROM folder_root_volumes WHERE path=?", [path])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Several reads of one state of the library. The only transaction that
    /// does not ask for the write lock (`configure`): it never writes, so it
    /// neither waits for a writer nor holds one up.
    fn read_snapshot(&self) -> rusqlite::Result<rusqlite::Transaction<'_>> {
        rusqlite::Transaction::new_unchecked(&self.conn, TransactionBehavior::Deferred)
    }

    fn configure(conn: &mut Connection) -> Result<()> {
        conn.busy_timeout(Duration::from_secs(5))?;
        // Every transaction takes the write lock when it begins, where the
        // busy timeout waits for another writer. A deferred one that reads
        // first is refused at once when it then writes beside another
        // connection ("database is locked"): flags pressed during the
        // background passes were lost (FLAGBUSY1). Reads: `read_snapshot`.
        conn.set_transaction_behavior(TransactionBehavior::Immediate);
        // WAL is persistent. Reopening a library should read its mode rather
        // than request a journal-mode change on every thumbnail connection.
        let mode: String = conn
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .context("Read the library database journal mode")?;
        let mode = if mode.eq_ignore_ascii_case("wal") {
            mode
        } else {
            conn.query_row("PRAGMA journal_mode=WAL", [], |row| row.get::<_, String>(0))
                .context("Set the library database journal mode")?
        };
        ensure!(
            mode.eq_ignore_ascii_case("wal"),
            "The library database volume does not support WAL journal mode"
        );
        conn.execute_batch("PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON;")
            .context("Configure library database durability and constraints")?;
        // The search's case folding (`query`, `fold`): the text index holds
        // folded text (its triggers call it), and every search that scans
        // rows folds with it too, so both find the same.
        conn.create_scalar_function(
            FOLD,
            1,
            rusqlite::functions::FunctionFlags::SQLITE_UTF8
                | rusqlite::functions::FunctionFlags::SQLITE_DETERMINISTIC,
            |ctx| {
                Ok(match ctx.get_raw(0) {
                    rusqlite::types::ValueRef::Text(text) => {
                        Some(fold(&String::from_utf8_lossy(text)))
                    }
                    rusqlite::types::ValueRef::Integer(n) => Some(n.to_string()),
                    rusqlite::types::ValueRef::Real(n) => Some(n.to_string()),
                    _ => None,
                })
            },
        )?;
        // Keywords are indexed trimmed as rules trim their values (Unicode
        // whitespace, `str::trim`), by the keyword triggers.
        // A folder path's spelling-free form (`one_root::folder_key`).
        conn.create_scalar_function(
            one_root::FOLDER,
            1,
            rusqlite::functions::FunctionFlags::SQLITE_UTF8
                | rusqlite::functions::FunctionFlags::SQLITE_DETERMINISTIC,
            |ctx| {
                Ok(match ctx.get_raw(0) {
                    rusqlite::types::ValueRef::Text(text) => {
                        Some(one_root::folder_key(&String::from_utf8_lossy(text)))
                    }
                    _ => None,
                })
            },
        )?;
        conn.create_scalar_function(
            "rawtonic_trim",
            1,
            rusqlite::functions::FunctionFlags::SQLITE_UTF8
                | rusqlite::functions::FunctionFlags::SQLITE_DETERMINISTIC,
            |ctx| {
                Ok(match ctx.get_raw(0) {
                    rusqlite::types::ValueRef::Text(text) => {
                        Some(String::from_utf8_lossy(text).trim().to_string())
                    }
                    _ => None,
                })
            },
        )?;
        // A keyword is a path or under it (`rawtonic_metadata::keywords`):
        // a keyword rule's value finds the keywords below it too.
        conn.create_scalar_function(
            "rawtonic_keyword_within",
            2,
            rusqlite::functions::FunctionFlags::SQLITE_UTF8
                | rusqlite::functions::FunctionFlags::SQLITE_DETERMINISTIC,
            |ctx| {
                Ok(match (ctx.get_raw(0), ctx.get_raw(1)) {
                    (rusqlite::types::ValueRef::Text(k), rusqlite::types::ValueRef::Text(p)) => {
                        rawtonic_metadata::keywords::is_within(
                            &String::from_utf8_lossy(k),
                            &String::from_utf8_lossy(p),
                        )
                    }
                    _ => false,
                })
            },
        )?;
        // A recipe's (or a copy's editor state's) AI facts, kept per version
        // by the triggers of schema 17 (`query::Field::Ai`).
        conn.create_scalar_function(
            "rawtonic_ai_facts",
            1,
            rusqlite::functions::FunctionFlags::SQLITE_UTF8
                | rusqlite::functions::FunctionFlags::SQLITE_DETERMINISTIC,
            |ctx| {
                Ok(match ctx.get_raw(0) {
                    rusqlite::types::ValueRef::Text(text) => {
                        i64::from(rawtonic_metadata::provenance::ai_facts_of_text(
                            &String::from_utf8_lossy(text),
                        ))
                    }
                    _ => 0,
                })
            },
        )?;
        Ok(())
    }

    /// All registered photographs, including Trash records retained for undo.
    /// Capture naming uses this registry count rather than visible view totals.
    pub fn registered_asset_count(&self) -> Result<usize, CatalogError> {
        Ok(self
            .conn
            .query_row("SELECT count(*) FROM assets", [], |r| r.get::<_, i64>(0))?
            as usize)
    }

    pub fn summary(&self) -> Result<Summary, CatalogError> {
        let (assets, picked, rated, pending, missing) = self.conn.query_row(
            &format!(
                "SELECT count(*),coalesce(sum(m.flag=1),0),coalesce(sum(m.rating>0),0),
                coalesce(sum(m.xmp_status!='synced'),0),coalesce(sum(a.missing),0)
                FROM metadata m JOIN assets a ON a.id=m.asset_id WHERE {}",
                self.visible_assets()
            ),
            [],
            |r| {
                Ok((
                    r.get::<_, i64>(0)? as usize,
                    r.get::<_, i64>(1)? as usize,
                    r.get::<_, i64>(2)? as usize,
                    r.get::<_, i64>(3)? as usize,
                    r.get::<_, i64>(4)? as usize,
                ))
            },
        )?;
        Ok(Summary {
            directory: self.directory.clone(),
            manifest: self.manifest.clone(),
            assets,
            picked,
            rated,
            xmp_pending: pending,
            missing,
            folders: if self.manifest.mode == Mode::Session {
                self.session_folders()
            } else {
                Vec::new()
            },
        })
    }

    /// Registers one file without reading its sidecars (an already
    /// registered file returns its asset). Sessions only accept contained
    /// files; catalogs register an external root. `add_files` also brings
    /// each file's sidecar edits and XMP metadata, in the same transaction.
    pub fn add_asset(&self, path: &Path) -> Result<Asset, CatalogError> {
        let planned = self.plan_add(path, Contents::default())?;
        if let Some(id) = self.registered_id(&planned.root, &planned.rel)? {
            Self::mark_present(&self.conn, &id)?;
            return self.asset(&id);
        }
        let (id, _) = self
            .insert_planned(vec![planned])?
            .pop()
            .context("Nothing was registered")?;
        self.asset(&id)
    }

    fn asset_query<T>(
        &self,
        sql: &str,
        args: impl rusqlite::Params,
        read: impl FnOnce(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
    ) -> rusqlite::Result<T> {
        if self.batch_reads {
            self.conn.prepare_cached(sql)?.query_row(args, read)
        } else {
            self.conn.query_row(sql, args, read)
        }
    }

    pub fn asset(&self, id: &str) -> Result<Asset, CatalogError> {
        self.asset_query("SELECT a.id,a.rel_path,a.size,a.fingerprint,m.rating,m.label,m.flag,a.missing,r.path,r.external,a.mtime,a.removed FROM assets a JOIN metadata m ON m.asset_id=a.id JOIN roots r ON r.id=a.root_id WHERE a.id=?", [id], |r| {
            let relative: String = r.get(1)?; let root: String = r.get(8)?; let external: bool = r.get(9)?;
            Ok(Asset { id:r.get(0)?, path: self.join_root(root, external, relative.clone()), rel_path:relative, size:r.get::<_,i64>(2)? as u64, fingerprint:r.get(3)?, rating:r.get(4)?, label:r.get(5)?, flag:r.get(6)?, missing:r.get(7)?, mtime:r.get(10)?, removed:r.get(11)? })
        }).map_err(Into::into)
    }

    /// Removed photographs among resolved, online paths. A session-relative
    /// path needs just one indexed flag, not a full asset and its metadata.
    /// External roots retain asset_at's spelling and root precedence.
    pub fn removed_in_listing<'a>(
        &self,
        paths: impl Iterator<Item = &'a Path>,
    ) -> Result<HashSet<PathBuf>, CatalogError> {
        let tx = self.read_snapshot()?;
        let mut local =
            tx.prepare_cached("SELECT removed FROM assets WHERE root_id='session' AND rel_path=?")?;
        let mut removed = HashSet::new();
        for path in paths {
            let hidden = if let Ok(relative) = path.strip_prefix(&self.directory) {
                let Ok(stored) = portable_relative(relative) else {
                    continue;
                };
                local
                    .query_row([stored], |row| row.get::<_, bool>(0))
                    .optional()?
                    .unwrap_or(false)
            } else {
                self.asset_at(path)?.is_some_and(|asset| asset.removed)
            };
            if hidden {
                removed.insert(path.to_owned());
            }
        }
        Ok(removed)
    }

    /// The asset registered at `path`; also when its file is missing (the
    /// path is resolved through its nearest existing folder).
    pub fn asset_at(&self, path: &Path) -> Result<Option<Asset>, CatalogError> {
        let path = resolve_moved(path);
        let id = if let Ok(relative) = path.strip_prefix(&self.directory) {
            match portable_relative(relative) {
                Ok(stored) => self
                    .asset_query(
                        "SELECT id FROM assets WHERE root_id='session' AND rel_path=?",
                        [stored.as_str()],
                        |r| r.get::<_, String>(0),
                    )
                    .optional()?,
                // Not a path a library can store: no photograph is there.
                Err(_) => None,
            }
        } else {
            {
                // Any spelling of its folder (`folder_key`); the record
                // registering picks (`root_for`) first.
                let parent = path.parent().context("No parent")?;
                let root = one_root::root_for(&self.conn, parent)?;
                self.asset_query(
                    &format!(
                        "SELECT a.id FROM roots r JOIN assets a ON a.root_id=r.id AND a.rel_path=?2
                             WHERE r.external=1 AND {folder}(r.path)={folder}(?1)
                             ORDER BY r.id=?3 DESC, r.rowid LIMIT 1",
                        folder = one_root::FOLDER
                    ),
                    params![
                        parent.to_string_lossy().as_ref(),
                        path.file_name()
                            .context("No filename")?
                            .to_string_lossy()
                            .as_ref(),
                        root
                    ],
                    |r| r.get::<_, String>(0),
                )
                .optional()?
            }
        };
        id.map(|id| self.asset(&id)).transpose()
    }

    /// Every registered asset, including hidden Trash records needed by
    /// backup and metadata synchronization, optionally filtered by text.
    /// User-facing views use `search` / `collection_paths` instead.
    pub fn assets(&self, query: Option<&str>) -> Result<Vec<Asset>, CatalogError> {
        let ids: Vec<String> = if let Some(q) = query.filter(|s| !s.trim().is_empty()) {
            self.registered_search_ids(&Rule::text(q))?
        } else {
            self.conn
                .prepare("SELECT id FROM assets ORDER BY rel_path")?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?
        };
        ids.iter().map(|id| self.asset(id)).collect()
    }

    pub fn metadata(&self, id: &str) -> Result<Metadata, CatalogError> {
        let data: String =
            self.conn
                .query_row("SELECT data FROM metadata WHERE asset_id=?", [id], |r| {
                    r.get(0)
                })?;
        Ok(serde_json::from_str(&data)?)
    }

    /// Empty schema defaults have never been adopted or edited. Even an explicit
    /// clear-to-zero is initialized metadata and must not be reimported on open.
    pub fn metadata_initialized(&self, id: &str) -> Result<bool, CatalogError> {
        Ok(self.conn.query_row(
            "SELECT data != '{}' FROM metadata WHERE asset_id=?",
            [id],
            |row| row.get(0),
        )?)
    }

    pub fn index_entries(&self) -> Result<HashMap<PathBuf, AssetIndexEntry>, CatalogError> {
        let mut query = self.conn.prepare(
            "SELECT a.id,a.rel_path,r.path,r.external,
                    CASE WHEN m.data != '{}' AND m.from_camera=0 THEN 0
                         ELSE p.payload IS NULL OR json_type(p.payload,'$.editor_state') IS NULL END,
                    a.removed
             FROM assets a JOIN roots r ON r.id=a.root_id
             JOIN metadata m ON m.asset_id=a.id
             JOIN versions v ON v.asset_id=a.id AND v.is_primary=1
             LEFT JOIN recipes p ON p.id=v.head",
        )?;
        let rows = query.query_map([], |row| {
            let relative: String = row.get(1)?;
            let root: String = row.get(2)?;
            let external: bool = row.get(3)?;
            let path = self.join_root(root, external, relative);
            Ok((
                path,
                AssetIndexEntry {
                    id: row.get(0)?,
                    needs_metadata_adoption: row.get(4)?,
                    removed: row.get(5)?,
                },
            ))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Sparse culling read model, resolved against the current library location.
    /// One query; no per-photo database opens or original-file reads.
    pub fn flags(&self) -> Result<std::collections::HashMap<PathBuf, i8>, CatalogError> {
        let mut query = self.conn.prepare(
            "SELECT a.rel_path,r.path,r.external,m.flag FROM assets a
             JOIN roots r ON r.id=a.root_id JOIN metadata m ON m.asset_id=a.id
             WHERE m.flag != 0",
        )?;
        let rows = query.query_map([], |row| {
            let relative: String = row.get(0)?;
            let root: String = row.get(1)?;
            let external: bool = row.get(2)?;
            let path = self.join_root(root, external, relative);
            Ok((path, row.get(3)?))
        })?;
        let mut flags: std::collections::HashMap<PathBuf, i8> =
            rows.collect::<rusqlite::Result<_>>()?;
        // A virtual copy's own flag, by its address (`<photo>?vc=<copy>`).
        let mut query = self.conn.prepare(
            "SELECT a.rel_path,r.path,r.external,v.name,v.flag FROM versions v
             JOIN assets a ON a.id=v.asset_id JOIN roots r ON r.id=a.root_id
             WHERE v.is_primary=0 AND v.flag != 0",
        )?;
        let rows = query.query_map([], |row| {
            let relative: String = row.get(0)?;
            let root: String = row.get(1)?;
            let external: bool = row.get(2)?;
            let copy: String = row.get(3)?;
            let photo = self.join_root(root, external, relative);
            let path =
                rawtonic_metadata::photo_ref::PhotoRef::of_path(&photo, Some(&copy)).format();
            Ok((PathBuf::from(path), row.get(4)?))
        })?;
        for row in rows {
            let (path, flag) = row?;
            flags.insert(path, flag);
        }
        Ok(flags)
    }

    /// Sets or restores the flags of photographs (`copy` None) and virtual
    /// copies (a copy's flag is its own, as in Lightroom) atomically,
    /// returning their exact previous flags. A photograph's flag goes to its
    /// XMP as before (`set_flag_values`); a copy has no XMP, so only the
    /// library holds it. A copy that is not recorded, a duplicate or an
    /// invalid value rolls the whole step back.
    pub fn set_item_flags(
        &self,
        values: &[(String, Option<String>, i8)],
    ) -> Result<Vec<(String, Option<String>, i8)>, CatalogError> {
        let mut seen = HashSet::new();
        for (id, copy, flag) in values {
            Flag::try_from(*flag)?;
            ensure!(
                seen.insert((id, copy)),
                "Duplicate photograph in flag batch"
            );
        }
        for (id, copy, _) in values {
            if copy.is_none() {
                self.adopt_editor_sidecar(id)?;
            }
        }
        let tx = self.conn.unchecked_transaction()?;
        let mut previous = Vec::new();
        for (id, copy, flag) in values {
            match copy {
                None => {
                    let mut metadata = self.metadata(id)?;
                    previous.push((id.clone(), None, metadata.flag));
                    metadata.flag = *flag;
                    tx.execute(
                        "UPDATE metadata SET flag=?,data=?,xmp_status='pending',from_camera=0 WHERE asset_id=?",
                        params![flag, serde_json::to_string(&metadata)?, id],
                    )?;
                }
                Some(copy) => {
                    let before: Option<i8> = tx
                        .query_row(
                            "SELECT flag FROM versions WHERE asset_id=? AND name=? AND is_primary=0",
                            params![id, copy],
                            |r| r.get(0),
                        )
                        .optional()?;
                    let before = before.ok_or_else(|| {
                        CatalogError::from(anyhow::anyhow!(
                            "This virtual copy is not recorded in the open library"
                        ))
                    })?;
                    previous.push((id.clone(), Some(copy.clone()), before));
                    tx.execute(
                        "UPDATE versions SET flag=? WHERE asset_id=? AND name=? AND is_primary=0",
                        params![flag, id, copy],
                    )?;
                }
            }
        }
        tx.commit()?;
        Ok(previous)
    }

    /// A virtual copy's own flag (0 when it is not recorded).
    pub fn copy_flag(&self, asset: &str, copy: &str) -> Result<i8, CatalogError> {
        Ok(self
            .conn
            .query_row(
                "SELECT flag FROM versions WHERE asset_id=? AND name=? AND is_primary=0",
                params![asset, copy],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(0))
    }

    /// Commit an entire selection together, preserving ratings, keywords and edits.
    pub fn set_flags(&self, ids: &[String], flag: i8) -> Result<(), CatalogError> {
        Flag::try_from(flag)?;
        let mut seen = HashSet::new();
        let values = ids
            .iter()
            .filter(|id| seen.insert(*id))
            .map(|id| (id.clone(), flag))
            .collect::<Vec<_>>();
        self.set_flag_values(&values)?;
        Ok(())
    }

    /// Set or restore a selection atomically, returning its exact previous flags.
    /// A missing asset or invalid value rolls the whole step back. Undo follows
    /// the normal pending-XMP path and preserves all unrelated metadata.
    pub fn set_flag_values(
        &self,
        values: &[(String, i8)],
    ) -> Result<Vec<(String, i8)>, CatalogError> {
        for (id, _) in values {
            self.adopt_editor_sidecar(id)?;
        }
        let tx = self.conn.unchecked_transaction()?;
        let mut previous = Vec::new();
        let mut seen = HashSet::new();
        for (id, flag) in values {
            Flag::try_from(*flag)?;
            ensure!(seen.insert(id), "Duplicate asset in flag batch");
            let mut metadata = self.metadata(id)?;
            previous.push((id.clone(), metadata.flag));
            metadata.flag = *flag;
            tx.execute(
                "UPDATE metadata SET flag=?,data=?,xmp_status='pending',from_camera=0 WHERE asset_id=?",
                params![flag, serde_json::to_string(&metadata)?, id],
            )?;
        }
        tx.commit()?;
        Ok(previous)
    }

    /// Replaces the photograph's metadata. A caller that changes what it
    /// read calls `adopt_editor_sidecar` before reading, so an edit only in
    /// the editor sidecar (and its rating, label and keywords) is kept.
    pub fn set_metadata(&self, id: &str, metadata: &Metadata) -> Result<(), CatalogError> {
        metadata.validate()?;
        let tx = self.conn.unchecked_transaction()?;
        // A creator or copyright the write empties is the user's clear: it
        // stays empty, the camera's value does not come back (G42).
        let mut metadata = metadata.clone();
        if let Ok(previous) = self.metadata(id) {
            metadata.rights_cleared = rawtonic_metadata::RightsCleared::after(&previous, &metadata);
        }
        write_metadata(&tx, id, &metadata)?;
        tx.commit()?;
        Ok(())
    }

    /// Every asset's path and metadata in one query (the Library's metadata
    /// tools cache it per session).
    pub fn all_metadata(&self) -> Result<Vec<(PathBuf, Metadata)>, CatalogError> {
        let mut query = self.conn.prepare(
            "SELECT a.rel_path,r.path,r.external,m.data FROM assets a \
             JOIN metadata m ON m.asset_id=a.id JOIN roots r ON r.id=a.root_id",
        )?;
        let rows = query.query_map([], |r| {
            let relative: String = r.get(0)?;
            let root: String = r.get(1)?;
            let external: bool = r.get(2)?;
            let data: String = r.get(3)?;
            let path = self.join_root(root, external, relative);
            Ok((path, data))
        })?;
        rows.map(|row| {
            let (path, data) = row?;
            Ok((path, serde_json::from_str(&data).unwrap_or_default()))
        })
        .collect()
    }

    /// Albums by name, with how many assets each holds (a smart album:
    /// how many its rules match now; damaged rules: none).
    pub fn collections(&self) -> Result<Vec<Collection>, CatalogError> {
        let mut query = self.conn.prepare(
            &format!("SELECT c.id,c.name,c.parent,(SELECT COUNT(*) FROM collection_assets ca JOIN assets a ON a.id=ca.asset_id WHERE ca.collection_id=c.id AND {} \
             AND (ca.copy='' OR EXISTS(SELECT 1 FROM versions v WHERE v.asset_id=ca.asset_id AND v.name=ca.copy AND v.is_primary=0))),c.kind,c.position,c.rules \
             FROM collections c ORDER BY c.position, c.name COLLATE NOCASE, c.id", self.visible_assets()),
        )?;
        let rows = query.query_map([], |r| {
            let rules: Option<String> = r.get(6)?;
            Ok(Collection {
                id: r.get(0)?,
                name: r.get(1)?,
                parent: r.get(2)?,
                count: r.get(3)?,
                kind: r.get(4)?,
                position: r.get(5)?,
                rules: rules.and_then(|rules| serde_json::from_str(&rules).ok()),
            })
        })?;
        let mut collections = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        for album in &mut collections {
            if album.kind == SMART {
                album.count = self.search_item_count(&Rule::album(&album.id)).unwrap_or(0) as u32;
            }
        }
        Ok(collections)
    }

    /// A new smart album with `rules` at the end of `parent` (a group or
    /// the top level). Folders inside the library are kept relative to it
    /// (`Rule::relative_to`), so the album moves with a session.
    pub fn create_smart_collection(
        &self,
        name: &str,
        parent: Option<&str>,
        rules: &Rule,
    ) -> Result<Collection, CatalogError> {
        let name = Self::collection_name(name)?;
        let rules = &rules.relative_to(&self.directory)?;
        rules.validate()?;
        self.ensure_group(parent)?;
        let id = Uuid::new_v4().to_string();
        let position: i64 = self.conn.query_row(
            "SELECT COALESCE(MAX(position)+1,0) FROM collections WHERE parent IS ?",
            [parent],
            |r| r.get(0),
        )?;
        self.conn.execute(
            "INSERT INTO collections(id,name,parent,kind,position,rules) VALUES(?,?,?,?,?,?)",
            params![
                id,
                name,
                parent,
                SMART,
                position,
                serde_json::to_string(rules)?
            ],
        )?;
        Ok(Collection {
            id: id.clone(),
            name,
            parent: parent.map(str::to_string),
            count: self.search_item_count(&Rule::album(&id))? as u32,
            kind: SMART.to_string(),
            position,
            rules: Some(rules.clone()),
        })
    }

    /// Replaces a smart album's rules (folders inside the library kept
    /// relative to it, as `create_smart_collection` does).
    pub fn set_collection_rules(&self, id: &str, rules: &Rule) -> Result<(), CatalogError> {
        let rules = &rules.relative_to(&self.directory)?;
        rules.validate()?;
        ensure!(
            self.conn.execute(
                "UPDATE collections SET rules=? WHERE id=? AND kind=?",
                params![serde_json::to_string(rules)?, id, SMART]
            )? == 1,
            "Unknown smart album"
        );
        Ok(())
    }

    fn collection_name(name: &str) -> Result<String> {
        let name = name.trim();
        ensure!(
            !name.is_empty() && name.len() <= 255,
            "Album names must be 1–255 bytes"
        );
        ensure!(
            !name.chars().any(char::is_control),
            "Album names cannot contain control characters"
        );
        Ok(name.to_string())
    }

    pub fn create_collection(
        &self,
        name: &str,
        parent: Option<&str>,
    ) -> Result<Collection, CatalogError> {
        self.create_collection_of_kind(name, parent, ALBUM)
    }

    /// A new album or group at the end of its parent, which must be a group.
    pub fn create_collection_of_kind(
        &self,
        name: &str,
        parent: Option<&str>,
        kind: &str,
    ) -> Result<Collection, CatalogError> {
        let name = Self::collection_name(name)?;
        ensure!(
            kind == ALBUM || kind == GROUP,
            "Unknown album kind (smart albums are made with their rules)"
        );
        self.ensure_group(parent)?;
        let id = Uuid::new_v4().to_string();
        let position: i64 = self.conn.query_row(
            "SELECT COALESCE(MAX(position)+1,0) FROM collections WHERE parent IS ?",
            [parent],
            |r| r.get(0),
        )?;
        self.conn.execute(
            "INSERT INTO collections(id,name,parent,kind,position) VALUES(?,?,?,?,?)",
            params![id, name, parent, kind, position],
        )?;
        Ok(Collection {
            id,
            name,
            parent: parent.map(str::to_string),
            count: 0,
            kind: kind.to_string(),
            position,
            rules: None,
        })
    }

    /// `parent` is the top level or an existing group.
    fn ensure_group(&self, parent: Option<&str>) -> Result<()> {
        if let Some(parent) = parent {
            let kind: Option<String> = self
                .conn
                .query_row("SELECT kind FROM collections WHERE id=?", [parent], |r| {
                    r.get(0)
                })
                .optional()?;
            ensure!(kind.is_some(), "Unknown parent album");
            ensure!(
                kind.as_deref() == Some(GROUP),
                "Only groups can contain albums"
            );
        }
        Ok(())
    }

    /// Moves an album or group into `parent` (top level when `None`) at
    /// `index` among its siblings; a group cannot move into itself.
    pub fn move_collection(
        &self,
        id: &str,
        parent: Option<&str>,
        index: usize,
    ) -> Result<(), CatalogError> {
        self.ensure_group(parent)?;
        let tx = self.conn.unchecked_transaction()?;
        if tx.query_row("SELECT COUNT(*) FROM collections WHERE id=?", [id], |r| {
            r.get::<_, i64>(0)
        })? != 1
        {
            return Err(CatalogError::UnknownAlbum);
        }
        if let Some(parent) = parent {
            let inside: bool = tx.query_row(
                "WITH RECURSIVE up(id,parent) AS (SELECT id,parent FROM collections WHERE id=? \
                 UNION SELECT c.id,c.parent FROM collections c JOIN up ON c.id=up.parent) \
                 SELECT EXISTS(SELECT 1 FROM up WHERE id=?)",
                params![parent, id],
                |r| r.get(0),
            )?;
            ensure!(!inside, "A group cannot move into itself");
        }
        let mut siblings: Vec<String> = tx
            .prepare(
                "SELECT id FROM collections WHERE parent IS ? AND id<>? \
                 ORDER BY position, name COLLATE NOCASE, id",
            )?
            .query_map(params![parent, id], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        siblings.insert(index.min(siblings.len()), id.to_string());
        tx.execute(
            "UPDATE collections SET parent=? WHERE id=?",
            params![parent, id],
        )?;
        for (position, sibling) in siblings.iter().enumerate() {
            tx.execute(
                "UPDATE collections SET position=? WHERE id=?",
                params![position as i64, sibling],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn rename_collection(&self, id: &str, name: &str) -> Result<(), CatalogError> {
        let name = Self::collection_name(name)?;
        if self.conn.execute(
            "UPDATE collections SET name=? WHERE id=?",
            params![name, id],
        )? != 1
        {
            return Err(CatalogError::UnknownAlbum);
        }
        Ok(())
    }

    /// Removes an album and the albums inside it; their assets stay.
    pub fn delete_collection(&self, id: &str) -> Result<(), CatalogError> {
        let tx = self.conn.unchecked_transaction()?;
        let ids: Vec<String> = tx
            .prepare(
                "WITH RECURSIVE tree(id) AS (SELECT id FROM collections WHERE id=? \
                 UNION SELECT c.id FROM collections c JOIN tree t ON c.parent=t.id) SELECT id FROM tree",
            )?
            .query_map([id], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        if ids.is_empty() {
            return Err(CatalogError::UnknownAlbum);
        }
        // Children first: their parent reference must not dangle.
        for id in ids.iter().rev() {
            tx.execute("DELETE FROM collections WHERE id=?", [id])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Adds assets (already in the album: kept once). All or nothing.
    pub fn add_to_collection(&self, id: &str, assets: &[String]) -> Result<(), CatalogError> {
        let items: Vec<(String, Option<String>)> =
            assets.iter().map(|asset| (asset.clone(), None)).collect();
        self.add_items_to_collection(id, &items)
    }

    /// Adds photographs (`copy` None) and virtual copies (by their id) to
    /// an album: a copy is a member by itself, without its photograph, as
    /// in Lightroom. Already in the album: kept once. All or nothing.
    pub fn add_items_to_collection(
        &self,
        id: &str,
        items: &[(String, Option<String>)],
    ) -> Result<(), CatalogError> {
        let tx = self.conn.unchecked_transaction()?;
        let kind: Option<String> = tx
            .query_row("SELECT kind FROM collections WHERE id=?", [id], |r| {
                r.get(0)
            })
            .optional()?;
        if kind.is_none() {
            return Err(CatalogError::UnknownAlbum);
        }
        ensure!(
            kind.as_deref() == Some(ALBUM),
            "Only albums hold photographs (groups hold albums, smart albums rules)"
        );
        for (asset, copy) in items {
            if let Some(copy) = copy {
                ensure!(valid_copy_id(copy), "Not a virtual copy id: {copy}");
            }
            tx.execute(
                "INSERT OR IGNORE INTO collection_assets(collection_id,asset_id,copy) VALUES(?,?,?)",
                params![id, asset, copy.as_deref().unwrap_or("")],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn remove_from_collection(&self, id: &str, assets: &[String]) -> Result<(), CatalogError> {
        let items: Vec<(String, Option<String>)> =
            assets.iter().map(|asset| (asset.clone(), None)).collect();
        self.remove_items_from_collection(id, &items)
    }

    /// Removes photographs and virtual copies (`add_items_to_collection`)
    /// from an album; a copy leaves alone, its photograph stays.
    pub fn remove_items_from_collection(
        &self,
        id: &str,
        items: &[(String, Option<String>)],
    ) -> Result<(), CatalogError> {
        let tx = self.conn.unchecked_transaction()?;
        let kind: Option<String> = tx
            .query_row("SELECT kind FROM collections WHERE id=?", [id], |r| {
                r.get(0)
            })
            .optional()?;
        ensure!(
            kind.as_deref() != Some(SMART),
            "A smart album shows the photographs its rules match; change its rules to leave them out"
        );
        for (asset, copy) in items {
            tx.execute(
                "DELETE FROM collection_assets WHERE collection_id=? AND asset_id=? AND copy=?",
                params![id, asset, copy.as_deref().unwrap_or("")],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// The album's assets in path order; a smart album's are those its
    /// rules match now, a group's those of the albums in it.
    pub fn collection_assets(&self, id: &str) -> Result<Vec<Asset>, CatalogError> {
        let ids = self.search_ids(&Rule::album(id))?;
        ids.iter().map(|id| self.asset(id)).collect()
    }

    /// Paths of the album's photographs (as `collection_assets`), in one
    /// query.
    pub fn collection_paths(&self, id: &str) -> Result<Vec<PathBuf>, CatalogError> {
        self.search(&Rule::album(id))
    }

    /// What the album shows (`search_items`): its photographs, and for a
    /// smart album the virtual copies its rules match, as
    /// `<photograph>?vc=<copy>`.
    pub fn collection_item_paths(&self, id: &str) -> Result<Vec<PathBuf>, CatalogError> {
        self.search_items(&Rule::album(id))
    }

    pub fn primary_version(&self, asset: &str) -> Result<String, CatalogError> {
        Ok(self.conn.query_row(
            "SELECT id FROM versions WHERE asset_id=? AND is_primary=1",
            [asset],
            |r| r.get(0),
        )?)
    }

    pub fn save_recipe(
        &self,
        version: &str,
        payload: &Value,
        snapshot: Option<&str>,
    ) -> Result<i64, CatalogError> {
        ensure!(
            payload.get("schema_version").and_then(Value::as_u64) == Some(1),
            "Unsupported recipe schema"
        );
        ensure!(
            payload
                .get("layers")
                .and_then(Value::as_array)
                .is_none_or(Vec::is_empty),
            "Independent layers are not implemented; use the inherited mask recipe"
        );
        ensure!(
            serde_json::to_string(payload)?.len() <= 64 * 1024 * 1024,
            "Recipe too large"
        );
        let tx = rusqlite::Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let mut stored = payload.clone();
        let hashes = store_blobs(&tx, &mut stored)?;
        let bytes = serde_json::to_string(&stored)?;
        let head: Option<i64> =
            tx.query_row("SELECT head FROM versions WHERE id=?", [version], |r| {
                r.get(0)
            })?;
        if let Some(head) = head {
            let old: String =
                tx.query_row("SELECT payload FROM recipes WHERE id=?", [head], |r| {
                    r.get(0)
                })?;
            if old == bytes && snapshot.is_none() {
                tx.commit()?;
                return Ok(head);
            }
        }
        tx.execute(
            "INSERT INTO recipes(version_id,parent,payload,snapshot) VALUES(?,?,?,?)",
            params![version, head, bytes, snapshot],
        )?;
        let id = tx.last_insert_rowid();
        refer_blobs(&tx, id, &hashes)?;
        tx.execute(
            "UPDATE versions SET head=? WHERE id=?",
            params![id, version],
        )?;
        // The primary recipe goes into the XMP sidecar, which now lacks it.
        tx.execute(
            "UPDATE metadata SET xmp_status='pending'
             WHERE asset_id=(SELECT asset_id FROM versions WHERE id=? AND is_primary=1)",
            [version],
        )?;
        tx.commit()?;
        Ok(id)
    }

    pub fn recipe(&self, version: &str) -> Result<Option<Value>, CatalogError> {
        let text: Option<String> = self
            .conn
            .query_row(
                "SELECT r.payload FROM versions v JOIN recipes r ON r.id=v.head WHERE v.id=?",
                [version],
                |r| r.get(0),
            )
            .optional()?;
        text.map(|s| {
            let mut value = serde_json::from_str(&s)?;
            load_blobs(&self.conn, &mut value)?;
            Ok(value)
        })
        .transpose()
    }

    /// Editor adapter: the DB owns the serialized state; sidecars are derived.
    /// The snapshots `legacy` carries are the library's own (they are not
    /// stored from it), except at the first save of a photograph whose
    /// sidecar the library never adopted (`is_untouched`; one the editor
    /// loaded from that sidecar): then they are taken over, in the same
    /// transaction.
    pub fn save_editor_state(&self, asset: &str, legacy: &Value) -> Result<(), CatalogError> {
        let tx = rusqlite::Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        // A state read before its capture time was corrected (an editor
        // still open) keeps the correction in its EXIF.
        let corrected;
        let legacy = match self.capture_override(asset)? {
            Some(time) => {
                let mut state = legacy.clone();
                capture_time::overlay(&mut state, &time);
                corrected = state;
                &corrected
            }
            None => legacy,
        };
        let version = self.primary_version(asset)?;
        let (bytes, meta) = self.editor_recipe(legacy, self.metadata(asset)?)?;
        let adopting = add::untouched(&tx, asset)? && !snapshots::any(&tx, &version)?;
        write_recipe(&tx, &version, &bytes)?;
        write_metadata(&tx, asset, &meta)?;
        if adopting {
            snapshots::insert(&tx, &self.directory, &version, &snapshots::in_state(legacy))?;
        }
        tx.commit()?;
        Ok(())
    }

    /// The recipe payload an editor state is stored as, and the metadata it
    /// means on top of `meta` (its rating, keywords and colour label).
    /// Reads nothing but `legacy`; validated before anything is written.
    fn editor_recipe(&self, legacy: &Value, mut meta: Metadata) -> Result<(String, Metadata)> {
        let mut stored = legacy.clone();
        // Snapshots are kept in their own table, not in every history step.
        snapshots::strip(&mut stored);
        rawtonic_metadata::resources::visit_sidecar_recipes(&mut stored, |recipe| {
            rawtonic_metadata::resources::localize(recipe, &self.directory);
        });
        let legacy = &stored;
        let payload = json!({"schema_version":1,"process_version":"rapidraw-1.6.4","adjustments":legacy.get("adjustments").cloned().unwrap_or(Value::Null),"editor_state":legacy,"layers":[]});
        if let Some(rating) = legacy.get("rating").and_then(Value::as_u64) {
            meta.rating = Rating::from_stored(rating).ok_or(RatingOutOfRange)?.stars();
        }
        if let Some(tags) = legacy.get("tags") {
            set_editor_tags(
                &mut meta,
                tags.as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str),
            );
        }
        // The editor changes labels through tags. A loaded state can still carry
        // the previous adapter-only colorLabel value; it must not undo that edit.
        if legacy.get("tags").is_none()
            && let Some(label) = legacy
                .pointer("/adjustments/colorLabel")
                .and_then(Value::as_str)
        {
            meta.label = label.into();
        }
        meta.validate()?;
        let bytes = serde_json::to_string(&payload)?;
        ensure!(bytes.len() <= 64 * 1024 * 1024, "Recipe too large");
        Ok((bytes, meta))
    }

    /// The editor state of `asset`'s primary version, with its snapshots.
    pub fn editor_state(&self, asset: &str) -> Result<Option<Value>, CatalogError> {
        let version = self.primary_version(asset)?;
        let snapshots = self.snapshots(&version)?;
        let state = self
            .recipe(&version)?
            .and_then(|r| r.get("editor_state").cloned())
            // Snapshots of a photograph never edited: a state to carry them.
            .or_else(|| {
                (!snapshots.is_empty())
                    .then(|| json!({"version": 1, "rating": 0, "tags": [], "adjustments": null}))
            });
        let mut state = with_library_metadata(state, self.metadata(asset)?);
        if let Some(ref mut state) = state {
            rawtonic_metadata::resources::visit_sidecar_recipes(state, |recipe| {
                rawtonic_metadata::resources::resolve(recipe, &self.directory);
            });
            if !snapshots.is_empty() {
                snapshots::set_in_state(state, &snapshots)?;
            }
            // The EXIF it shows and exports carries a corrected capture time.
            if let Some(time) = self.capture_override(asset)? {
                capture_time::overlay(state, &time);
            }
        }
        Ok(state)
    }

    /// Stream browser metadata for the requested paths only. Adjustment
    /// blobs stay as references: these states must never be saved or rendered.
    /// The full editor and export use `editor_state`.
    pub fn visit_editor_states(
        &self,
        paths: &HashSet<PathBuf>,
        mut visit: impl FnMut(&Path, Option<Value>),
    ) -> Result<(), CatalogError> {
        if paths.is_empty() {
            return Ok(());
        }
        // Keep one read snapshot across indexed (root_id, rel_path) lookups.
        let tx = self.read_snapshot()?;
        let mut roots = HashMap::<PathBuf, Vec<String>>::new();
        let mut query = tx.prepare_cached("SELECT id,path,external FROM roots")?;
        let mut rows = query.query([])?;
        while let Some(row) = rows.next()? {
            let base = self.join_root(row.get(1)?, row.get(2)?, String::new());
            roots.entry(base).or_default().push(row.get(0)?);
        }
        let mut lookup = tx.prepare_cached(
            "SELECT p.payload,m.data,c.captured,c.subsec,c.offset,
                    p.id IS NULL AND EXISTS(SELECT 1 FROM snapshots WHERE version_id=v.id)
             FROM assets a JOIN metadata m ON m.asset_id=a.id
             JOIN versions v ON v.asset_id=a.id AND v.is_primary=1
             LEFT JOIN recipes p ON p.id=v.head
             LEFT JOIN capture_overrides c ON c.asset_id=a.id
             WHERE a.root_id=? AND a.rel_path=?",
        )?;
        for path in paths {
            for base in path.ancestors().skip(1) {
                let Some(ids) = roots.get(base) else { continue };
                let Ok(relative) = portable_relative(path.strip_prefix(base).unwrap()) else {
                    continue;
                };
                for id in ids {
                    let mut rows = lookup.query(params![id, relative])?;
                    let Some(row) = rows.next()? else { continue };
                    let payload: Option<String> = row.get(0)?;
                    let mut state = payload
                        .map(|text| serde_json::from_str::<Value>(&text))
                        .transpose()?
                        .and_then(|mut recipe| recipe.get_mut("editor_state").map(Value::take));
                    if state.is_none() && row.get::<_, bool>(5)? {
                        state = Some(json!({"version":1,"rating":0,"tags":[],"adjustments":null}));
                    }
                    // Long user tags or EXIF can also be externalized. Only
                    // adjustment data (masks, patches, etc.) is disposable here.
                    if let Some(fields) = state.as_mut().and_then(Value::as_object_mut) {
                        for (name, value) in fields {
                            if name != "adjustments" {
                                load_blobs(&tx, value)?;
                            }
                        }
                    }
                    let metadata: String = row.get(1)?;
                    let mut state = with_library_metadata(state, serde_json::from_str(&metadata)?);
                    if let Some(state) = &mut state {
                        rawtonic_metadata::resources::visit_sidecar_recipes(state, |recipe| {
                            rawtonic_metadata::resources::resolve(recipe, &self.directory);
                        });
                        if let Some(local) = row.get(2)? {
                            capture_time::overlay(
                                state,
                                &capture_time::CaptureTime {
                                    local,
                                    subsec: row.get(3)?,
                                    offset: row.get(4)?,
                                },
                            );
                        }
                    }
                    visit(path, state);
                }
            }
        }
        Ok(())
    }

    /// Adopt an existing sidecar only as an explicit initialization/sync action.
    pub fn adopt_xmp(&self, asset: &str) -> Result<Metadata, CatalogError> {
        self.adopt_editor_sidecar(asset)?;
        let photo = self.asset(asset)?.path;
        ensure!(
            !self.xmp_shared(&photo)?,
            "Two photographs share this XMP sidecar name"
        );
        let path = rawtonic_metadata::sidecar_path(&photo).context("Ambiguous XMP sidecar name")?;
        let text = rawtonic_metadata::read_xmp_text(&path)?;
        let (metadata, _) = rawtonic_metadata::read_xmp(&text)?;
        let stated = rawtonic_metadata::read_capture_time(&text)?;
        self.set_metadata(asset, &metadata)?;
        self.conn.execute(
            "UPDATE metadata SET xmp_hash=?,xmp_publishing=NULL,xmp_status='synced' WHERE asset_id=?",
            params![rawtonic_fs::sha256_hex(text.as_bytes()), asset],
        )?;
        capture_time::adopt_sidecar(&self.conn, asset, stated.as_ref())?;
        Ok(metadata)
    }

    /// How many photographs of the library have the sidecar `photo` has
    /// (itself included): only photographs of one stem can, and whose it is
    /// follows the pair rule (`rawtonic_metadata::sidecars`).
    fn xmp_shared(&self, photo: &Path) -> Result<bool> {
        let sidecars = rawtonic_metadata::sidecars::Sidecars::new();
        let Some(sidecar) = sidecars.path(photo) else {
            return Ok(true);
        };
        Ok(self
            .same_stem_assets(photo, &sidecars)?
            .iter()
            .filter(|(_, path)| {
                sidecars.path(path).is_some_and(|packet| {
                    if packet == sidecar {
                        return true;
                    }
                    // Compare even before the first XMP exists, using a photo
                    // in this very folder to ask the volume about case.
                    packet.as_os_str().eq_ignore_ascii_case(sidecar.as_os_str())
                        && path.file_stem().is_some_and(|stem| {
                            let mut alias = stem.to_os_string();
                            alias.push(".");
                            alias.push(photo.extension().unwrap_or_default());
                            rawtonic_fs::same_directory_entry(photo, &photo.with_file_name(alias))
                        })
                })
            })
            .take(2)
            .count()
            > 1)
    }

    /// The photographs of the library with `photo`'s stem in its folder
    /// (itself included), by id. Check only possible owners, using the
    /// existing (root_id, rel_path) index. Never deserialize every catalog
    /// asset for each imported photo. Roots can overlap after relocation,
    /// so check all matching root prefixes.
    fn same_stem_assets(
        &self,
        photo: &Path,
        sidecars: &rawtonic_metadata::sidecars::Sidecars,
    ) -> Result<Vec<(String, PathBuf)>> {
        // Look up each spelling actually present with the existing binary
        // index. A NOCASE scan of an entire catalog per photo is quadratic.
        let mut stems = HashSet::from([photo.with_extension("")]);
        stems.extend(
            sidecars
                .same_stem(photo)
                .iter()
                .map(|p| p.with_extension("")),
        );
        let mut roots = self.conn.prepare("SELECT id,path,external FROM roots")?;
        let roots = roots.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, bool>(2)?,
            ))
        })?;
        let mut candidates = self.conn.prepare(
            "SELECT id,rel_path FROM assets WHERE root_id=?1 AND rel_path=?2
             UNION ALL
             SELECT id,rel_path FROM assets WHERE root_id=?1 AND rel_path>=?3 AND rel_path<?4",
        )?;
        let mut found = Vec::new();
        for root in roots {
            let (id, path, external) = root?;
            let base = if external {
                Path::new(&path)
            } else {
                &self.directory
            };
            for candidate in &stems {
                let Ok(relative) = candidate.strip_prefix(base) else {
                    continue;
                };
                let stem = portable_relative(relative)?;
                let stem = stem.as_str();
                // '.' followed by any extension lies before '/' in SQLite's
                // binary collation. Also include an extensionless sibling.
                let lower = format!("{stem}.");
                let upper = format!("{stem}/");
                for row in candidates.query_map(params![id, stem, lower, upper], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })? {
                    let (asset, relative) = row?;
                    let path = native_join(base, &relative);
                    // Only the same stem (`name.multi.extra.JPG` is not `name.multi`'s).
                    if path.with_extension("") == *candidate {
                        found.push((asset, path));
                    }
                }
            }
        }
        Ok(found)
    }

    /// Brings the photograph's XMP sidecar up to date with the library. An
    /// offline photograph (`CatalogError::XmpOffline`) or a failed write (read-only
    /// sidecar, full disk) stays pending; a sidecar changed outside Rawtonic,
    /// or one the library never adopted, is a conflict and is not replaced.
    pub fn sync_xmp(&self, asset: &str) -> Result<(), CatalogError> {
        let path = self.writable_sidecar(asset)?;
        // A sidecar a crash left published but not committed is the library's.
        self.settle_xmp_publishing(asset, &path)?;
        let hash: Option<String> = self.conn.query_row(
            "SELECT xmp_hash FROM metadata WHERE asset_id=?",
            [asset],
            |r| r.get(0),
        )?;
        // An empty one too: a crash of ours can leave it
        // (`rawtonic_fs::no_clobber`), but nothing proves it is not another
        // program's, about to be filled. Keep library writes over it.
        if hash.is_none() && path.exists() {
            self.mark_xmp_conflict(asset)?;
            return Err(
                anyhow::Error::new(rawtonic_metadata::MetadataError::XmpConflict)
                    .context("Existing XMP has not been adopted; refusing to replace its metadata")
                    .into(),
            );
        }
        Ok(self.write_sidecar(asset, &path, hash.as_deref())?)
    }

    pub fn undo(&self, version: &str) -> Result<bool, CatalogError> {
        let parent: Option<i64> = self
            .conn
            .query_row(
                "SELECT r.parent FROM versions v JOIN recipes r ON r.id=v.head WHERE v.id=?",
                [version],
                |r| r.get(0),
            )
            .optional()?
            .flatten();
        if let Some(parent) = parent {
            self.conn.execute(
                "UPDATE versions SET head=? WHERE id=?",
                params![parent, version],
            )?;
            return Ok(true);
        }
        Ok(false)
    }

    /// Marks registered photographs whose file is gone as missing and found
    /// ones as present again; never removes any. Catalog folders on a drive
    /// that is now mounted elsewhere (another mount point or name) are
    /// followed first (`follow_volumes`). Returns how many are missing.
    pub fn verify_paths(&self) -> Result<usize, CatalogError> {
        Ok(self.check_files()?.missing)
    }

    /// `verify_paths`, also telling which photographs came back (their file
    /// was missing and is found again, or their drive was followed), so
    /// files derived from the library can be brought up to date.
    pub fn check_files(&self) -> Result<FileCheck, CatalogError> {
        let mut found = Vec::new();
        let mut followed = Vec::new();
        if self.manifest.mode == Mode::Catalog && self.has_lost_roots()? {
            for (id, from, to) in self.follow_volume_ids(&volume::mounted_volumes())? {
                found.push(id);
                followed.push((from, to));
            }
        }
        // Verify only registered paths. A single joined read replaces the
        // former full Asset materialization and one SELECT per photo.
        let mut query = self.conn.prepare(
            "SELECT a.id,a.rel_path,r.path,r.external,a.missing,a.trashed
             FROM assets a JOIN roots r ON r.id=a.root_id",
        )?;
        let rows = query.query_map([], |row| {
            let path = self.join_root(row.get(2)?, row.get(3)?, row.get::<_, String>(1)?);
            Ok((
                row.get::<_, String>(0)?,
                path,
                row.get::<_, bool>(4)?,
                row.get::<_, bool>(5)?,
            ))
        })?;
        let mut missing = 0;
        let mut changes = Vec::new();
        for row in rows {
            let (id, path, was_missing, was_trashed) = row?;
            let is_missing = !path.is_file();
            missing += usize::from(is_missing);
            if was_missing != is_missing || (was_trashed && !is_missing) {
                if !is_missing {
                    found.push(id.clone());
                }
                changes.push((id, is_missing));
            }
        }
        drop(query);
        // An unchanged reopen writes nothing. Missing/restored files commit
        // together rather than forcing a FULL-synchronous commit per asset.
        if !changes.is_empty() {
            let tx = self.conn.unchecked_transaction()?;
            {
                let mut update = tx.prepare("UPDATE assets SET missing=?1,trashed=CASE WHEN ?1 THEN trashed ELSE 0 END WHERE id=?2")?;
                for (id, is_missing) in changes {
                    update.execute(params![is_missing, id])?;
                }
            }
            tx.commit()?;
        }
        Ok(FileCheck {
            missing,
            found,
            followed,
        })
    }

    /// The absolute path of `relative` in a root.
    fn join_root(&self, root: String, external: bool, relative: String) -> PathBuf {
        if external {
            native_join(Path::new(&root), &relative)
        } else {
            native_join(&self.directory, &relative)
        }
    }

    /// Whether an external root's folder is gone (a drive disconnected,
    /// renamed or mounted elsewhere).
    fn has_lost_roots(&self) -> Result<bool> {
        let mut query = self
            .conn
            .prepare("SELECT path FROM roots WHERE external=1 AND volume_id IS NOT NULL")?;
        let paths: Vec<String> = query
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(paths.iter().any(|path| !Path::new(path).is_dir()))
    }

    /// Catalog folders whose drive is mounted under another mount point
    /// (`/Volumes/Photos 1` after a name clash, a renamed drive, another
    /// Linux mount) are followed there: photographs whose file is at the
    /// same place on that drive, with the registered size, move to it.
    /// Returns how many moved.
    pub fn follow_volumes(&self, mounted: &[Volume]) -> Result<usize, CatalogError> {
        Ok(self.follow_volume_ids(mounted)?.len())
    }

    fn follow_volume_ids(&self, mounted: &[Volume]) -> Result<Vec<(String, PathBuf, PathBuf)>> {
        let roots: Vec<(String, String, String, String)> = self
            .conn
            .prepare(
                "SELECT id,path,volume_id,volume_path FROM roots
                 WHERE external=1 AND volume_id IS NOT NULL AND volume_path IS NOT NULL",
            )?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let mut moved = Vec::new();
        for (root, path, volume, mount) in roots {
            let mount = mount.as_str();
            let folder = Path::new(&path);
            if folder.is_dir() {
                continue;
            }
            let Ok(inside) = folder.strip_prefix(mount) else {
                continue;
            };
            let Some(now) = mounted
                .iter()
                .find(|v| v.matches_id(&volume) && v.mount_point != Path::new(mount))
            else {
                continue;
            };
            let target = now.mount_point.join(inside);
            if !target.is_dir() {
                continue;
            }
            let mut query = self
                .conn
                .prepare("SELECT id,rel_path,size FROM assets WHERE root_id=?")?;
            let assets = query.query_map([&root], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            })?;
            for asset in assets {
                let (id, relative, size) = asset?;
                let file = native_join(&target, &relative);
                if fs::metadata(&file).is_ok_and(|m| m.is_file() && m.len() as i64 == size) {
                    moved.push((id, file, native_join(folder, &relative)));
                }
            }
        }
        if moved.is_empty() {
            return Ok(Vec::new());
        }
        let places: Vec<(String, PathBuf)> = moved
            .iter()
            .map(|(id, file, _)| (id.clone(), file.clone()))
            .collect();
        let tx = self.conn.unchecked_transaction()?;
        self.apply_places(&tx, &places)?;
        tx.commit()?;
        Ok(moved
            .into_iter()
            .map(|(id, to, from)| (id, from, to))
            .collect())
    }

    /// The root, path in the root and root folder for a file at `path`:
    /// inside the library folder its session root; elsewhere (catalogs, and
    /// a session's own folders outside it) an external root for its folder.
    /// None for another file outside a session.
    fn place_for(&self, path: &Path) -> Result<Option<(String, PathBuf, String)>> {
        Ok(if let Ok(relative) = path.strip_prefix(&self.directory) {
            Some((
                "session".to_string(),
                relative.to_path_buf(),
                ".".to_string(),
            ))
        } else if self.manifest.mode == Mode::Catalog || self.in_outside_folder(path) {
            let parent = path.parent().context("No parent")?;
            Some((
                one_root::root_for(&self.conn, parent)?,
                PathBuf::from(path.file_name().context("No filename")?),
                parent.to_string_lossy().into_owned(),
            ))
        } else {
            None
        })
    }

    /// Records each asset at its new path (id, edits, metadata and albums
    /// kept). A session asset whose new place is outside the session is kept
    /// as missing. External roots nothing is in any more are dropped.
    fn apply_places(&self, tx: &Connection, moved: &[(String, PathBuf)]) -> Result<()> {
        for (id, path) in moved {
            let Some((root, relative, root_path)) = self.place_for(path)? else {
                tx.execute("UPDATE assets SET missing=1 WHERE id=?", [id])?;
                continue;
            };
            // A place the library cannot store fails the whole move, and the
            // transaction rolls back: the records stay where they were.
            let rel = portable_relative(&relative)?;
            let rel = rel.as_str();
            insert_root(tx, &root, &root_path)?;
            // A stale row for a file that is gone may hold the new place. It
            // keeps its edits under a name no file can have.
            tx.execute(
                "UPDATE assets SET rel_path=rel_path || '#missing-' || id, missing=1
                 WHERE root_id=? AND rel_path=? AND id!=?",
                params![root, rel, id],
            )?;
            tx.execute(
                "UPDATE assets SET root_id=?, rel_path=?, missing=0,trashed=0 WHERE id=?",
                params![root, rel, id],
            )?;
            forget_xmp_left_behind(tx, id, path)?;
        }
        tx.execute(
            "DELETE FROM roots WHERE external=1 AND id NOT IN (SELECT DISTINCT root_id FROM assets)",
            [],
        )?;
        Ok(())
    }

    /// Follows a rename or move done on disk (a file or a whole folder, from
    /// `from` to `to`): registered assets at or below `from` keep their id,
    /// edits and metadata at the new place. A session asset that left the
    /// session is kept as missing (an undo brings it back). Returns how many
    /// assets moved.
    pub fn relocate(&self, from: &Path, to: &Path) -> Result<usize, CatalogError> {
        let (from, to) = (resolve_moved(from), resolve_moved(to));
        let mut query = self.conn.prepare(
            "SELECT a.id,a.rel_path,r.path,r.external FROM assets a JOIN roots r ON r.id=a.root_id",
        )?;
        let moved: Vec<(String, PathBuf)> = query
            .query_map([], |row| {
                let path = self.join_root(row.get(2)?, row.get(3)?, row.get(1)?);
                Ok((row.get::<_, String>(0)?, path))
            })?
            .filter_map(|row| {
                let (id, path) = row.ok()?;
                let below = path.strip_prefix(&from).ok()?;
                Some((
                    id,
                    if below.as_os_str().is_empty() {
                        to.clone()
                    } else {
                        to.join(below)
                    },
                ))
            })
            .collect();
        drop(query);
        if moved.is_empty() && self.rename_companion(&from, &to)? {
            return Ok(0);
        }
        if moved.is_empty() {
            // Files coming back to where a missing asset was registered (a
            // move out of the session undone) are found again.
            return Ok(if to.is_file() {
                self.set_missing_at(&to, false)?
            } else {
                0
            });
        }
        let tx = self.conn.unchecked_transaction()?;
        self.apply_places(&tx, &moved)?;
        tx.commit()?;
        Ok(moved.len())
    }

    /// A recorded companion renamed beside its photograph (`from` → `to`
    /// in one folder, either way of an undo) keeps being its companion
    /// under the new name: the file there must be the recorded one (size
    /// and SHA-256), so a JPEG that became a photograph of its own, or
    /// another file, never takes the record.
    fn rename_companion(&self, from: &Path, to: &Path) -> Result<bool> {
        let (Some(name), true) = (
            to.file_name().and_then(|n| n.to_str()),
            from.parent() == to.parent(),
        ) else {
            return Ok(false);
        };
        let Some(record) = self
            .companion_records()?
            .into_iter()
            .find(|record| record.path == from && record.matches(to))
        else {
            return Ok(false);
        };
        companion::validate_name(name)?;
        self.conn.execute(
            "UPDATE assets SET raw_jpeg_pair=? WHERE id=?",
            params![name, record.owner],
        )?;
        Ok(true)
    }

    /// Every registered photograph whose file is missing (as of the last
    /// `verify_paths` or file operation), in path order, with the drive it
    /// is on when that drive is disconnected.
    pub fn offline_assets(&self) -> Result<Vec<OfflineAsset>, CatalogError> {
        Ok(self.offline_rows(&format!("a.missing=1 AND {}", self.visible_assets()), &[])?)
    }

    /// A registered photograph whose file is gone and that has the content
    /// (fingerprint) and file name of `path`: the same photograph renamed
    /// or moved into its folder outside Rawtonic (a folder renamed in
    /// Finder). Registering `path` would make a duplicate without its
    /// edits; `relink` follows it instead.
    pub fn vanished_as(&self, path: &Path) -> Result<Option<String>, CatalogError> {
        let name = path.file_name().context("No filename")?;
        let candidates: Vec<String> = self
            .conn
            .prepare("SELECT id FROM assets WHERE fingerprint=? AND size=?")?
            .query_map(
                params![
                    fingerprint(path)?,
                    i64::try_from(fs::metadata(path)?.len())?
                ],
                |r| r.get(0),
            )?
            .collect::<rusqlite::Result<_>>()?;
        for id in candidates {
            let asset = self.asset(&id)?;
            if asset.path.file_name() == Some(name) && !asset.path.is_file() {
                return Ok(Some(id));
            }
        }
        Ok(None)
    }

    /// Present, visible photographs matching a source's cheap content key.
    /// Only these candidates need full hashing to confirm a duplicate.
    pub fn content_candidates(&self, path: &Path) -> Result<Vec<PathBuf>, CatalogError> {
        let size = i64::try_from(fs::metadata(path)?.len())?;
        let fingerprint = fingerprint(path)?;
        let ids: Vec<String> = self.conn.prepare(&format!(
            "SELECT a.id FROM assets a WHERE a.size=? AND a.fingerprint=? AND a.missing=0 AND {}", self.visible_assets()
        ))?.query_map(params![size, fingerprint], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        ids.iter()
            .map(|id| self.asset(id).map(|asset| asset.path))
            .collect()
    }

    /// Size and content fingerprint (`fingerprint`) of every registered
    /// photograph and recorded companion (a RAW's JPEG), in one query: a
    /// cheap test whether a file is already in the library before importing
    /// it (the import itself still compares SHA-256 before it skips a
    /// duplicate).
    pub fn content_keys(&self) -> Result<HashSet<(u64, String)>, CatalogError> {
        Ok(self
            .conn
            .prepare(
                "SELECT size, fingerprint FROM assets WHERE removed=0
                 UNION SELECT companion_size, companion_fingerprint FROM assets
                 WHERE companion_size IS NOT NULL AND companion_fingerprint IS NOT NULL
                   AND removed=0",
            )?
            .query_map([], |r| {
                Ok((r.get::<_, i64>(0)? as u64, r.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// Whether the app moved the asset's file to the system Trash (Undo puts
    /// it back): such a photograph has left the library's views, it is not
    /// offline.
    pub fn is_trashed(&self, id: &str) -> Result<bool, CatalogError> {
        Ok(self
            .conn
            .query_row("SELECT trashed FROM assets WHERE id=?", [id], |r| r.get(0))?)
    }

    /// The asset as an offline asset (whether or not its file is there now).
    pub fn offline_asset(&self, id: &str) -> Result<OfflineAsset, CatalogError> {
        Ok(self
            .offline_rows("a.id=?", &[&id])?
            .pop()
            .context("Unknown asset")?)
    }

    /// Assets matching `filter` (SQL over `a` = assets, `r` = roots), as
    /// offline assets in path order.
    fn offline_rows(
        &self,
        filter: &str,
        args: &[&dyn rusqlite::ToSql],
    ) -> Result<Vec<OfflineAsset>> {
        let mut query = self.conn.prepare(&format!(
            "SELECT a.id,a.rel_path,r.path,r.external,a.size,r.volume_name,r.volume_path,a.mtime,
                    r.volume_id
             FROM assets a JOIN roots r ON r.id=a.root_id WHERE {filter}"
        ))?;
        let mut connected: HashMap<(String, Option<String>), bool> = HashMap::new();
        let mut assets: Vec<OfflineAsset> = query
            .query_map(args, |row| {
                let path = self.join_root(row.get(2)?, row.get(3)?, row.get(1)?);
                let name: Option<String> = row.get(5)?;
                let mount: Option<String> = row.get(6)?;
                let id: Option<String> = row.get(8)?;
                // The drive is disconnected when its mount point is gone or
                // holds another volume now (a mount point folder that stays
                // when the drive is unmounted, as /mnt folders on Linux).
                let volume = name.filter(|_| {
                    mount.is_some_and(|m| {
                        !*connected
                            .entry((m.clone(), id.clone()))
                            .or_insert_with(|| volume_mounted_at(Path::new(&m), id.as_deref()))
                    })
                });
                Ok(OfflineAsset {
                    id: row.get(0)?,
                    path,
                    size: row.get::<_, i64>(4)? as u64,
                    mtime: row.get(7)?,
                    volume,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        assets.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(assets)
    }

    /// The photographs registered in `folder` (with `recursive`, also below
    /// it) whose file is not there now, so a folder listing keeps showing
    /// them. Reads only (the missing flags follow at the next check). A
    /// photograph the app moved to the Trash is not one of them: it left the
    /// library (its record stays for Undo), it is not offline (TRS2).
    pub fn offline_in(
        &self,
        folder: &Path,
        recursive: bool,
    ) -> Result<Vec<OfflineAsset>, CatalogError> {
        let folder = resolve_moved(folder);
        let like = |prefix: &str| {
            format!(
                "{}%",
                prefix
                    .replace('\\', "\\\\")
                    .replace('%', "\\%")
                    .replace('_', "\\_")
            )
        };
        let visible = self.visible_assets_for_listing(Some(&folder));
        let candidates = if let Ok(relative) = folder.strip_prefix(&self.directory) {
            let prefix = if relative.as_os_str().is_empty() {
                String::new()
            } else {
                format!("{}/", portable_relative(relative)?)
            };
            self.offline_rows(
                &format!("r.external=0 AND a.rel_path LIKE ? ESCAPE '\\' AND {visible}"),
                &[&like(&prefix)],
            )?
        } else {
            let path = folder.to_string_lossy().into_owned();
            // External roots store native absolute paths, unlike portable
            // session-relative paths. Use their native descendant separator.
            let descendants = folder.join("").to_string_lossy().into_owned();
            self.offline_rows(
                &format!("r.external=1 AND (r.path=? OR r.path LIKE ? ESCAPE '\\') AND {visible}"),
                &[&path, &like(&descendants)],
            )?
        };
        Ok(candidates
            .into_iter()
            .filter(|asset| {
                (if recursive {
                    asset.path.starts_with(&folder)
                } else {
                    asset.path.parent() == Some(folder.as_path())
                }) && !asset.path.is_file()
            })
            .collect())
    }

    /// Relinks one photograph to the file the user located at `to`: the file
    /// must be the same photograph (size and the content fingerprint taken
    /// when it was registered), whatever its name. With `nearby`, the other
    /// missing photographs of its old folder (and below) are looked for at
    /// the same places in the new folder, as `relink_folder` does. Files are
    /// only read; the library's record of their place changes in one
    /// transaction.
    pub fn relink(&self, id: &str, to: &Path, nearby: bool) -> Result<RelinkReport, CatalogError> {
        let asset = self.asset(id)?;
        ensure!(
            !asset.path.is_file(),
            "This photograph is not missing: its file is at {}",
            asset.path.display()
        );
        let to = to.canonical().context("The located file cannot be read")?;
        ensure!(to.is_file(), "Locate a file, not a folder");
        ensure!(
            fingerprint(&to)? == asset.fingerprint,
            "{} is not this photograph: its size or content differs",
            to.display()
        );
        ensure!(
            self.place_for(&to)?.is_some(),
            "Session photographs must be inside the session folder; copy the file in with Ingest"
        );
        if let Some(other) = self.asset_at(&to)? {
            ensure!(
                other.id == asset.id,
                "{} is already another photograph of this library",
                to.display()
            );
        }
        let mut moved = vec![(asset.id.clone(), to.clone())];
        let mut report = RelinkReport::default();
        if nearby && let (Some(from), Some(into)) = (asset.path.parent(), to.parent()) {
            let (found, places) = self.relink_plan(from, into, Some(&asset.id))?;
            report = found;
            moved.extend(places);
        }
        let tx = self.conn.unchecked_transaction()?;
        self.apply_places(&tx, &moved)?;
        crate::sensor_kind::forget_reads_of_other_files(&tx, moved.iter().map(|(id, _)| id))?;
        tx.commit()?;
        report.relinked.insert(0, (asset.path, to));
        Ok(report)
    }

    /// Relinks a folder that moved or was renamed (a drive copied or
    /// mounted elsewhere): every missing photograph registered in `from` or
    /// below is looked for at the same place in `to`, and relinked when that
    /// file is the same photograph (size and fingerprint). Files are only
    /// read; all relinks commit together.
    pub fn relink_folder(&self, from: &Path, to: &Path) -> Result<RelinkReport, CatalogError> {
        let to = to
            .canonical()
            .context("The located folder cannot be read")?;
        ensure!(to.is_dir(), "Locate a folder");
        ensure!(
            self.place_for(&to.join("_"))?.is_some(),
            "Session photographs must be inside the session folder; copy them in with Ingest"
        );
        let (report, moved) = self.relink_plan(&resolve_moved(from), &to, None)?;
        let tx = self.conn.unchecked_transaction()?;
        self.apply_places(&tx, &moved)?;
        crate::sensor_kind::forget_reads_of_other_files(&tx, moved.iter().map(|(id, _)| id))?;
        tx.commit()?;
        Ok(report)
    }

    /// Which missing photographs below `from` are at the same place below
    /// `to` (except `skip`), checked by size and fingerprint.
    fn relink_plan(
        &self,
        from: &Path,
        to: &Path,
        skip: Option<&str>,
    ) -> Result<(RelinkReport, Vec<(String, PathBuf)>)> {
        let mut report = RelinkReport::default();
        let mut moved = Vec::new();
        // Every registered photograph below `from` whose file is gone, not
        // only those already flagged missing: a folder moved in Finder since
        // the last check is relinked too.
        for asset in self.offline_rows("1=1", &[])? {
            let Ok(below) = asset.path.strip_prefix(from) else {
                continue;
            };
            if Some(asset.id.as_str()) == skip || asset.path.is_file() {
                continue;
            }
            let candidate = to.join(below);
            if !candidate.is_file() {
                report.not_found += 1;
                continue;
            }
            let registered = self.asset(&asset.id)?;
            let same = fs::metadata(&candidate).is_ok_and(|m| m.len() == registered.size)
                && fingerprint(&candidate).is_ok_and(|f| f == registered.fingerprint);
            if !same {
                report.mismatched.push(candidate);
                continue;
            }
            if self
                .asset_at(&candidate)?
                .is_some_and(|other| other.id != asset.id)
                || self.place_for(&candidate)?.is_none()
            {
                report.taken.push(candidate);
                continue;
            }
            report
                .relinked
                .push((asset.path.clone(), candidate.clone()));
            moved.push((asset.id, candidate));
        }
        Ok((report, moved))
    }

    /// Marks the asset registered at `path`, or every asset below that folder,
    /// as missing or present; finding an original present clears its trash state.
    /// Returns how many matched.
    pub fn set_missing_at(&self, path: &Path, missing: bool) -> Result<usize, CatalogError> {
        Ok(self.set_path_status(path, missing, false)?)
    }

    /// System Trash and undo keep identity/memberships while hiding the
    /// deleted photograph, independently of whether its drive is mounted.
    pub fn set_trashed_at(&self, path: &Path, trashed: bool) -> Result<usize, CatalogError> {
        Ok(self.set_path_status(path, trashed, true)?)
    }

    fn set_path_status(&self, path: &Path, missing: bool, trash_operation: bool) -> Result<usize> {
        let status = if trash_operation {
            "missing=?1,trashed=?1"
        } else {
            "missing=?1,trashed=CASE WHEN ?1 THEN trashed ELSE 0 END"
        };
        let path = resolve_moved(path);
        let like = |prefix: &str| {
            let prefix = format!("{}/", prefix.replace('\\', "/"));
            format!(
                "{}%",
                prefix
                    .replace('\\', "\\\\")
                    .replace('%', "\\%")
                    .replace('_', "\\_")
            )
        };
        let changed = if let Ok(relative) = path.strip_prefix(&self.directory) {
            // Not a place a library can store (a name with a backslash on
            // Unix): no stored photograph is there.
            let Ok(rel) = portable_relative(relative) else {
                return Ok(0);
            };
            self.conn.execute(
                &format!(
                    "UPDATE assets SET {status} WHERE root_id='session'
                   AND (replace(rel_path,char(92),'/')=? OR replace(rel_path,char(92),'/') LIKE ? ESCAPE '\\')"
                ),
                params![missing, rel, like(&rel)],
            )?
        } else {
            let folder = path.to_string_lossy().replace('\\', "/");
            let parent = path
                .parent()
                .context("No parent")?
                .to_string_lossy()
                .replace('\\', "/");
            let name = path.file_name().context("No filename")?.to_string_lossy();
            self.conn.execute(
                &format!(
                    "UPDATE assets SET {status} WHERE
                   (replace(rel_path,char(92),'/')=? AND root_id IN (SELECT id FROM roots WHERE external=1 AND replace(path,char(92),'/')=?))
                   OR root_id IN (SELECT id FROM roots WHERE external=1
                                  AND (replace(path,char(92),'/')=? OR replace(path,char(92),'/') LIKE ? ESCAPE '\\'))"
                ),
                params![
                    missing,
                    name.as_ref(),
                    parent,
                    folder,
                    like(&folder)
                ],
            )?
        };
        Ok(changed)
    }

    /// Forgets for good the photographs registered at `path`, or at or
    /// below it when it was a folder, inside this library's own folder
    /// (files deleted permanently: the emptied session Trash). Their
    /// records go with their versions, recipes, masks, metadata and album
    /// memberships. Paths outside the library's folder are refused. Running
    /// it again finds nothing. Returns how many were forgotten.
    pub fn forget_at(&self, path: &Path) -> Result<usize, CatalogError> {
        let path = resolve_moved(path);
        let relative = path.strip_prefix(&self.directory).with_context(|| {
            format!(
                "{} is outside {}; its records are kept",
                path.display(),
                self.directory.display()
            )
        })?;
        ensure!(
            !relative.as_os_str().is_empty(),
            "The library folder itself cannot be forgotten"
        );
        let rel = portable_relative(relative)?;
        let rel = rel.as_str();
        let like = format!(
            "{}/%",
            rel.replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_")
        );
        let tx = rusqlite::Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let ids: Vec<String> = tx
            .prepare(
                "SELECT id FROM assets WHERE root_id='session'
                   AND (rel_path=? OR rel_path LIKE ? ESCAPE '\\')",
            )?
            .query_map(params![rel, like], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let mut blob_hashes = HashSet::new();
        for id in &ids {
            // The cascades remove these references, so collect them first.
            let mut refs = tx.prepare_cached(
                "SELECT b.hash FROM versions v
                 JOIN recipes r ON r.version_id=v.id
                 JOIN recipe_blob_refs b ON b.recipe_id=r.id
                 WHERE v.asset_id=?1
                 UNION ALL
                 SELECT b.hash FROM versions v
                 JOIN snapshots s ON s.version_id=v.id
                 JOIN snapshot_blob_refs b ON b.snapshot_key=s.key
                 WHERE v.asset_id=?1",
            )?;
            for hash in refs.query_map([id], |r| r.get::<_, String>(0))? {
                blob_hashes.insert(hash?);
            }
            tx.execute(
                "DELETE FROM masks WHERE version_id IN (SELECT id FROM versions WHERE asset_id=?)",
                [id],
            )?;
            tx.execute("DELETE FROM assets WHERE id=?", [id])?;
        }
        // Hash indexes check surviving recipes and snapshots, including
        // those of other photos. General cleanup still uses prune_blobs.
        if !blob_hashes.is_empty() {
            let mut prune = tx.prepare_cached(
                "DELETE FROM recipe_blobs WHERE hash=?1
                 AND NOT EXISTS (SELECT 1 FROM recipe_blob_refs WHERE hash=?1)
                 AND NOT EXISTS (SELECT 1 FROM snapshot_blob_refs WHERE hash=?1)",
            )?;
            for hash in blob_hashes {
                prune.execute([hash])?;
            }
        }
        tx.commit()?;
        Ok(ids.len())
    }

    pub fn checkpoint(&self) -> Result<(), CatalogError> {
        self.conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")?;
        Ok(())
    }

    /// Every catalog folder (an external folder holding registered
    /// photographs, wherever they were found, followed or relinked to), with
    /// how many photographs it holds (not those in Trash), how many of those are missing (as of
    /// the last check) and the drive it was registered on. In path order;
    /// nothing is read from disk.
    pub fn folders(&self) -> Result<Vec<FolderRecord>, CatalogError> {
        let mut query = self.conn.prepare(
            "SELECT r.path,r.volume_id,r.volume_name,r.volume_path,
                    count(a.id),coalesce(sum(a.missing),0),r.volume_kind
             FROM roots r JOIN assets a ON a.root_id=r.id
             WHERE r.external=1 AND a.trashed=0 AND a.removed=0 GROUP BY r.id ORDER BY r.path",
        )?;
        let rows = query.query_map([], |r| {
            Ok(FolderRecord {
                path: PathBuf::from(r.get::<_, String>(0)?),
                volume_id: r.get(1)?,
                volume_name: r.get(2)?,
                volume_kind: r
                    .get::<_, Option<String>>(6)?
                    .map(|value| volume::VolumeKind::from_record(&value)),
                volume_path: r.get::<_, Option<String>>(3)?.map(PathBuf::from),
                photos: r.get::<_, i64>(4)? as usize,
                missing: r.get::<_, i64>(5)? as usize,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The photographs registered inside the catalog's own folder (copied
    /// in), not in Trash, by the folder they are in (path order). Folders
    /// holding none are absent; nothing is read from disk.
    pub fn internal_folder_counts(&self) -> Result<Vec<(PathBuf, usize)>, CatalogError> {
        let mut query = self.conn.prepare(
            "SELECT a.rel_path FROM assets a JOIN roots r ON r.id=a.root_id
             WHERE r.external=0 AND a.trashed=0 AND a.removed=0",
        )?;
        let mut counts = std::collections::BTreeMap::<PathBuf, usize>::new();
        for relative in query.query_map([], |r| r.get::<_, String>(0))? {
            if let Some(folder) = self.join_root(String::new(), false, relative?).parent() {
                *counts.entry(folder.to_path_buf()).or_default() += 1;
            }
        }
        Ok(counts.into_iter().collect())
    }

    /// Records the editor state of the virtual copy `copy` of `asset` (a
    /// version beside the primary one), so the copy stays listed and
    /// editable while the photograph is offline. The copy's own sidecar
    /// (`<photo>.<copy>.rrdata`) is derived from it while the file is there.
    /// Its snapshots are the library's (`Library::add_snapshot`); those the
    /// state carries are taken over only when the copy is first recorded
    /// (a copy's sidecar adopted). A copy first recorded takes its
    /// photograph's flag, one recorded again (`remove_copy`) its own.
    pub fn save_copy_state(
        &self,
        asset: &str,
        copy: &str,
        state: &Value,
    ) -> Result<(), CatalogError> {
        ensure!(valid_copy_id(copy), "Not a virtual copy id: {copy}");
        let carried = snapshots::in_state(state);
        let mut state = state.clone();
        snapshots::strip(&mut state);
        rawtonic_metadata::resources::visit_sidecar_recipes(&mut state, |recipe| {
            rawtonic_metadata::resources::localize(recipe, &self.directory);
        });
        let text = serde_json::to_string(&state)?;
        ensure!(text.len() <= 64 * 1024 * 1024, "Recipe too large");
        let tx = rusqlite::Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let updated = tx.execute(
            "UPDATE versions SET legacy_state=? WHERE asset_id=? AND name=? AND is_primary=0",
            params![text, asset, copy],
        )?;
        if updated == 0 {
            let version = Uuid::new_v4().to_string();
            // A new copy starts with its photograph's flag, as it starts
            // with its rating, label and keywords; from then on the flag
            // is its own (`set_item_flags`). One the library forgot
            // (`remove_copy`) gets its own back.
            tx.execute(
                "INSERT INTO versions(id,asset_id,name,is_primary,legacy_state,flag) VALUES(?1,?2,?3,0,?4,\
                 coalesce((SELECT flag FROM forgotten_copies WHERE asset_id=?2 AND copy=?3),\
                          (SELECT flag FROM metadata WHERE asset_id=?2), 0))",
                params![version, asset, copy, text],
            )?;
            tx.execute(
                "DELETE FROM forgotten_copies WHERE asset_id=? AND copy=?",
                params![asset, copy],
            )?;
            snapshots::insert(&tx, &self.directory, &version, &carried)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// The recorded editor state of a virtual copy, with its snapshots.
    pub fn copy_state(&self, asset: &str, copy: &str) -> Result<Option<Value>, CatalogError> {
        let row: Option<(String, Option<String>)> = self
            .conn
            .query_row(
                "SELECT id,legacy_state FROM versions WHERE asset_id=? AND name=? AND is_primary=0",
                params![asset, copy],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((version, Some(text))) = row else {
            return Ok(None);
        };
        let mut value = serde_json::from_str(&text)?;
        rawtonic_metadata::resources::visit_sidecar_recipes(&mut value, |recipe| {
            rawtonic_metadata::resources::resolve(recipe, &self.directory);
        });
        let snapshots = self.snapshots(&version)?;
        if !snapshots.is_empty() {
            snapshots::set_in_state(&mut value, &snapshots)?;
        }
        Ok(Some(value))
    }

    /// The ids of the virtual copies recorded for `asset`, in id order.
    pub fn copies(&self, asset: &str) -> Result<Vec<String>, CatalogError> {
        Ok(self
            .conn
            .prepare("SELECT name FROM versions WHERE asset_id=? AND is_primary=0 ORDER BY name")?
            .query_map([asset], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// Forgets a virtual copy (its sidecar was deleted). Its flag and album
    /// memberships come back when it is recorded again. Returns whether one
    /// was recorded.
    pub fn remove_copy(&self, asset: &str, copy: &str) -> Result<bool, CatalogError> {
        let tx = self.conn.unchecked_transaction()?;
        // Its flag and album memberships are kept for when it is recorded
        // again (the Undo of its Trash restores the sidecar); albums list
        // only recorded copies.
        tx.execute(
            "INSERT OR REPLACE INTO forgotten_copies(asset_id,copy,flag)
             SELECT asset_id,name,flag FROM versions WHERE asset_id=? AND name=? AND is_primary=0",
            params![asset, copy],
        )?;
        let removed = tx.execute(
            "DELETE FROM versions WHERE asset_id=? AND name=? AND is_primary=0",
            params![asset, copy],
        )? > 0;
        tx.commit()?;
        prune_blobs(&self.conn)?;
        Ok(removed)
    }
}

/// A virtual copy id as the editor makes them (six lower-case hex digits,
/// the `<photo>.<id>.rrdata` sidecar name).
pub fn valid_copy_id(copy: &str) -> bool {
    rawtonic_metadata::photo_ref::is_editor_id(copy)
}

/// A catalog folder as `Library::folders` reads it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderRecord {
    pub path: PathBuf,
    /// Registered photographs in it.
    pub photos: usize,
    /// Of those, the ones whose file was missing at the last check.
    pub missing: usize,
    /// The drive it was registered on (identity, name, mount point then).
    pub volume_id: Option<String>,
    pub volume_name: Option<String>,
    pub volume_kind: Option<volume::VolumeKind>,
    pub volume_path: Option<PathBuf>,
}

/// After an asset moved to `path` (relinked, or a move followed): the XMP
/// digest the library keeps belongs to the sidecar at the old place. When the
/// sidecar did not come along (only the photograph was moved), the next sync
/// would take the missing file for an external change and refuse forever, so
/// the digest is dropped: with no XMP at the new place the next sync writes
/// one, and an unrelated XMP there stays a conflict to review, never
/// replaced. A sidecar that moved with the photograph keeps its digest.
fn forget_xmp_left_behind(tx: &Connection, id: &str, path: &Path) -> Result<()> {
    let digests: Option<(Option<String>, Option<String>)> = tx
        .query_row(
            "SELECT xmp_hash,xmp_publishing FROM metadata WHERE asset_id=?",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((hash, publishing)) = digests else {
        return Ok(());
    };
    if hash.is_none() && publishing.is_none() {
        return Ok(());
    }
    let here = rawtonic_metadata::sidecar_path(path)
        .and_then(|sidecar| rawtonic_metadata::read_xmp_bytes(&sidecar).ok())
        .map(|bytes| rawtonic_fs::sha256_hex(&bytes));
    if here.is_some() && here == publishing {
        // A publish a crash cut off, moved along: the library's own.
        tx.execute(
            "UPDATE metadata SET xmp_hash=xmp_publishing, xmp_publishing=NULL WHERE asset_id=?",
            [id],
        )?;
    } else if hash.is_some() && here != hash {
        tx.execute(
            "UPDATE metadata SET xmp_hash=NULL, xmp_publishing=NULL, xmp_status='pending' WHERE asset_id=?",
            [id],
        )?;
    }
    Ok(())
}

/// Makes `payload` the head recipe of `version` (a new history entry unless
/// it is the head already).
fn write_recipe(tx: &Connection, version: &str, payload: &str) -> Result<()> {
    let mut stored: Value = serde_json::from_str(payload)?;
    let hashes = store_blobs(tx, &mut stored)?;
    let payload = serde_json::to_string(&stored)?;
    let payload = payload.as_str();
    let head: Option<i64> =
        tx.query_row("SELECT head FROM versions WHERE id=?", [version], |r| {
            r.get(0)
        })?;
    let old: Option<String> = head
        .map(|id| tx.query_row("SELECT payload FROM recipes WHERE id=?", [id], |r| r.get(0)))
        .transpose()?;
    if old.as_deref() != Some(payload) {
        tx.execute(
            "INSERT INTO recipes(version_id,parent,payload) VALUES(?,?,?)",
            params![version, head, payload],
        )?;
        let id = tx.last_insert_rowid();
        refer_blobs(tx, id, &hashes)?;
        tx.execute(
            "UPDATE versions SET head=? WHERE id=?",
            params![id, version],
        )?;
    }
    Ok(())
}

/// Recipe strings from this length on are stored once (`recipe_blobs`).
pub(crate) const BLOB_MIN_LEN: usize = 16 * 1024;
const BLOB_PREFIX: &str = "rawtonic-blob:sha256:";

/// Moves the long strings of `value` (data URLs of masks and analyses) into
/// `recipe_blobs`, leaving references; returns their hashes.
fn store_blobs(tx: &Connection, value: &mut Value) -> Result<Vec<String>> {
    let mut hashes = Vec::new();
    let mut error = None;
    visit_strings(value, &mut |text| {
        if text.len() < BLOB_MIN_LEN || error.is_some() {
            return;
        }
        let hash = rawtonic_fs::sha256_hex(text.as_bytes());
        match tx.execute(
            "INSERT OR IGNORE INTO recipe_blobs(hash,data) VALUES(?,?)",
            params![hash, text.as_str()],
        ) {
            Ok(_) => {
                *text = format!("{BLOB_PREFIX}{hash}");
                hashes.push(hash);
            }
            Err(e) => error = Some(e),
        }
    });
    if let Some(e) = error {
        return Err(e.into());
    }
    hashes.sort();
    hashes.dedup();
    Ok(hashes)
}

fn refer_blobs(tx: &Connection, recipe: i64, hashes: &[String]) -> Result<()> {
    for hash in hashes {
        tx.execute(
            "INSERT OR IGNORE INTO recipe_blob_refs(recipe_id,hash) VALUES(?,?)",
            params![recipe, hash],
        )?;
    }
    Ok(())
}

/// Puts the stored strings back in place of their references.
fn load_blobs(conn: &Connection, value: &mut Value) -> Result<()> {
    let mut error = None;
    visit_strings(value, &mut |text| {
        let Some(hash) = text.strip_prefix(BLOB_PREFIX) else {
            return;
        };
        if error.is_some() {
            return;
        }
        match conn.query_row("SELECT data FROM recipe_blobs WHERE hash=?", [hash], |r| {
            r.get::<_, String>(0)
        }) {
            Ok(data) => *text = data,
            Err(e) => error = Some(e),
        }
    });
    match error {
        Some(e) => Err(e.into()),
        None => Ok(()),
    }
}

fn visit_strings(value: &mut Value, visit: &mut impl FnMut(&mut String)) {
    match value {
        Value::String(text) => visit(text),
        Value::Array(items) => items.iter_mut().for_each(|v| visit_strings(v, visit)),
        Value::Object(map) => map.values_mut().for_each(|v| visit_strings(v, visit)),
        _ => {}
    }
}

/// Sweeps all stored strings no recipe or snapshot refers to any more.
pub(crate) fn prune_blobs(tx: &Connection) -> Result<()> {
    tx.execute(
        "DELETE FROM recipe_blobs WHERE hash NOT IN (SELECT hash FROM recipe_blob_refs)
         AND hash NOT IN (SELECT hash FROM snapshot_blob_refs)",
        [],
    )?;
    Ok(())
}

/// Stores an asset's metadata (its XMP is to be written again) and the
/// search text it gives.
fn write_metadata(tx: &Connection, id: &str, metadata: &Metadata) -> Result<()> {
    ensure!(
        tx.execute(
            "UPDATE metadata SET rating=?,label=?,flag=?,data=?,xmp_status='pending',from_camera=0 WHERE asset_id=?",
            params![
                metadata.rating,
                metadata.label,
                metadata.flag,
                serde_json::to_string(metadata)?,
                id
            ]
        )? == 1,
        "Unknown asset"
    );
    tx.execute(
        "UPDATE assets SET search_text=? WHERE id=?",
        params![search_text(metadata), id],
    )?;
    Ok(())
}

/// What a library search finds an asset by besides its path: keywords,
/// title, description, creator and the IPTC fields (city, country, …).
fn search_text(metadata: &Metadata) -> String {
    format!(
        "{} {} {} {} {}",
        metadata.keywords.join(" "),
        metadata.title,
        metadata.description,
        metadata.creator,
        metadata
            .iptc
            .values()
            .cloned()
            .collect::<Vec<_>>()
            .join(" ")
    )
}

/// The editor's prefix for keywords the user typed (other tags come from
/// automatic tagging).
const USER_TAG_PREFIX: &str = "user:";

/// Sets the colour label and keywords from an editor state's tags.
fn set_editor_tags<'a>(meta: &mut Metadata, tags: impl IntoIterator<Item = &'a str>) {
    meta.keywords.clear();
    meta.label.clear();
    for tag in tags {
        if let Some(label) = labels::from_editor_tag(tag) {
            meta.label = label;
        } else {
            // The editor marks keywords the user typed with `user:`;
            // the catalog and XMP store the keyword itself.
            let keyword = tag.strip_prefix(USER_TAG_PREFIX).unwrap_or(tag);
            if !meta.keywords.iter().any(|k| k == keyword) {
                meta.keywords.push(keyword.to_string());
            }
        }
    }
}

/// The metadata of a virtual copy: its photograph's `metadata` with the
/// rating, colour label and keywords the copy's own editor state holds
/// (the copy has none of them when it has no tags), as the library shows
/// the copy.
pub fn copy_metadata(mut metadata: Metadata, rating: u8, tags: Option<&[String]>) -> Metadata {
    metadata.rating = Rating::clamped(rating).stars();
    set_editor_tags(
        &mut metadata,
        tags.into_iter().flatten().map(String::as_str),
    );
    metadata
}

/// A photograph's editor state with the library's rating, keywords and
/// label. A photograph never edited has no state of its own; when the library
/// holds such metadata for it (set by `rawtonic rate`, adopted from an XMP or
/// imported), it gets a state that carries it, so the app shows what the
/// library holds. Its adjustments stay null: the photo still opens with the
/// defaults of a never-edited photo, not as an (empty) saved recipe.
fn with_library_metadata(state: Option<Value>, meta: Metadata) -> Option<Value> {
    let mut state = match state {
        Some(state) => state,
        None if meta.rating > 0 || !meta.keywords.is_empty() || !meta.label.is_empty() => {
            json!({"version": 1, "rating": 0, "tags": [], "adjustments": null})
        }
        None => return None,
    };
    apply_editor_metadata(&mut state, meta);
    Some(state)
}

/// Puts `meta`'s rating, keywords and colour label into the editor state
/// `state` as the editor holds them (rating, `tags`, `colorLabel`): the
/// form a virtual copy's own metadata takes (`copy_metadata` reads it back).
pub fn apply_editor_metadata(state: &mut Value, meta: Metadata) {
    state["rating"] = json!(meta.rating);
    // Keywords the stored state has as automatic tags stay automatic; all
    // others, including keywords adopted from an XMP, are the user's.
    let automatic: HashSet<String> = state
        .get("tags")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|tag| !tag.starts_with(USER_TAG_PREFIX) && !labels::is_editor_tag(tag))
        .map(str::to_string)
        .collect();
    let mut tags: Vec<String> = meta
        .keywords
        .into_iter()
        .map(|keyword| {
            if automatic.contains(&keyword) || keyword.starts_with(USER_TAG_PREFIX) {
                keyword
            } else {
                format!("{USER_TAG_PREFIX}{keyword}")
            }
        })
        .collect();
    if !meta.label.is_empty() {
        tags.push(labels::editor_tag(&meta.label));
    }
    state["tags"] = json!(tags);
    if let Some(a) = state.get_mut("adjustments").filter(|a| a.is_object()) {
        a["colorLabel"] = json!(meta.label);
    }
}

/// Whether the volume `id` recorded at `mount` is mounted there now: the
/// folder exists and, when both identities are known, holds that volume (not
/// an empty mount point folder on the system disk). Without an identity the
/// folder decides.
fn volume_mounted_at(mount: &Path, id: Option<&str>) -> bool {
    if !mount.is_dir() {
        return false;
    }
    match (id, volume::volume_of(mount)) {
        (Some(id), Some(now)) => now.id == id,
        _ => true,
    }
}

/// Registers a root once. A new external root records the volume its
/// folder is on (identity, name, mount point) for `follow_volumes` and for
/// telling a disconnected drive from a missing file.
fn insert_root(conn: &Connection, root: &str, root_path: &str) -> Result<()> {
    let external = root != "session";
    let added = conn.execute(
        "INSERT OR IGNORE INTO roots(id,path,external) VALUES(?,?,?)",
        params![root, root_path, i32::from(external)],
    )?;
    if added == 1 {
        log::info!("Registered the folder {root_path} as record {root}");
    }
    if added == 1
        && external
        && let Some(volume) = volume::volume_of(Path::new(root_path))
    {
        record_volume(conn, root, &volume)?;
    }
    Ok(())
}

fn record_volume(conn: &Connection, root: &str, volume: &Volume) -> Result<()> {
    conn.execute(
        "UPDATE roots SET volume_id=?,volume_name=?,volume_path=?,volume_kind=? WHERE id=?",
        params![
            volume.id,
            volume.name,
            volume.mount_point.to_string_lossy().as_ref(),
            volume.kind.as_str(),
            root
        ],
    )?;
    Ok(())
}

impl Library {
    /// Records `volume` as the drive of the catalog folder `folder` (normally
    /// read from the system when the folder is registered; tests and tools
    /// set it directly).
    pub fn set_folder_volume(&self, folder: &Path, volume: &Volume) -> Result<(), CatalogError> {
        let folder = resolve_moved(folder);
        ensure!(
            self.conn.query_row(
                "SELECT count(*) FROM roots WHERE external=1 AND path=?",
                [folder.to_string_lossy().as_ref()],
                |r| r.get::<_, i64>(0)
            )? == 1,
            "No catalog folder is registered at {}",
            folder.display()
        );
        Ok(record_volume(
            &self.conn,
            &one_root::root_for(&self.conn, &folder)?,
            volume,
        )?)
    }

    /// Runs `step` inside `mark_changed_elsewhere`'s transaction after each
    /// photograph it marks, so a test can fail that mark as a full disk
    /// would.
    #[cfg(any(test, feature = "test-support"))]
    pub fn fail_when_marking(&self, step: MarkStep) {
        *self.markings.lock().unwrap_or_else(|e| e.into_inner()) = Some(step);
    }

    /// Makes the next XMP sidecar write stop right after the new sidecar is
    /// published, before the library commits its digest, as a kill there
    /// would (the write returns an error and commits nothing more).
    #[cfg(any(test, feature = "test-support"))]
    pub fn crash_after_next_xmp_publish(&self) {
        self.crash_after_publish
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

/// The root id of an external (catalog) folder.
fn external_root_key(folder: &Path) -> String {
    format!(
        "external-{:032x}",
        xxhash_rust::xxh3::xxh3_128(folder.to_string_lossy().as_bytes())
    )
}

/// The canonical form of a path that may no longer (or not yet) exist: its
/// nearest existing ancestor canonicalized, the rest appended name by name
/// (so a `/` the frontend joined with becomes the native separator).
pub(crate) fn resolve_moved(path: &Path) -> PathBuf {
    if let Ok(canonical) = path.canonical() {
        return canonical;
    }
    for ancestor in path.ancestors().skip(1) {
        if let Ok(mut canonical) = ancestor.canonical() {
            canonical.extend(path.strip_prefix(ancestor).unwrap_or(path).components());
            return canonical;
        }
    }
    path.to_path_buf()
}

/// The library (session or catalog) whose folder holds a photograph another
/// library added where it is. It owns that file: its latest edit is there,
/// so the other library neither exports it as its own nor trashes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Owner {
    pub directory: PathBuf,
    /// Its name as the user knows it (the folder's name when its manifest
    /// cannot be read).
    pub name: String,
}

impl Library {
    /// The other library whose folder holds `path`, if any.
    pub fn owner_elsewhere(&self, path: &Path) -> Option<Owner> {
        let directory = session_for(path).filter(|library| *library != self.directory)?;
        let name = library_name(&directory);
        Some(Owner { directory, name })
    }
}

/// The name of the library (session or catalog) at `directory` as the user
/// knows it: its manifest's, else its folder's.
pub fn library_name(directory: &Path) -> String {
    subset::read_manifest(directory)
        .map(|manifest| manifest.name)
        .ok()
        .filter(|name| !name.trim().is_empty())
        .or_else(|| {
            directory
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
        })
        .unwrap_or_default()
}

/// The library (session or catalog) folder holding `path`, by its manifest
/// ([`LibraryLayout::holding`]); ordinary folders stay standalone.
pub fn session_for(path: &Path) -> Option<PathBuf> {
    LibraryLayout::holding(path).map(LibraryLayout::into_directory)
}

#[cfg(test)]
mod file_safety_tests {
    use super::*;

    fn add(lib: &Library, name: &str) -> Asset {
        let photo = lib.directory.join("Capture").join(name);
        rawtonic_fs::atomic_write(&photo, name).unwrap();
        lib.add_asset(&photo).unwrap()
    }

    #[test]
    fn editor_save_keeps_metadata_committed_while_waiting_for_the_writer() {
        // Release the competing writer exactly when the editor requests
        // its write transaction. No sleeps or races between test threads.
        thread_local! { static WRITER: std::cell::RefCell<Option<Library>> = const { std::cell::RefCell::new(None) }; }
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::create(dir.path(), "Shoot", Mode::Session).unwrap();
        let asset = add(&lib, "photo.ARW");
        let writer = Library::open(dir.path()).unwrap();
        writer.conn.execute_batch("BEGIN IMMEDIATE").unwrap();
        write_metadata(
            &writer.conn,
            &asset.id,
            &Metadata {
                title: "CLI title".into(),
                ..Default::default()
            },
        )
        .unwrap();
        WRITER.replace(Some(writer));
        lib.conn
            .busy_handler(Some(|_| {
                WRITER
                    .take()
                    .is_some_and(|writer| writer.conn.execute_batch("COMMIT").is_ok())
            }))
            .unwrap();
        lib.save_editor_state(&asset.id, &json!({"rating":3}))
            .unwrap();
        let saved = lib.metadata(&asset.id).unwrap();
        assert_eq!(saved.rating, 3);
        assert_eq!(saved.title, "CLI title");
    }

    #[test]
    fn same_stem_candidates_include_different_case_without_conflating_distinct_packets() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::create(dir.path(), "Shoot", Mode::Session).unwrap();
        let a = add(&lib, "a.ARW");
        let other = add(&lib, "A.DNG");
        let candidates = lib
            .same_stem_assets(&a.path, &rawtonic_metadata::sidecars::Sidecars::new())
            .unwrap();
        assert!(candidates.iter().any(|(id, _)| *id == other.id));
        let ignores_case = a.path.with_file_name("A.ARW").exists();
        assert_eq!(lib.xmp_shared(&a.path).unwrap(), ignores_case);
        assert_eq!(lib.xmp_shared(&other.path).unwrap(), ignores_case);
    }

    #[test]
    fn a_recipe_change_during_xmp_publication_is_still_pending() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::create(dir.path(), "Shoot", Mode::Session).unwrap();
        let a = add(&lib, "photo.ARW");
        let version = lib.primary_version(&a.id).unwrap();
        for value in [1, 2] {
            lib.save_recipe(
                &version,
                &json!({"schema_version":1,"adjustments":{"exposure":value}}),
                None,
            )
            .unwrap();
        }
        // Simulate committing another recipe after announcing the packet,
        // before its final digest update. The metadata JSON stays identical.
        lib.conn.execute_batch("CREATE TEMP TRIGGER concurrent_edit AFTER UPDATE OF xmp_publishing ON metadata
            WHEN NEW.xmp_publishing IS NOT NULL BEGIN
            UPDATE versions SET head=(SELECT parent FROM recipes WHERE id=head) WHERE asset_id=NEW.asset_id;
            UPDATE metadata SET xmp_status='pending' WHERE asset_id=NEW.asset_id;
            END;").unwrap();
        lib.sync_xmp(&a.id).unwrap();
        let status = || {
            lib.conn
                .query_row(
                    "SELECT xmp_status FROM metadata WHERE asset_id=?",
                    [&a.id],
                    |row| row.get::<_, String>(0),
                )
                .unwrap()
        };
        assert_eq!(status(), "pending");
        lib.conn
            .execute_batch("DROP TRIGGER concurrent_edit")
            .unwrap();
        lib.sync_xmp(&a.id).unwrap();
        assert_eq!(status(), "synced");
    }
}
