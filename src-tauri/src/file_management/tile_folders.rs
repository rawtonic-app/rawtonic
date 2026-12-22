// SPDX-License-Identifier: AGPL-3.0-or-later
//! Where a photograph's grid tiles are kept (THUMB1).
//!
//! A photograph in a library (session or catalog folder) has its tiles in
//! that library's `.cache/thumbnails`, beside its previews: they survive
//! the system emptying the app's cache folder and travel with the library.
//! Every other photograph's tiles are in the app's cache folder.
//!
//! A library on another volume than the app's cache (an external drive, a
//! network share) is read through the app's cache folder: the grid never
//! waits for that volume to show a cached tile. A copy goes to the library
//! in the background, and is taken from there when the app's folder does
//! not have the tile (another computer, an emptied cache).
use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::time::{Duration, Instant};

use rawtonic_catalog::layout::LibraryLayout;

use crate::state::lock::lock_recover;

/// The folders of one photograph's tiles.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TileFolders {
    /// Read first, written, and what the webview is given paths into.
    pub own: PathBuf,
    /// Asked when `own` does not have a tile.
    pub other: Option<PathBuf>,
    /// `other` is a library on another volume: it keeps a copy of each tile.
    /// Otherwise `other` is the app's folder and its tiles move to `own`.
    pub copies: bool,
}

/// The tiles folder of the library in `directory`.
pub(crate) fn of_library(directory: &Path) -> PathBuf {
    directory.join(".cache").join("thumbnails")
}

/// Whether the tiles folder of the library in `directory`, or the `.cache`
/// it is in, is something else than a folder of its own (a link leads out of
/// the library). A missing one is made by `prepare`.
fn leads_elsewhere(directory: &Path) -> bool {
    [directory.join(".cache"), of_library(directory)]
        .iter()
        .any(|folder| match fs::symlink_metadata(folder) {
            Ok(metadata) => !metadata.is_dir(),
            Err(error) => error.kind() != std::io::ErrorKind::NotFound,
        })
}

/// Where the library with the tiles folder `folder` is, by the path alone;
/// none for the app's folder.
fn library_of(folder: &Path) -> Option<&Path> {
    folder
        .parent()
        .filter(|cache| cache.file_name().is_some_and(|name| name == ".cache"))
        .and_then(Path::parent)
}

/// Whether `a` and `b` are on one volume, as far as the system says.
fn same_volume(a: &Path, b: &Path) -> bool {
    use rawtonic_fs::volume::mount_of;
    match (mount_of(a), mount_of(b)) {
        (Ok(a), Ok(b)) => !a.network && a.mount_point == b.mount_point,
        _ => false,
    }
}

/// Whether the library in `directory` is on the volume of the app's folder
/// `app`; asked of the system once per library and run.
pub(crate) fn beside_app_cache(directory: &Path, app: &Path) -> bool {
    static KNOWN: LazyLock<Mutex<HashMap<(PathBuf, PathBuf), bool>>> =
        LazyLock::new(Default::default);
    let key = (directory.to_path_buf(), app.to_path_buf());
    if let Some(known) = lock_recover(&KNOWN).get(&key) {
        return *known;
    }
    let same = same_volume(directory, app);
    lock_recover(&KNOWN).insert(key, same);
    same
}

impl TileFolders {
    /// The folders for a photograph of `library` (none: outside libraries),
    /// with the app's folder `app`. A library whose tiles folder is a link
    /// is neither read nor written: its tiles stay in the app's folder.
    pub fn new(library: Option<&Path>, app: &Path) -> Self {
        let library = library.filter(|library| !leads_elsewhere(library));
        Self::placed(library, app, |library| beside_app_cache(library, app))
    }

    fn placed(library: Option<&Path>, app: &Path, beside: impl Fn(&Path) -> bool) -> Self {
        let app = app.to_path_buf();
        match library {
            None => Self {
                own: app,
                other: None,
                copies: false,
            },
            Some(library) if beside(library) => Self {
                own: of_library(library),
                other: Some(app),
                copies: false,
            },
            Some(library) => Self {
                own: app,
                other: Some(of_library(library)),
                copies: true,
            },
        }
    }

    /// Runs `write` for the folder the tile goes to and returns that folder.
    /// A library that cannot be written (read-only) leaves the tile to the
    /// app's folder.
    pub fn write(&self, write: impl Fn(&Path) -> anyhow::Result<()>) -> anyhow::Result<PathBuf> {
        let result = prepare(&self.own).and_then(|()| write(&self.own));
        match (&self.other, result) {
            (_, Ok(())) => Ok(self.own.clone()),
            (Some(app), Err(error)) if !self.copies => {
                log::debug!("Tile not kept in {}: {error:#}", self.own.display());
                write(app)?;
                Ok(app.clone())
            }
            (_, Err(error)) => Err(error),
        }
    }

