//! Resolve export ownership before rendering; never choose between two catalogs' edits.
use anyhow::{Context, Result};
use rawtonic_catalog::Library;
use rawtonic_fs::Canonical;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// What the app's list of recent libraries holds: the libraries it names, and
/// whether the list was there at all (a list that is gone cannot be checked).
struct Listed {
    libraries: Vec<PathBuf>,
    existed: bool,
}

fn listed(settings: &Path) -> Result<Listed> {
    let text = match std::fs::read_to_string(settings) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Listed {
                libraries: Vec::new(),
                existed: false,
            });
        }
        Err(e) => return Err(e).context("Reading the app's library registry"),
    };
    #[derive(serde::Deserialize)]
    struct Registry {
        #[serde(rename = "recentLibraries")]
        recent_libraries: Option<Vec<PathBuf>>,
    }
    let registry: Registry = serde_json::from_str(&text)
        .context("Reading the app’s library registry; use --catalog to select a library")?;
    Ok(Listed {
        libraries: registry.recent_libraries.unwrap_or_default(),
        existed: true,
    })
}

/// The libraries the app's list of recent libraries names.
pub fn registered(settings: &Path) -> Result<Vec<PathBuf>> {
    Ok(listed(settings)?.libraries)
}

/// The replace guard of one export: what the app's list of recent libraries
/// held when the export started, and the file it is read from again at every
/// ask.
///
/// Read before the batch is prepared, so a library the list named then still
/// protects its files after it is dropped from the list again while the run
/// is being set up. A library registered later is seen by the read at each
/// ask while it is listed.
pub struct Guard {
    /// The libraries the list named when the export started.
    start: Vec<PathBuf>,
    /// Whether the list has been seen at any ask: one that is gone after it
    /// was seen cannot be checked, which keeps the file, as one that cannot
    /// be read does.
    seen: AtomicBool,
    /// The app's `settings.json`; `None` without an application data folder.
    settings: Option<PathBuf>,
}

impl Guard {
    /// Reads the app's list of recent libraries. Call it when the export
    /// starts, before the batch is prepared (see the type).
    pub fn read(settings: Option<PathBuf>) -> Self {
        let read = settings.as_deref().map(listed);
        let (start, seen) = match read {
            Some(Ok(listed)) => (listed.libraries, listed.existed),
            // No list, or one that cannot be read: nothing to keep from it
            // (every ask keeps the file while the list cannot be read).
            _ => (Vec::new(), false),
        };
        Self {
            start,
            seen: AtomicBool::new(seen),
            settings,
        }
    }

    /// Whether a library of `known` (the libraries the export started with,
    /// its start list and the `--catalog` selection) or one the app's list
    /// names *now* holds `path` as a photo or as the camera JPEG it keeps
    /// with a RAW. Asked again right before a file is replaced: a library
    /// opened, or given the output folder, during a long export is seen
    /// then. Whatever cannot be checked protects the file: a list that
    /// cannot be read, or one that was seen during this export and is gone
    /// now (said once in the log), or a library that cannot be opened.
    pub fn manages(&self, path: &Path, known: &[PathBuf]) -> bool {
        let mut all = self.start.clone();
        all.extend_from_slice(known);
        let now = match self.settings.as_deref() {
            Some(settings) => listed(settings),
            None => Err(anyhow::anyhow!("no application data folder")),
        };
        match now {
            Ok(now) if now.existed => {
                self.seen.store(true, Ordering::Relaxed);
                all.extend(now.libraries);
            }
            // The list was seen and is gone now: nothing about the libraries
            // can be checked.
            Ok(_) if self.seen.load(Ordering::Relaxed) => {
                say_once(
                    &GONE,
                    "the app's list of recent libraries is gone; \
                     the file is kept, as the libraries cannot be checked",
                );
                return true;
            }
            // Never there: no library to check.
            Ok(_) => {}
            Err(e) => {
                say_once(
                    &UNREADABLE,
                    &format!(
                        "the app's list of recent libraries cannot be read ({e:#}); \
                         the file is kept, as the libraries cannot be checked"
                    ),
                );
                return true;
            }
        }
        let target = rawtonic_fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        // The identity is read for a companion of the same file name alone:
        // that is the same directory entry reached through another path, and
        // the library's own file is the one a replace would take. A file of
        // another name is another entry, which a replace leaves alone, and
        // reading the identity of every companion of the library instead
        // would stat thousands of files at every ask.
        let name = target.file_name().unwrap_or_default();
        let mut seen = Vec::new();
        for directory in all {
            // Offline recent libraries are normal.
            match directory.try_exists() {
                Ok(true) => {}
                Ok(false) => continue,
                // A folder that cannot be looked up may hold the photo.
                Err(_) => return true,
            }
            let Ok(directory) = directory.canonical() else {
                return true;
            };
            if seen.contains(&directory) {
                continue;
            }
            let Ok(lib) = Library::open(&directory) else {
                return true;
            };
            let holds = !matches!(lib.asset_at(path), Ok(None))
                || lib.companion_records().map_or(true, |records| {
                    records.iter().any(|record| {
                        // The recorded file, or the same file reached
                        // through another path under the same name (a folder
                        // mounted twice, a symlinked folder, a hard link).
                        // The path string decides first, the identity then.
                        record.path == target
                            || (record.path.file_name() == Some(name)
                                && rawtonic_fs::same_file(&record.path, &target))
                    })
                });
            if holds {
                return true;
            }
            seen.push(directory);
        }
        false
    }
}

