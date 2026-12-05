//! Resolve export ownership before rendering; never choose between two catalogs' edits.
use anyhow::{Context, Result};
use rawtonic_catalog::Library;
use rawtonic_fs::Canonical;
use std::path::{Path, PathBuf};

pub fn registered(settings: &Path) -> Result<Vec<PathBuf>> {
    let text = match std::fs::read_to_string(settings) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e).context("Reading the app's library registry"),
    };
    #[derive(serde::Deserialize)]
    struct Registry {
        #[serde(rename = "recentLibraries")]
        recent_libraries: Option<Vec<PathBuf>>,
    }
    let registry: Registry = serde_json::from_str(&text)
        .context("Reading the app’s library registry; use --catalog to select a library")?;
    Ok(registry.recent_libraries.unwrap_or_default())
}

/// Whether a library of `known` (the list read when the export started) or
/// one the app's list names *now* holds `path` as a photo or as the camera
/// JPEG it keeps with a RAW. Asked again right before a file is replaced: a
/// library opened, or given the output folder, during a long export is seen
/// then. Whatever cannot be checked protects the file: a list that cannot
/// be read (said once in the log) or a library that cannot be opened.
pub fn manages(path: &Path, known: &[PathBuf], settings: Option<&Path>) -> bool {
    let mut all = known.to_vec();
    let now = settings
        .map(registered)
        .unwrap_or_else(|| Err(anyhow::anyhow!("no application data folder")));
    match now {
        Ok(now) => all.extend(now),
        Err(e) => {
            static SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            if !SAID.swap(true, std::sync::atomic::Ordering::Relaxed) {
                rawtonic_runtime::cli_eprintln!(
                    "Rawtonic: the app's list of recent libraries cannot be read ({e:#}); \
                     the file is kept, as the libraries cannot be checked"
                );
            }
            return true;
        }
    }
    let target = rawtonic_fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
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
            || lib
                .companion_records()
                .map_or(true, |records| records.iter().any(|r| r.path == target));
        if holds {
            return true;
        }
        seen.push(directory);
    }
    false
}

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
        // Replace guard: a library listed only now (after the start) counts.
        let listed = tmp.path().join("listed.json");
        std::fs::write(
            &listed,
            serde_json::json!({"recentLibraries": [b.directory]}).to_string(),
        )
        .unwrap();
        assert!(manages(&source, &[], Some(&listed)));
        assert!(!manages(&unrelated, &[], Some(&listed)));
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
        assert!(manages(&jpeg, &[], Some(&listed)));
        assert!(!manages(&unrelated, &[], Some(&listed)));
        // The start's libraries decide even when the list is empty now.
        std::fs::write(&listed, r#"{"recentLibraries": []}"#).unwrap();
        assert!(manages(&source, &known, Some(&listed)));
        assert!(!manages(&source, &[], Some(&listed)));
        // A list that cannot be read, or none: the file is kept.
        std::fs::write(&listed, "{broken").unwrap();
        assert!(manages(&unrelated, &[], Some(&listed)));
        assert!(manages(&unrelated, &[], None));
    }
}