    /// Brings the tile pair found in `other` to `own`, and returns where the
    /// pair is now (still in `other` if it could not be brought).
    pub fn adopt(&self, small: &Path, medium: &Path) -> (PathBuf, PathBuf) {
        let bring = || -> anyhow::Result<(PathBuf, PathBuf)> {
            prepare(&self.own)?;
            Ok((self.bring(small)?, self.bring(medium)?))
        };
        bring().unwrap_or_else(|error| {
            log::debug!("Tile left where it is: {error:#}");
            // One of the two may have moved: each where it is.
            let at = |file: &Path| {
                let own = file.file_name().map(|name| self.own.join(name));
                own.filter(|own| own.is_file())
                    .unwrap_or_else(|| file.to_path_buf())
            };
            (at(small), at(medium))
        })
    }

    fn bring(&self, file: &Path) -> anyhow::Result<PathBuf> {
        let name = file
            .file_name()
            .ok_or_else(|| anyhow::anyhow!("No tile name"))?;
        let target = self.own.join(name);
        if target.is_file() {
            return Ok(target);
        }
        if self.copies {
            copy_tile(file, &target)?;
        } else {
            match rawtonic_fs::rename_no_clobber(file, &target) {
                Err(error) if !target.is_file() => return Err(error.into()),
                _ => {}
            }
        }
        Ok(target)
    }

    /// The library's tiles folder these folders name, if there is one.
    pub fn of_the_library(&self) -> Option<&Path> {
        match &self.other {
            Some(library) if self.copies => Some(library),
            Some(_) => Some(&self.own),
            None => None,
        }
    }

    /// Queues the copy of the tile pair of `path_str` in `own` for the
    /// library that keeps one; `made`: just made, so it replaces a copy
    /// already there. Never waits: a full queue, a full drive or one gone
    /// meanwhile leaves it to a next lookup.
    pub fn keep_copy(&self, path_str: &str, small: &Path, medium: &Path, made: bool) {
        static COPIES: OnceLock<Copies> = OnceLock::new();
        let Some(library) = self.other.as_ref().filter(|_| self.copies) else {
            return;
        };
        COPIES
            .get_or_init(|| Copies::start(Duration::from_secs(60)))
            .queue(Copy {
                path: path_str.to_string(),
                made,
                folder: library.clone(),
                files: [small.to_path_buf(), medium.to_path_buf()],
            });
    }
}

/// How far the library's copy of a tile pair is, in this run.
enum CopyState {
    /// Waiting for the thread, or both files are in the library.
    QueuedOrKept,
    /// Not (wholly) there; `made`: a copy already there is an older tile.
    Missing { made: bool },
}

type CopyStates = Arc<Mutex<HashMap<PathBuf, CopyState>>>;

/// The thread that copies tiles to libraries on other volumes.
struct Copies {
    sender: Option<SyncSender<Copy>>,
    states: CopyStates,
}

impl Copies {
    /// `pause`: how long a library that refused a tile is left alone.
    fn start(pause: Duration) -> Self {
        let (sender, receiver) = sync_channel::<Copy>(4096);
        let states = CopyStates::default();
        let kept = states.clone();
        let thread = std::thread::Builder::new()
            .name("tile-copies".into())
            .spawn(move || {
                let mut refused: HashMap<PathBuf, Instant> = HashMap::new();
                // The tiles each library has, listed once: asking for every
                // tile would hold up the lookups on a slow share.
                let mut listed: HashMap<PathBuf, HashSet<OsString>> = HashMap::new();
                for copy in receiver {
                    let there = listed
                        .entry(copy.folder.clone())
                        .or_insert_with(|| tiles_in(&copy.folder));
                    if !copy.made && copy.names().all(|name| there.contains(name)) {
                        continue;
                    }
                    let paused = refused
                        .get(&copy.folder)
                        .is_some_and(|since| since.elapsed() < pause);
                    let whole = !paused
                        && copy.run().unwrap_or_else(|error| {
                            log::debug!("No tile copy in {}: {error:#}", copy.folder.display());
                            refused.insert(copy.folder.clone(), Instant::now());
                            false
                        });
                    if !whole && let Some(key) = copy.key() {
                        let missing = CopyState::Missing { made: copy.made };
                        lock_recover(&kept).insert(key, missing);
                    }
                }
            });
        Self {
            sender: thread.ok().map(|_| sender),
            states,
        }
    }

