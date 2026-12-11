//! The folder tree of the library sidebar.
//! Part of `file_management`, split by concern (ADR 0009).
use rayon::prelude::*;
use serde::Serialize;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct FolderNode {
    pub name: String,
    pub path: String,
    pub children: Vec<FolderNode>,
    pub is_dir: bool,
    pub image_count: usize,
    pub direct_image_count: usize,
    pub has_subdirs: bool,
    pub modified: u64,
    pub created: u64,
}

pub(crate) fn has_subdirs(path: &Path) -> bool {
    if let Ok(entries) = std::fs::read_dir(path) {
        for entry in entries.filter_map(Result::ok) {
            if let Ok(file_type) = entry.file_type()
                && file_type.is_dir()
            {
                let name = entry.file_name();
                if !name.to_string_lossy().starts_with('.') {
                    return true;
                }
            }
        }
    }
    false
}

pub(crate) fn scan_dir_lazy(
    path: &Path,
    expanded_folders: &HashSet<&str>,
    show_image_counts: bool,
    prefetch_one_level: bool,
    removed: &HashSet<PathBuf>,
) -> Result<(Vec<FolderNode>, usize), std::io::Error> {
    let mut children_folders = Vec::new();
    let mut current_dir_image_count = 0;

    let entries = match std::fs::read_dir(path) {
        Ok(entries) => entries,
        Err(e) => {
            log::warn!("Could not scan directory '{}': {}", path.display(), e);
            return Ok((Vec::new(), 0));
        }
    };

    for entry in entries.filter_map(Result::ok) {
        let current_path = entry.path();
        let (file_type, modified, created) = match entry.metadata() {
            Ok(meta) => {
                let ft = meta.file_type();
                let mod_time = meta.modified().unwrap_or(std::time::SystemTime::UNIX_EPOCH);
                let cre_time = meta.created().unwrap_or(mod_time);

                (
                    ft,
                    mod_time
                        .duration_since(std::time::SystemTime::UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_secs(),
                    cre_time
                        .duration_since(std::time::SystemTime::UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_secs(),
                )
            }
            Err(_) => continue,
        };

        let file_name = entry.file_name();
        let name_str = file_name.to_string_lossy();

        if name_str.starts_with('.') {
            continue;
        }

        if file_type.is_dir() {
            let path_str = current_path.to_string_lossy().into_owned();
            let is_expanded = expanded_folders.contains(path_str.as_str());

            let should_scan = is_expanded || prefetch_one_level;
            let next_prefetch = is_expanded;

            let (grand_children, direct_image_count, total_child_count) = if should_scan {
                let (children, direct) = scan_dir_lazy(
                    &current_path,
                    expanded_folders,
                    show_image_counts,
                    next_prefetch,
                    removed,
                )?;
                let total = direct
                    + children
                        .iter()
                        .map(|child| child.image_count)
                        .sum::<usize>();
                (children, direct, total)
            } else {
                let (direct, total) = if show_image_counts {
                    WalkDir::new(&current_path)
                        .into_iter()
                        .filter_entry(|entry| !entry.file_name().to_string_lossy().starts_with('.'))
                        .filter_map(Result::ok)
                        .filter(|e| {
                            e.file_type().is_file()
                                && crate::formats::is_supported_image_file(e.path())
                                && !removed.contains(e.path())
                        })
                        .fold((0, 0), |(direct, total), entry| {
                            (direct + usize::from(entry.depth() == 1), total + 1)
                        })
                } else {
                    (0, 0)
                };
                (Vec::new(), direct, total)
            };

            let has_any_subdirs = if should_scan {
                grand_children.iter().any(|c| c.is_dir)
            } else {
                has_subdirs(&current_path)
            };

            children_folders.push(FolderNode {
                name: name_str.into_owned(),
                path: path_str,
                children: grand_children,
                is_dir: true,
                image_count: total_child_count,
                direct_image_count,
                has_subdirs: has_any_subdirs,
                modified,
                created,
            });
        } else if show_image_counts
            && file_type.is_file()
            && crate::formats::is_supported_image_file(&current_path)
            && !removed.contains(&current_path)
        {
            current_dir_image_count += 1;
        }
    }

    children_folders.sort_by_key(|a| a.name.to_lowercase());

    Ok((children_folders, current_dir_image_count))
}

/// The files the grid leaves out of its photograph count.
fn excluded_for_counts(root: &Path, counted: bool) -> HashSet<PathBuf> {
    if !counted {
        return HashSet::new();
    }
    let mut excluded = crate::session_bridge::removed_in_folder(root);
    excluded.extend(crate::session_bridge::companions_in_folder(root));
    excluded
}

/// When browsing the session root, omit the app's internal directories and
/// keep Trash and Output as separate sources. This is the same scope as the folder badge.
pub(super) fn session_root_exclusion(root: &Path) -> impl Fn(&Path) -> bool + '_ {
    let is_session_root = root
        .join(rawtonic_catalog::layout::SESSION_MANIFEST)
        .is_file();
    let output_excluded = is_session_root
        .then(|| rawtonic_catalog::Library::open(root).ok())
        .flatten()
        .map(|library| library.output_exclusion());
    move |path| {
        if !is_session_root {
            return false;
        }
        let Ok(relative) = path.strip_prefix(root) else {
            return false;
        };
        let mut parts = relative.iter();
        let Some(first) = parts.next() else {
            return false;
        };
        // Internal directory names are also filtered in sessionFolders.ts; Trash
        // and Output remain visible there as separate sources.
        output_excluded
            .as_ref()
            .map_or_else(|| first == "Output", |excluded| excluded(path))
            || matches!(
                first.to_str(),
                Some("Trash" | "masks" | "previews" | "smart-previews")
            )
            || first.to_string_lossy().starts_with('.')
            || parts.any(|part| part.to_string_lossy().starts_with('.'))
    }
}

/// Folders of a Rawtonic session always carry image counts: the session's
/// Folders tool shows them, and a tree another start-up path loads without
/// them (the preference is off) must not replace the session's own.
fn counts_wanted(path: &Path, requested: bool) -> bool {
    requested
        || path.ancestors().any(|dir| {
            dir.join(rawtonic_catalog::layout::SESSION_MANIFEST)
                .is_file()
        })
}

pub(crate) fn get_folder_tree_sync(
    path: String,
    expanded_folders: Vec<String>,
    show_image_counts: bool,
) -> Result<FolderNode, String> {
    let root_path = Path::new(&path);
    if !root_path.is_dir() {
        return Err(format!("Directory does not exist: {}", path));
    }
    let show_image_counts = counts_wanted(root_path, show_image_counts);

    let (modified, created) = root_path
        .metadata()
        .map(|m| {
            let mod_time = m.modified().unwrap_or(std::time::SystemTime::UNIX_EPOCH);
            let cre_time = m.created().unwrap_or(mod_time);
            (
                mod_time
                    .duration_since(std::time::SystemTime::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs(),
                cre_time
                    .duration_since(std::time::SystemTime::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs(),
            )
        })
        .unwrap_or((0, 0));

    let expanded_set: HashSet<&str> = expanded_folders.iter().map(|s| s.as_str()).collect();

    let removed = excluded_for_counts(root_path, show_image_counts);
    let (children, own_count) =
        scan_dir_lazy(root_path, &expanded_set, show_image_counts, true, &removed)
            .map_err(|e| e.to_string())?;

    let excluded = session_root_exclusion(root_path);
    // An Output folder may be nested below a visible folder. Count files at
    // the root with the same predicate as the grid, without hiding that folder.
    let total_count = if root_path
        .join(rawtonic_catalog::layout::SESSION_MANIFEST)
        .is_file()
    {
        WalkDir::new(root_path)
            .into_iter()
            .filter_entry(|entry| !excluded(entry.path()))
            .filter_map(Result::ok)
            .filter(|entry| {
                entry.file_type().is_file()
                    && crate::formats::is_supported_image_file(entry.path())
                    && !removed.contains(entry.path())
            })
            .count()
    } else {
        own_count
            + children
                .iter()
                .map(|child| child.image_count)
                .sum::<usize>()
    };
    let has_subdirs = children.iter().any(|c| c.is_dir);

    let name = match root_path.file_name() {
        Some(n) => n.to_string_lossy().into_owned(),
        None => {
            let trimmed = path.trim_end_matches(&['/', '\\'][..]);
            if trimmed.is_empty() {
                path.clone()
            } else {
                trimmed.to_string()
            }
        }
    };

    Ok(FolderNode {
        name,
        path: path.clone(),
        children,
        is_dir: true,
        image_count: total_count,
        direct_image_count: own_count,
        has_subdirs,
        modified,
        created,
    })
}

#[tauri::command]
pub async fn get_folder_children(
    path: String,
    show_image_counts: bool,
) -> Result<Vec<FolderNode>, String> {
    match tauri::async_runtime::spawn_blocking(move || {
        let root_path = Path::new(&path);
        if !root_path.is_dir() {
            return Err(format!("Directory does not exist: {}", path));
        }
        let empty_set = HashSet::new();
        let show_image_counts = counts_wanted(root_path, show_image_counts);
        let removed = excluded_for_counts(root_path, show_image_counts);
        let (children, _) =
            scan_dir_lazy(root_path, &empty_set, show_image_counts, false, &removed)
                .map_err(|e| e.to_string())?;

        Ok(children)
    })
    .await
    {
        Ok(Ok(children)) => Ok(children),
        Ok(Err(e)) => Err(e),
        Err(e) => Err(format!("Task failed: {}", e)),
    }
}

#[tauri::command]
pub async fn get_folder_tree(
    path: String,
    expanded_folders: Vec<String>,
    show_image_counts: bool,
) -> Result<FolderNode, String> {
    match tauri::async_runtime::spawn_blocking(move || {
        get_folder_tree_sync(path, expanded_folders, show_image_counts)
    })
    .await
    {
        Ok(Ok(folder_node)) => Ok(folder_node),
        Ok(Err(e)) => Err(e),
        Err(e) => Err(format!("Failed to execute folder tree task: {}", e)),
    }
}

#[tauri::command]
pub async fn get_pinned_folder_trees(
    paths: Vec<String>,
    expanded_folders: Vec<String>,
    show_image_counts: bool,
) -> Result<Vec<FolderNode>, String> {
    let result = tauri::async_runtime::spawn_blocking(move || {
        let results: Vec<Result<FolderNode, String>> = paths
            .par_iter()
            .map(|path| {
                get_folder_tree_sync(path.clone(), expanded_folders.clone(), show_image_counts)
            })
            .collect();

        let mut folder_nodes = Vec::new();
        for result in results {
            match result {
                Ok(node) => folder_nodes.push(node),
                Err(e) => log::warn!("Failed to get tree for pinned folder: {}", e),
            }
        }
        folder_nodes
    })
    .await;

    match result {
        Ok(nodes) => Ok(nodes),
        Err(e) => Err(format!("Task failed: {}", e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rawtonic_fs::Canonical;
    use std::fs;

    #[test]
    fn nested_configured_output_is_excluded_only_from_session_root() {
        use rawtonic_catalog::{Library, Mode, session_folders::FolderRole};
        let temp = tempfile::tempdir().unwrap();
        // Canonical, as the app opens sessions: on macOS the temp folder is
        // reached through the `/var` link, and `set_session_folder` stores
        // the folder it is given by its real path.
        let session = temp.path().canonical().unwrap().join("Job");
        let mut library = Library::create(&session, "Job", Mode::Session).unwrap();
        let output = session.join("Export/Web");
        fs::create_dir_all(&output).unwrap();
        library
            .set_session_folder(FolderRole::Output, &output)
            .unwrap();
        for name in ["a.dng", "b.dng", "c.dng", "d.dng"] {
            fs::write(session.join("Capture").join(name), "").unwrap();
        }
        for name in ["a.jpg", "b.jpg"] {
            fs::write(output.join(name), "").unwrap();
        }
        let other = session.join("Export/Other");
        fs::create_dir_all(&other).unwrap();
        fs::write(other.join("extra.jpg"), "").unwrap();
        let path = |p: &Path| p.to_string_lossy().into_owned();
        let tree = get_folder_tree_sync(path(&session), vec![], false).unwrap();
        assert_eq!(tree.image_count, 5);
        assert_eq!(
            get_folder_tree_sync(path(&output), vec![], false)
                .unwrap()
                .image_count,
            2
        );
        let listed = |root: &Path| {
            let excluded = session_root_exclusion(root);
            rawtonic_export::sidecars::sources_with_copies(root)
                .into_iter()
                .filter(|(image, _)| !excluded(image))
                .count()
        };
        assert_eq!(listed(&session), 5);
        assert_eq!(listed(&output), 2);
        fs::remove_file(other.join("extra.jpg")).unwrap();
        assert_eq!(
            get_folder_tree_sync(path(&session), vec![], false)
                .unwrap()
                .image_count,
            4
        );
        assert_eq!(listed(&session), 4);
    }

    #[test]
    fn session_root_remains_browsable_when_catalog_is_missing() {
        use rawtonic_catalog::{Library, Mode, session_folders::FolderRole};
        let temp = tempfile::tempdir().unwrap();
        let session = temp.path().canonical().unwrap().join("Job");
        let mut library = Library::create(&session, "Job", Mode::Session).unwrap();
        let custom = session.join("Delivery/Web");
        fs::create_dir_all(&custom).unwrap();
        library
            .set_session_folder(FolderRole::Output, &custom)
            .unwrap();
        drop(library);
        fs::rename(
            session.join("session.sqlite"),
            temp.path().join("session.sqlite"),
        )
        .unwrap();
        assert!(Library::open(&session).is_err());
        let capture = session.join("Capture/portrait.dng");
        let delivery = custom.join("portrait.jpg");
        let default_output = session.join("Output/proof.jpg");
        for file in [&capture, &delivery, &default_output] {
            fs::write(file, "").unwrap();
        }

        let tree =
            get_folder_tree_sync(session.to_string_lossy().into_owned(), vec![], false).unwrap();
        assert_eq!(tree.image_count, 2);
        assert!(tree.children.iter().any(|child| child.name == "Delivery"));
        let excluded = session_root_exclusion(&session);
        let listed: HashSet<_> = rawtonic_export::sidecars::sources_with_copies(&session)
            .into_iter()
            .map(|(image, _)| image)
            .filter(|image| !excluded(image))
            .collect();
        assert_eq!(listed, HashSet::from([capture, delivery]));
        assert!(!session.join("session.sqlite").exists());
    }

    #[test]
    fn session_folders_are_counted_even_when_counts_are_off() {
        let temp = tempfile::tempdir().unwrap();
        let session = temp.path().join("Job");
        fs::create_dir_all(session.join("Capture")).unwrap();
        fs::write(session.join("session.json"), "{}").unwrap();
        fs::write(session.join("session.sqlite"), "").unwrap();
        for name in ["a.dng", "b.dng", "c.dng", "d.dng"] {
            fs::write(session.join("Capture").join(name), "").unwrap();
        }
        fs::create_dir_all(session.join("Output")).unwrap();
        for name in ["a.jpg", "b.jpg"] {
            fs::write(session.join("Output").join(name), "").unwrap();
        }
        fs::create_dir_all(session.join("Trash/Capture")).unwrap();
        fs::write(session.join("Trash/Capture/trashed.dng"), "").unwrap();
        fs::create_dir_all(session.join("masks")).unwrap();
        fs::write(session.join("masks/brush.png"), "").unwrap();
        let excluded = session_root_exclusion(&session);
        assert!(!excluded(&session.join("Capture/a.dng")));
        assert!(excluded(&session.join("masks/brush.png")));
        assert!(excluded(&session.join("Trash/Capture/trashed.dng")));
        assert!(excluded(&session.join("Output/a.jpg")));
        assert!(excluded(&session.join("Capture/.hidden/a.jpg")));
        assert!(!session_root_exclusion(&session.join("Trash"))(
            &session.join("Trash/Capture/trashed.dng")
        ));
        let plain = temp.path().join("Plain");
        fs::create_dir_all(plain.join("Sub")).unwrap();
        fs::write(plain.join("Sub/b.dng"), "").unwrap();

        let path = |p: &Path| p.to_string_lossy().into_owned();
        let tree = get_folder_tree_sync(path(&session), vec![path(&session)], false).unwrap();
        let capture = tree.children.iter().find(|c| c.name == "Capture").unwrap();
        assert_eq!(capture.image_count, 4);
        assert_eq!(capture.direct_image_count, 4);
        assert_eq!(tree.image_count, 4);
        assert_eq!(tree.direct_image_count, 0);
        let trash = tree.children.iter().find(|c| c.name == "Trash").unwrap();
        assert_eq!(trash.image_count, 1);
        let output = session.join("Output");
        let listed = |root: &Path| {
            let excluded = session_root_exclusion(root);
            rawtonic_export::sidecars::sources_with_copies(root)
                .into_iter()
                .filter(|(image, _)| !excluded(image))
                .count()
        };
        assert_eq!(listed(&session), 4);
        assert_eq!(listed(&output), 2);
        assert_eq!(
            get_folder_tree_sync(path(&output), vec![], false)
                .unwrap()
                .image_count,
            2
        );

        let plain_tree = get_folder_tree_sync(path(&plain), vec![path(&plain)], false).unwrap();
        assert_eq!(
            plain_tree.children[0].image_count, 0,
            "outside sessions the preference decides"
        );
    }
}
