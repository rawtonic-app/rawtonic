//! Remove from Library (RFL1, G40): the app glue of
//! `rawtonic_catalog::removal`. Photographs leave the library that manages
//! them (a session holding their folder, or the open catalog); their files
//! and sidecars stay untouched. Undo and Redo travel the same records.
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The photographs removed from one library.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LibraryRemovalStep {
    pub library: String,
    /// Asset ids, for Undo and Redo (`library_set_removed`).
    pub removed: Vec<String>,
}

/// What Remove from Library did.
#[derive(Debug, Clone, Serialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LibraryRemoval {
    pub steps: Vec<LibraryRemovalStep>,
    /// Paths no library manages or can hold: left as they were.
    pub not_in_library: Vec<String>,
    /// Libraries that could not be changed, with why; the steps of the
    /// others stand (and can be undone).
    pub failed: Vec<String>,
}

/// Removes the photographs at `paths` from their libraries, files kept.
/// `library_of` names the library managing a path.
pub(crate) fn remove_photos(
    paths: &[String],
    library_of: impl Fn(&Path) -> Option<PathBuf>,
) -> Result<LibraryRemoval, String> {
    let mut by_library: BTreeMap<PathBuf, Vec<PathBuf>> = BTreeMap::new();
    let mut result = LibraryRemoval::default();
    for path in paths {
        let path = PathBuf::from(path);
        match library_of(&path) {
            Some(library) => by_library.entry(library).or_default().push(path),
            None => result
                .not_in_library
                .push(path.to_string_lossy().into_owned()),
        }
    }
    for (library, paths) in by_library {
        let removal = match crate::session_bridge::with_library_blocking(&library, |lib| {
            lib.remove_photos(&paths).map_err(|e| e.to_string())
        }) {
            Ok(removal) => removal,
            Err(error) => {
                result
                    .failed
                    .push(format!("{}: {error}", library.display()));
                continue;
            }
        };
        result.not_in_library.extend(
            removal
                .not_in_library
                .iter()
                .map(|p| p.to_string_lossy().into_owned()),
        );
        if !removal.removed.is_empty() {
            result.steps.push(LibraryRemovalStep {
                library: library.to_string_lossy().into_owned(),
                removed: removal.removed,
            });
        }
    }
    Ok(result)
}

/// Remove from Library: the selected photographs (originals; a virtual
/// copy is removed with Delete Virtual Copy) leave the library, files kept.
#[tauri::command]
pub async fn library_remove_photos(paths: Vec<String>) -> Result<LibraryRemoval, String> {
    crate::file_management::blocking(move || {
        remove_photos(&paths, crate::session_bridge::library_dir_for)
    })
    .await?
}

/// Undo (`removed` false) or Redo of a Remove from Library step: the
/// photographs `ids` of `library` come back or leave again. Returns those
/// that changed.
#[tauri::command]
pub async fn library_set_removed(
    library: String,
    ids: Vec<String>,
    removed: bool,
) -> Result<Vec<String>, String> {
    crate::file_management::blocking(move || {
        crate::session_bridge::with_library_blocking(Path::new(&library), |lib| {
            lib.set_removed(&ids, removed).map_err(|e| e.to_string())
        })
    })
    .await?
}

#[cfg(test)]
mod tests {
    use super::*;
    use rawtonic_catalog::{Library, Mode};
    use std::fs;

    #[test]
    fn removed_photos_leave_the_listing_and_keep_their_files_until_undo() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("Job");
        let lib = Library::create(&dir, "Job", Mode::Session).unwrap();
        let capture = dir.join("Capture");
        let photo = capture.join("A.ARW");
        let kept = capture.join("B.ARW");
        fs::write(&photo, b"raw a").unwrap();
        fs::write(&kept, b"raw b").unwrap();
        lib.add_asset(&photo).unwrap();
        lib.add_asset(&kept).unwrap();
        drop(lib);
        let outside = tmp.path().join("Elsewhere.ARW");
        fs::write(&outside, b"raw c").unwrap();

        let paths = [&photo, &outside].map(|p| p.to_string_lossy().into_owned());
        let removal = remove_photos(&paths, |p| p.starts_with(&dir).then(|| dir.clone())).unwrap();
        assert_eq!(removal.steps.len(), 1);
        assert_eq!(removal.steps[0].removed.len(), 1);
        assert_eq!(
            removal.not_in_library,
            vec![outside.to_string_lossy().into_owned()]
        );
        assert_eq!(fs::read(&photo).unwrap(), b"raw a");

        // The listing leaves it out; the other photo stays.
        let lib = Library::open(&dir).unwrap();
        let hidden: Vec<_> = lib
            .removed_below(&capture)
            .unwrap()
            .into_iter()
            .map(|below| capture.join(below))
            .collect();
        assert_eq!(hidden, vec![photo.clone()]);

        // Undo.
        let step = &removal.steps[0];
        assert_eq!(lib.set_removed(&step.removed, false).unwrap(), step.removed);
        assert!(lib.removed_below(&capture).unwrap().is_empty());
    }
}