    fn queue(&self, mut copy: Copy) {
        let (Some(sender), Some(key)) = (&self.sender, copy.key()) else {
            return;
        };
        let mut states = lock_recover(&self.states);
        match states.get(&key) {
            Some(CopyState::QueuedOrKept) if !copy.made => return,
            Some(CopyState::Missing { made }) => copy.made |= made,
            _ => {}
        }
        let made = copy.made;
        let state = match sender.try_send(copy) {
            Ok(()) => CopyState::QueuedOrKept,
            Err(_) => CopyState::Missing { made },
        };
        states.insert(key, state);
    }
}

struct Copy {
    /// The photograph (a virtual path).
    path: String,
    made: bool,
    folder: PathBuf,
    files: [PathBuf; 2],
}

impl Copy {
    /// The copy's small tile names the pair.
    fn key(&self) -> Option<PathBuf> {
        Some(self.folder.join(self.files[0].file_name()?))
    }

    fn names(&self) -> impl Iterator<Item = &OsStr> {
        self.files.iter().filter_map(|file| file.file_name())
    }

    /// Copies what the library lacks; whether it has both files now.
    fn run(&self) -> anyhow::Result<bool> {
        prepare(&self.folder)?;
        let mut copied = false;
        let mut whole = true;
        for file in &self.files {
            let Some(name) = file.file_name() else {
                return Ok(false);
            };
            let target = self.folder.join(name);
            if !self.made && target.is_file() {
                continue;
            }
            // A tile evicted or replaced meanwhile has nothing to copy.
            if file.is_file() {
                copy_tile(file, &target)?;
                copied = true;
            } else {
                whole = false;
            }
        }
        // The copy of the tile before this one goes.
        if copied {
            super::thumbnails::index_tile(&self.folder, &self.path, &self.files[0])?;
        }
        Ok(whole)
    }
}

/// The names in the tiles folder `folder`; none if it is not one.
fn tiles_in(folder: &Path) -> HashSet<OsString> {
    if library_of(folder).is_none_or(leads_elsewhere) {
        return HashSet::new();
    }
    fs::read_dir(folder)
        .map(|entries| entries.flatten().map(|entry| entry.file_name()).collect())
        .unwrap_or_default()
}

fn copy_tile(from: &Path, to: &Path) -> anyhow::Result<()> {
    let _use = crate::storage_fs::pin_file(from);
    let bytes = fs::read(from)?;
    let mut writer = rawtonic_fs::AtomicWriter::new(to)?;
    writer.write_all(&bytes)?;
    writer.commit_regenerable_cache()
}

/// Makes a library's tiles folder where it is missing, only inside a folder
/// that is a library now: a drive disconnected or a session moved meanwhile
/// never gets its folder made again, and a link in its place is refused.
/// The app's folder is made by its owner.
fn prepare(folder: &Path) -> anyhow::Result<()> {
    let Some(library) = library_of(folder) else {
        anyhow::ensure!(folder.is_dir(), "{} is not in a library", folder.display());
        return Ok(());
    };
    anyhow::ensure!(
        LibraryLayout::at(library).is_some(),
        "{} is not in a library",
        folder.display()
    );
    let own = || {
        anyhow::ensure!(
            !leads_elsewhere(library),
            "{} is not a folder of the library",
            folder.display()
        );
        Ok(())
    };
    // Before anything is made: `create_dir` follows a link in `.cache`.
    own()?;
    for made in [library.join(".cache"), folder.to_path_buf()] {
        // A read-only volume may refuse before it says "exists".
        if let Err(error) = fs::create_dir(&made)
            && !made.is_dir()
        {
            return Err(error.into());
        }
    }
    own()
}

/// The library folders the webview may load tiles from in this run.
static SERVED: LazyLock<Mutex<HashSet<PathBuf>>> = LazyLock::new(Default::default);

/// Lets the webview load the tiles in the library folder `folder` (only the
/// files directly in it), through the asset protocol and `browser_colour`.
/// `folder` is one `TileFolders::new` accepted: no link out of the library.
pub(crate) fn serve_from(app: &tauri::AppHandle, folder: &Path) {
    use tauri::Manager;
    if !lock_recover(&SERVED).insert(folder.to_path_buf()) {
        return;
    }
    if let Err(error) = app.asset_protocol_scope().allow_directory(folder, false) {
        log::warn!("Tiles in {} cannot be shown: {error}", folder.display());
    }
}