/// Says `message` once per process: a long export asks many times.
fn say_once(said: &AtomicBool, message: &str) {
    if !said.swap(true, Ordering::Relaxed) {
        rawtonic_runtime::cli_eprintln!("Rawtonic: {message}");
    }
}

static GONE: AtomicBool = AtomicBool::new(false);
static UNREADABLE: AtomicBool = AtomicBool::new(false);

pub fn owner(source: &Path, selected: Option<&Path>, known: &[PathBuf]) -> Result<Option<PathBuf>> {
    let mut matches = Vec::new();
    let containing = rawtonic_catalog::layout::LibraryLayout::holding(source)
        .map(rawtonic_catalog::layout::LibraryLayout::into_directory);
    let candidates = containing
        .filter(|_| selected.is_none())
        .into_iter()
        .chain(selected.map(PathBuf::from))
        .chain(if selected.is_none() { known } else { &[] }.iter().cloned());
    for directory in candidates {
        // Offline recent libraries are normal. An explicitly selected library must be readable.
        if !directory.exists() && selected != Some(directory.as_path()) {
            continue;
        }
        let directory = directory
            .canonical()
            .with_context(|| format!("Library {} cannot be read", directory.display()))?;
        if matches.contains(&directory) {
            continue;
        }
        let lib = Library::open(&directory)
            .with_context(|| format!("Library {} cannot be read", directory.display()))?;
        if lib.asset_at(source)?.is_some() {
            matches.push(directory);
        } else {
            anyhow::ensure!(
                selected.is_none(),
                "The selected library does not manage {}",
                source.display()
            );
        }
    }
    anyhow::ensure!(
        matches.len() <= 1,
        "Several libraries manage {}; select one with --catalog",
        source.display()
    );
    Ok(matches.pop())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A catalog with one RAW and the camera JPEG the camera wrote with it,
    /// both outside the catalog's own folder.
    fn library_with_a_companion(dir: &Path) -> (Library, PathBuf) {
        let capture = dir.join("capture");
        std::fs::create_dir_all(&capture).unwrap();
        let raw = capture.join("A.RAF");
        std::fs::write(&raw, b"raw").unwrap();
        let jpeg = capture.join("A.JPG");
        std::fs::write(&jpeg, b"camera jpeg").unwrap();
        let lib = Library::create(&dir.join("c"), "c", rawtonic_catalog::Mode::Catalog).unwrap();
        let planned = lib
            .plan_add(&raw, Default::default())
            .unwrap()
            .with_companion("A.JPG")
            .unwrap();
        lib.insert_planned(vec![planned]).unwrap();
        (lib, jpeg)
    }

    /// The list of recent libraries is read when the export starts, before
    /// the batch is prepared: a library it named then, and dropped from the
    /// list again while the run is being set up, protects its files as well.
    #[test]
    fn a_library_dropped_from_the_list_while_the_batch_is_prepared_still_protects() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("external.tif");
        std::fs::write(&source, b"synthetic").unwrap();
        let lib =
            Library::create(&tmp.path().join("b"), "b", rawtonic_catalog::Mode::Catalog).unwrap();
        lib.add_asset(&source).unwrap();
        let listed = tmp.path().join("settings.json");
        std::fs::write(
            &listed,
            serde_json::json!({"recentLibraries": [lib.directory]}).to_string(),
        )
        .unwrap();
        // The export starts and reads the list …
        let guard = Guard::read(Some(listed.clone()));
        // … and the app drops the library from it while the batch is prepared.
        std::fs::write(&listed, r#"{"recentLibraries": []}"#).unwrap();
        assert!(guard.manages(&source, &[]));
    }

    /// The same file reached through another path under the same name — a
    /// folder mounted twice, a hard link — is the library's companion still:
    /// its identity decides, not only the spelling of its path.
    #[test]
    fn a_companion_reached_through_another_path_is_still_the_librarys() {
        let tmp = tempfile::tempdir().unwrap();
        let (lib, jpeg) = library_with_a_companion(tmp.path());
        let listed = tmp.path().join("settings.json");
        let list = || {
            std::fs::write(
                &listed,
                serde_json::json!({"recentLibraries": [lib.directory]}).to_string(),
            )
            .unwrap();
            Guard::read(Some(listed.clone()))
        };
        let elsewhere = tmp.path().join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        let linked = elsewhere.join("A.JPG");
        std::fs::hard_link(&jpeg, &linked).unwrap();
        assert!(list().manages(&linked, &[]));
        // Another file of the companion's name and content is not it.
        let other = elsewhere.join("B");
        std::fs::create_dir_all(&other).unwrap();
        let copy = other.join("A.JPG");
        std::fs::write(&copy, b"camera jpeg").unwrap();
        assert!(!list().manages(&copy, &[]));
    }

    /// A list that was seen during the export and is gone at a replace cannot
    /// be checked: the file is kept, as with a list that cannot be read. A
    /// list that was never there is no failure.
    #[test]
    fn a_list_that_disappears_keeps_the_file() {
        let tmp = tempfile::tempdir().unwrap();
        let unrelated = tmp.path().join("unmanaged.tif");
        std::fs::write(&unrelated, b"synthetic").unwrap();
        let listed = tmp.path().join("settings.json");
        std::fs::write(&listed, r#"{"recentLibraries": []}"#).unwrap();
        let guard = Guard::read(Some(listed.clone()));
        std::fs::remove_file(&listed).unwrap();
        assert!(guard.manages(&unrelated, &[]));
        assert!(!Guard::read(Some(tmp.path().join("never.json"))).manages(&unrelated, &[]));
        // A list that appears during the export counts as seen too: gone
        // afterwards, it keeps the file as well.
        let later = tmp.path().join("later.json");
        let guard = Guard::read(Some(later.clone()));
        std::fs::write(&later, r#"{"recentLibraries": []}"#).unwrap();
        assert!(!guard.manages(&unrelated, &[]));
        std::fs::remove_file(&later).unwrap();
        assert!(guard.manages(&unrelated, &[]));
    }

    #[test]
    fn catalog_photos_resolve_and_ambiguity_requires_selection() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("external.tif");
        std::fs::write(&source, b"synthetic").unwrap();
        let a =
            Library::create(&tmp.path().join("a"), "a", rawtonic_catalog::Mode::Catalog).unwrap();
        a.add_asset(&source).unwrap();
        let known = vec![a.directory.clone()];
        assert_eq!(
            owner(&source, None, &known).unwrap(),
            Some(a.directory.canonical().unwrap())
        );
        let b =
            Library::create(&tmp.path().join("b"), "b", rawtonic_catalog::Mode::Catalog).unwrap();
        b.add_asset(&source).unwrap();
        let known = vec![a.directory.clone(), b.directory.clone()];
        assert!(
            owner(&source, None, &known)
                .unwrap_err()
                .to_string()
                .contains("--catalog")
        );
        assert_eq!(
            owner(&source, Some(&b.directory), &known).unwrap(),
            Some(b.directory.canonical().unwrap())
        );
        let absent = tmp.path().join("offline");
        assert!(
            owner(&source, None, std::slice::from_ref(&absent))
                .unwrap()
                .is_none()
        );
        assert!(owner(&source, Some(&absent), &[]).is_err());
        let unrelated = tmp.path().join("unmanaged.tif");
        std::fs::write(&unrelated, b"synthetic").unwrap();
        assert!(owner(&unrelated, Some(&a.directory), &[]).is_err());
        // Replace guard: a library listed only now (after the start) counts,
        // as the guard reads the list again at every ask. Nothing is listed
        // yet when this export starts.
        let listed = tmp.path().join("listed.json");
        let guard = Guard::read(Some(listed.clone()));
        std::fs::write(
            &listed,
            serde_json::json!({"recentLibraries": [b.directory]}).to_string(),
        )
        .unwrap();
        assert!(guard.manages(&source, &[]));
        assert!(!guard.manages(&unrelated, &[]));
        // The camera JPEG a library keeps with a RAW counts too.
        let capture = tmp.path().join("capture");
        std::fs::create_dir_all(&capture).unwrap();
        let raw = capture.join("A.RAF");
        std::fs::write(&raw, b"raw").unwrap();
        let jpeg = capture.join("A.JPG");
        std::fs::write(&jpeg, b"camera jpeg").unwrap();
        let c =
            Library::create(&tmp.path().join("c"), "c", rawtonic_catalog::Mode::Catalog).unwrap();
        let planned = c
            .plan_add(&raw, Default::default())
            .unwrap()
            .with_companion("A.JPG")
            .unwrap();
        c.insert_planned(vec![planned]).unwrap();
        std::fs::write(
            &listed,
            serde_json::json!({"recentLibraries": [c.directory]}).to_string(),
        )
        .unwrap();
        assert!(guard.manages(&jpeg, &[]));
        assert!(!guard.manages(&unrelated, &[]));
        // The libraries the export started with decide even when the list is
        // empty now.
        std::fs::write(&listed, r#"{"recentLibraries": []}"#).unwrap();
        assert!(guard.manages(&source, &known));
        assert!(!guard.manages(&source, &[]));
        // A list that cannot be read, or none: the file is kept.
        std::fs::write(&listed, "{broken").unwrap();
        assert!(guard.manages(&unrelated, &[]));
        assert!(Guard::read(None).manages(&unrelated, &[]));
    }
}