/// Whether `folder` was opened to the webview by `serve_from`.
#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
pub(crate) fn is_served(folder: &Path) -> bool {
    let served = lock_recover(&SERVED).contains(folder);
    // Not if a link took its place since.
    served && library_of(folder).is_some_and(|library| !leads_elsewhere(library))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rawtonic_catalog::{Library, Mode};

    fn setup() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let session = dir.path().join("Session");
        Library::create(&session, "S", Mode::Session).unwrap();
        let app = dir.path().join("app-cache/thumbnails");
        fs::create_dir_all(&app).unwrap();
        (dir, session, app)
    }

    fn pair(folder: &Path) -> (PathBuf, PathBuf) {
        let files = (folder.join("a_small.jpg"), folder.join("a_medium.jpg"));
        fs::write(&files.0, b"small").unwrap();
        fs::write(&files.1, b"medium").unwrap();
        files
    }

    #[test]
    fn a_library_on_the_apps_volume_takes_over_the_tiles_the_app_kept() {
        let (_dir, session, app) = setup();
        let folders = TileFolders::new(Some(&session), &app);
        assert_eq!(folders.own, session.join(".cache/thumbnails"));
        assert_eq!(folders.other.as_deref(), Some(app.as_path()));
        let (small, medium) = pair(&app);
        let (own_small, own_medium) = folders.adopt(&small, &medium);
        assert_eq!(fs::read(&own_small).unwrap(), b"small");
        assert_eq!(fs::read(&own_medium).unwrap(), b"medium");
        assert!(own_small.starts_with(&folders.own));
        assert!(!small.exists() && !medium.exists(), "moved, not doubled");
    }

    #[test]
    fn a_library_on_another_volume_is_read_through_the_apps_folder() {
        let (_dir, session, app) = setup();
        let folders = TileFolders::placed(Some(&session), &app, |_| false);
        assert_eq!(folders.own, app);
        // Tiles that came with the library are copied, and stay in it.
        let library = of_library(&session);
        fs::create_dir_all(&library).unwrap();
        let (small, medium) = pair(&library);
        let (own_small, _) = folders.adopt(&small, &medium);
        assert_eq!(own_small, app.join("a_small.jpg"));
        assert!(small.is_file() && medium.is_file());
        // A tile made here gets its copy in the library.
        fs::remove_dir_all(&library).unwrap();
        let photo = session.join("Capture/A.JPG");
        let photo = photo.to_string_lossy();
        folders.keep_copy(&photo, &own_small, &app.join("a_medium.jpg"), true);
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !library.join("a_medium.jpg").is_file() {
            assert!(std::time::Instant::now() < until, "no copy was made");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(fs::read(library.join("a_small.jpg")).unwrap(), b"small");
    }

    #[test]
    fn a_library_copy_follows_the_newest_tile_of_its_photo() {
        let (_dir, session, app) = setup();
        let library = of_library(&session);
        let photo = session.join("Capture/A.JPG");
        let copy = |hash: &str, bytes: &[u8]| {
            let files = ["small", "medium"].map(|size| app.join(format!("{hash}_{size}.jpg")));
            for file in &files {
                fs::write(file, bytes).unwrap();
            }
            let copy = Copy {
                path: photo.to_string_lossy().into_owned(),
                made: true,
                folder: library.clone(),
                files,
            };
            assert!(copy.run().unwrap());
        };
        let (first, second) = ("a".repeat(64), "b".repeat(64));
        copy(&first, b"first");
        // Made again under the same key: the copy is the new one.
        copy(&first, b"again");
        let small = |hash: &str| library.join(format!("{hash}_small.jpg"));
        assert_eq!(fs::read(small(&first)).unwrap(), b"again");
        // The next edit's tile replaces it.
        copy(&second, b"second");
        assert!(!small(&first).exists());
        assert_eq!(fs::read(small(&second)).unwrap(), b"second");
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_tiles_folder_is_neither_read_nor_written() {
        let (dir, session, app) = setup();
        let outside = dir.path().join("Outside");
        fs::create_dir_all(outside.join("thumbnails")).unwrap();
        let known = TileFolders::new(Some(&session), &app);
        let library = of_library(&session);
        let app_only = TileFolders::new(None, &app);
        let write = |folders: &TileFolders| {
            folders
                .write(|folder| Ok(fs::write(folder.join("t.jpg"), b"t")?))
                .unwrap()
        };
        // The tiles folder itself is a link.
        let _ = fs::remove_dir_all(&library);
        std::os::unix::fs::symlink(outside.join("thumbnails"), &library).unwrap();
        assert_eq!(TileFolders::new(Some(&session), &app), app_only);
        // One that became a link after the lookup asked for the folders.
        assert_eq!(write(&known), app);
        let (small, medium) = pair(&app);
        let kept = (small.clone(), medium.clone());
        assert_eq!(known.adopt(&small, &medium), kept);
        // `.cache` is a link: nothing is made or written behind it, also
        // not by a copy queued before, or once the manifest is gone.
        fs::remove_dir_all(session.join(".cache")).unwrap();
        std::os::unix::fs::symlink(&outside, session.join(".cache")).unwrap();
        assert_eq!(TileFolders::new(Some(&session), &app), app_only);
        assert_eq!(write(&known), app);
        let queued = Copy {
            path: session.join("Capture/A.JPG").to_string_lossy().into_owned(),
            made: true,
            folder: library,
            files: [small, medium],
        };
        assert!(queued.run().is_err());
        assert_eq!(fs::read_dir(outside.join("thumbnails")).unwrap().count(), 0);
        fs::remove_dir(outside.join("thumbnails")).unwrap();
        assert!(queued.run().is_err());
        assert!(!outside.join("thumbnails").exists());
        fs::create_dir(outside.join("thumbnails")).unwrap();
        fs::remove_file(session.join("session.json")).unwrap();
        assert!(queued.run().is_err());
        assert_eq!(write(&known), app);
        assert_eq!(fs::read_dir(outside.join("thumbnails")).unwrap().count(), 0);
    }

    /// A drive that was full or read-only for a while gets the tiles it
    /// refused at their next lookup, without a restart.
    #[cfg(unix)]
    #[test]
    fn a_copy_the_library_refused_is_made_at_a_later_lookup() {
        use std::os::unix::fs::PermissionsExt;
        let (_dir, session, app) = setup();
        let library = of_library(&session);
        fs::create_dir_all(&library).unwrap();
        let (small, medium) = pair(&app);
        // An older tile under the same key.
        fs::write(library.join("a_small.jpg"), b"older").unwrap();
        let copies = Copies::start(Duration::ZERO);
        let copy = |made| Copy {
            path: session.join("Capture/A.JPG").to_string_lossy().into_owned(),
            made,
            folder: library.clone(),
            files: [small.clone(), medium.clone()],
        };
        let key = copy(true).key().unwrap();
        let wait = |done: &dyn Fn() -> bool| {
            let until = Instant::now() + Duration::from_secs(10);
            while !done() {
                assert!(Instant::now() < until, "the copy thread did not answer");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        fs::set_permissions(&library, fs::Permissions::from_mode(0o555)).unwrap();
        copies.queue(copy(true));
        wait(&|| {
            matches!(
                lock_recover(&copies.states).get(&key),
                Some(CopyState::Missing { made: true })
            )
        });
        fs::set_permissions(&library, fs::Permissions::from_mode(0o755)).unwrap();
        copies.queue(copy(false));
        wait(&|| library.join("a_medium.jpg").is_file());
        assert_eq!(fs::read(library.join("a_small.jpg")).unwrap(), b"small");
    }

    #[test]
    fn a_photo_outside_libraries_keeps_its_tiles_in_the_apps_folder() {
        let (_dir, _session, app) = setup();
        let folders = TileFolders::new(None, &app);
        assert_eq!((folders.own, folders.other), (app, None));
    }

    #[test]
    fn a_library_gone_meanwhile_is_not_made_again() {
        let (dir, session, app) = setup();
        let folders = TileFolders::new(Some(&session), &app);
        fs::rename(&session, dir.path().join("Moved")).unwrap();
        let written = folders
            .write(|folder| Ok(fs::write(folder.join("t.jpg"), b"t")?))
            .unwrap();
        assert_eq!(written, app);
        assert!(!session.exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_read_only_library_leaves_its_tiles_to_the_apps_folder() {
        use std::os::unix::fs::PermissionsExt;
        let (_dir, session, app) = setup();
        let cache = session.join(".cache");
        fs::set_permissions(&cache, fs::Permissions::from_mode(0o555)).unwrap();
        let folders = TileFolders::new(Some(&session), &app);
        let written = folders
            .write(|folder| Ok(fs::write(folder.join("t.jpg"), b"t")?))
            .unwrap();
        // Tiles the app kept are still shown from there.
        let (small, medium) = pair(&app);
        let shown = folders.adopt(&small, &medium);
        fs::set_permissions(&cache, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(written, app);
        assert_eq!(shown, (small, medium));
    }
}
