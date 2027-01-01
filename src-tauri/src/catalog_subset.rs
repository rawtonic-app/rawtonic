//! Export as Catalog and Import from Catalog (G39): the app glue over
//! `rawtonic_ingest::catalog_export` and `catalog_import`. Photographs chosen in the open
//! library (a session or a catalog) become a new catalog; with "Include
//! previews" their Standard previews go along, so they edit offline where
//! their originals are not.
use crate::ipc::CommandError;
use crate::preview_proxy;
use rawtonic_ingest::catalog_export::{Exported, Options, Receipt, export_catalog};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::Emitter;

static CANCEL_EXPORT: AtomicBool = AtomicBool::new(false);

pub const EXPORT_PROGRESS: &str = "catalog-export-progress";

/// Exports the photographs at `paths` (virtual copies stand for their
/// photograph, which goes with all its copies) of the library at `source`
/// as a new catalog at `destination`. Holds the ingest gate: no import,
/// library copy or session move runs meanwhile.
#[tauri::command]
pub async fn library_export_catalog(
    source: String,
    paths: Vec<String>,
    destination: String,
    include_originals: bool,
    include_previews: bool,
    leave_out_owned_elsewhere: bool,
    app: tauri::AppHandle,
) -> Result<Receipt, CommandError> {
    tauri::async_runtime::spawn_blocking(move || {
        crate::session_bridge::holding_import_gate(
            "Wait for the current import or library copy to finish",
            || {
                CANCEL_EXPORT.store(false, Ordering::Release);
                let ids = {
                    let lib = rawtonic_catalog::Library::open(Path::new(&source))
                        .map_err(|e| e.to_string())?;
                    let mut ids = crate::session_bridge::asset_ids(&lib, &paths)?;
                    ids.sort();
                    ids.dedup();
                    ids
                };
                let destination = PathBuf::from(&destination);
                let name = destination
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                export_catalog(
                    Path::new(&source),
                    &ids,
                    &destination,
                    &Options {
                        name,
                        include_originals,
                        leave_out_owned_elsewhere,
                    },
                    &CANCEL_EXPORT,
                    |progress| {
                        let _ = app.emit(EXPORT_PROGRESS, progress);
                    },
                    |stage, exported, cancel| {
                        if include_previews {
                            copy_previews(stage, exported, cancel)
                        } else {
                            Ok(0)
                        }
                    },
                )
                .inspect(|receipt| {
                    crate::folder_sync::report_leftovers(
                        &app,
                        Default::default(),
                        &receipt.abandoned,
                    )
                })
                // A failure after Cancel is the cancel, whichever step saw it.
                .map_err(|e| {
                    CommandError::internal(format!("{e:#}"))
                        .or_cancelled(CANCEL_EXPORT.load(Ordering::Acquire))
                })
            },
        )
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Of the photographs at `paths` in the library at `source`: how many
/// there are and those another library owns (Export as Catalog leaves them
/// out or refuses: their latest edit is in that library); how many lie in
/// the library's own folder (without originals they go edits only), the
/// size of all their originals, and whether the library was itself made by
/// Export as Catalog (sending its work back: edits only by default).
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnedReport {
    total: usize,
    owned: Vec<rawtonic_ingest::catalog_export::OwnedElsewhere>,
    inside: usize,
    bytes: u64,
    exported: bool,
}

#[tauri::command]
pub async fn library_export_catalog_owned(
    source: String,
    paths: Vec<String>,
) -> Result<OwnedReport, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let lib = rawtonic_catalog::Library::open(Path::new(&source)).map_err(|e| e.to_string())?;
        let mut ids = crate::session_bridge::asset_ids(&lib, &paths)?;
        ids.sort();
        ids.dedup();
        let owned = rawtonic_ingest::catalog_export::owned_elsewhere(&lib, &ids)
            .map_err(|e| format!("{e:#}"))?;
        let (mut inside, mut bytes) = (0, 0);
        for id in &ids {
            let asset = lib.asset(id).map_err(|e| format!("{e:#}"))?;
            inside += usize::from(asset.path.starts_with(&lib.directory));
            bytes += asset.size;
        }
        Ok(OwnedReport {
            total: ids.len(),
            owned,
            inside,
            bytes,
            exported: lib
                .directory
                .join(rawtonic_catalog::catalog_import::EXPORT_BASELINE)
                .is_file(),
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn library_export_catalog_cancel() {
    CANCEL_EXPORT.store(true, Ordering::Release);
}

static CANCEL_IMPORT: AtomicBool = AtomicBool::new(false);

pub const IMPORT_PROGRESS: &str = "catalog-import-progress";

/// What the catalog at `other` would bring into the open catalog at
/// `target`: new, changed and (counted) unchanged photographs. Reads only.
#[tauri::command]
pub async fn library_import_catalog_review(
    target: String,
    other: String,
) -> Result<rawtonic_ingest::catalog_import::Review, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let lib = rawtonic_catalog::Library::open(Path::new(&target)).map_err(|e| e.to_string())?;
        let source = rawtonic_ingest::catalog_import::open_source(&lib, Path::new(&other))
            .map_err(|e| format!("{e:#}"))?;
        rawtonic_ingest::catalog_import::review(&lib, &source).map_err(|e| format!("{e:#}"))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Imports the catalog at `other` into the open catalog at `target` as
/// `options` says, in one transaction (copies of originals first). Holds
/// the ingest gate.
#[tauri::command]
pub async fn library_import_catalog(
    target: String,
    other: String,
    options: rawtonic_ingest::catalog_import::Options,
    app: tauri::AppHandle,
) -> Result<CatalogImported, CommandError> {
    let thumbnails = app.clone();
    let imported = tauri::async_runtime::spawn_blocking(move || {
        crate::session_bridge::holding_import_gate(
            "Wait for the current import or library copy to finish",
            || {
                CANCEL_IMPORT.store(false, Ordering::Release);
                let lib = rawtonic_catalog::Library::open(Path::new(&target))
                    .map_err(|e| e.to_string())?;
                import_catalog(&lib, Path::new(&other), &options, |progress| {
                    let _ = app.emit(IMPORT_PROGRESS, progress);
                })
            },
        )
    })
    .await
    .map_err(|e| e.to_string())??;
    // Their tiles show what came in, as after a Lightroom import.
    crate::file_management::refresh_thumbnails(thumbnails, imported.changed_paths.clone());
    Ok(imported)
}

/// The import itself and the sidecars that follow it.
fn import_catalog(
    lib: &rawtonic_catalog::Library,
    other: &Path,
    options: &rawtonic_ingest::catalog_import::Options,
    mut emit: impl FnMut(rawtonic_ingest::catalog_import::Progress),
) -> Result<CatalogImported, CommandError> {
    // Every other writer of a photograph's edits takes these turns. Held from
    // before the database is written until the sidecars follow: a save made
    // meanwhile then reads what came in and is refused, instead of checking
    // the edit from before and writing over it, rating included.
    let turns = crate::library_search::metadata_turn;
    let mut held = None;
    let receipt =
        rawtonic_ingest::catalog_import::import(lib, other, options, &CANCEL_IMPORT, |progress| {
            if progress.phase == "applying" {
                held = Some(turns());
            }
            emit(progress);
        })
        // A failure after Cancel is the cancel, whichever step saw it.
        .map_err(|e| {
            CommandError::internal(format!("{e:#}"))
                .or_cancelled(CANCEL_IMPORT.load(Ordering::Acquire))
        })?;
    // The editor and listings read an online photograph's edits and virtual
    // copies from the sidecars beside it.
    let _turns = held.unwrap_or_else(turns);
    for id in &receipt.report.touched {
        crate::session_bridge::rederive(lib, id);
    }
    let changed_paths = changed_paths(lib, &receipt.report);
    Ok(CatalogImported {
        receipt,
        changed_paths,
    })
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogImported {
    #[serde(flatten)]
    receipt: rawtonic_ingest::catalog_import::Receipt,
    /// The photographs already here whose edits or virtual copies the import
    /// changed, each with its copies: what is shown of them is out of date.
    changed_paths: Vec<String>,
}

fn changed_paths(
    lib: &rawtonic_catalog::Library,
    report: &rawtonic_catalog::catalog_import::Report,
) -> Vec<String> {
    // `touched` begins with the new photographs, which nothing shows yet.
    let mut ids: Vec<&String> = report.touched.iter().skip(report.added).collect();
    ids.sort();
    ids.dedup();
    ids.into_iter()
        .filter_map(|id| Some((id, lib.asset(id).ok()?.path)))
        .flat_map(|(id, path)| {
            let path = path.to_string_lossy().into_owned();
            let copies = lib.copies(id).unwrap_or_default();
            std::iter::once(path.clone()).chain(
                copies
                    .into_iter()
                    .map(move |copy| format!("{path}?vc={copy}")),
            )
        })
        .collect()
}

#[tauri::command]
pub fn library_import_catalog_cancel() {
    CANCEL_IMPORT.store(true, Ordering::Release);
}

/// Run once by the next Undo or Redo, after the metadata is written and
/// before the sidecars follow.
#[cfg(test)]
static BEFORE_UNDO_SIDECARS: std::sync::Mutex<Option<Box<dyn FnOnce() + Send>>> =
    std::sync::Mutex::new(None);

/// Undo (`undo`) or Redo of an import's metadata replacements in the
/// catalog at `target`: all of them or none (a photograph changed since
/// refuses the step). The replaced edits travel in each photograph's
/// history.
#[tauri::command]
pub async fn library_import_catalog_travel(
    target: String,
    steps: Vec<rawtonic_catalog::XmpUndo>,
    undo: bool,
) -> Result<(), String> {
    // The turns are taken here, not by `with_library`: its write lock alone
    // lets a save in Develop write the metadata it read before over this.
    crate::session_bridge::with_library(target, false, move |lib| {
        // Held until the sidecars follow: a photograph left with no edit and
        // no metadata is read from its sidecar, and until then that still
        // holds what the import brought.
        let _turns = crate::library_search::metadata_turn();
        lib.travel_import(&steps, undo)
            .map_err(|e| format!("{e:#}"))?;
        #[cfg(test)]
        if let Some(hook) = BEFORE_UNDO_SIDECARS.lock().unwrap().take() {
            hook();
        }
        // The derived editor sidecars and the XMP follow the metadata.
        for step in &steps {
            crate::session_bridge::rederive(lib, &step.asset);
        }
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// The Standard previews of the exported photographs, into the staged
/// catalog: of a copied original where the catalog keeps its previews, of
/// one left where it is among the catalog's carried previews.
fn copy_previews(
    stage: &Path,
    exported: &[Exported],
    cancel: &AtomicBool,
) -> anyhow::Result<usize> {
    copy_previews_from(
        stage,
        exported,
        cancel,
        preview_proxy::outside_sessions_dir().as_deref(),
    )
}

/// `copy_previews` with the previews of photographs outside sessions in
/// `outside`.
fn copy_previews_from(
    stage: &Path,
    exported: &[Exported],
    cancel: &AtomicBool,
    outside: Option<&Path>,
) -> anyhow::Result<usize> {
    let carried = stage.join(".cache").join(preview_proxy::CARRIED_PREVIEWS);
    let mut copied = 0;
    let mut kept = preview_proxy::KeptIndex::default();
    for photo in exported {
        anyhow::ensure!(
            !cancel.load(Ordering::Acquire),
            rawtonic_runtime::Cancelled::new("Copy cancelled")
        );
        let inside = photo.to.starts_with(stage);
        if preview_proxy::copy_standard(
            &photo.from,
            &photo.to,
            (!inside).then_some(carried.as_path()),
            outside,
            &mut kept,
        )
        .map_err(anyhow::Error::msg)?
        {
            copied += 1;
        }
    }
    Ok(copied)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rawtonic_catalog::{Library, Mode};
    use rawtonic_fs::Canonical;
    use std::fs;

    fn preview_bytes() -> Vec<u8> {
        let image = image::DynamicImage::new_rgb32f(4, 2);
        let key = preview_proxy::ProxyKey {
            file_size: 3,
            modified_ns: 1,
            decoder: "test".into(),
            engine: 1,
        };
        preview_proxy::encode(&image, 8, 4, key)
    }

    /// Previews follow the photographs into the new catalog: a copied
    /// original's (a session's always is) under the catalog's previews,
    /// named for its new place; a referenced one's among the carried
    /// previews, which opening the catalog on another computer makes that
    /// photograph's previews.
    #[test]
    fn standard_previews_go_with_the_exported_photographs() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonical().unwrap();
        let outside = root.join("app-previews");
        let bytes = preview_bytes();
        let session = Library::create(&root.join("Session"), "S", Mode::Session).unwrap();
        let photo = session.directory.join("Capture/a.arw");
        fs::write(&photo, b"raw").unwrap();
        let id = session.add_asset(&photo).unwrap().id;
        let preview = preview_proxy::proxy_path(&photo).unwrap();
        fs::create_dir_all(preview.parent().unwrap()).unwrap();
        fs::write(&preview, &bytes).unwrap();
        let catalog = Library::create(&root.join("Main"), "Main", Mode::Catalog).unwrap();
        let external = root.join("Shoot/b.arw");
        fs::create_dir_all(external.parent().unwrap()).unwrap();
        fs::write(&external, b"raw").unwrap();
        let external_id = catalog.add_asset(&external).unwrap().id;
        let external_preview =
            preview_proxy::standard_path_with(&external, Some(&outside)).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(&external_preview, &bytes).unwrap();
        let export = |source: &Path, id: &str, name: &str| {
            let to = root.join(name);
            let receipt = export_catalog(
                source,
                &[id.to_string()],
                &to,
                &Options {
                    name: name.into(),
                    include_originals: false,
                    leave_out_owned_elsewhere: false,
                },
                &AtomicBool::new(false),
                |_| {},
                |stage, exported, cancel| {
                    copy_previews_from(stage, exported, cancel, Some(&outside))
                },
            )
            .unwrap();
            assert_eq!(receipt.previews, 1, "{name}");
            to
        };
        let copied = export(&session.directory, &id, "Copied");
        let place = Library::open(&copied).unwrap().asset(&id).unwrap().path;
        let moved = preview_proxy::proxy_path(&place).unwrap();
        assert!(moved.starts_with(&copied), "{}", moved.display());
        assert!(moved.is_file());
        let referenced = export(&catalog.directory, &external_id, "Referenced");
        let carried: Vec<_> = fs::read_dir(
            referenced
                .join(".cache")
                .join(preview_proxy::CARRIED_PREVIEWS),
        )
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
        assert_eq!(carried, [external_preview.file_name().unwrap()]);
        for file in [&preview, &external_preview] {
            assert_eq!(
                fs::read(file).unwrap(),
                bytes,
                "the source's preview is unchanged"
            );
        }
    }

    /// After an import the editor and listings find a photograph's new
    /// edit and virtual copies in the sidecars beside it.
    #[test]
    fn imported_edits_and_copies_reach_the_sidecars() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonical().unwrap();
        let lib = Library::create(&root.join("Main"), "Main", Mode::Catalog).unwrap();
        let photo = root.join("Shoot/a.arw");
        fs::create_dir_all(photo.parent().unwrap()).unwrap();
        fs::write(&photo, b"raw").unwrap();
        let id = lib.add_asset(&photo).unwrap().id;
        lib.save_editor_state(&id, &serde_json::json!({"adjustments": {"exposure": 1}}))
            .unwrap();
        lib.save_copy_state(
            &id,
            "c0ffee",
            &serde_json::json!({"adjustments": {"exposure": 2}}),
        )
        .unwrap();
        // An untouched photograph whose only edit is a virtual copy.
        let untouched = root.join("Shoot/b.arw");
        fs::write(&untouched, b"raw b").unwrap();
        let b = lib.add_asset(&untouched).unwrap().id;
        lib.save_copy_state(
            &b,
            "b0b0b0",
            &serde_json::json!({"adjustments": {"exposure": 3}}),
        )
        .unwrap();
        assert!(lib.editor_state(&b).unwrap().is_none());
        crate::session_bridge::rederive(&lib, &id);
        crate::session_bridge::rederive(&lib, &b);
        let read = |name: &str| -> serde_json::Value {
            serde_json::from_slice(&fs::read(photo.with_file_name(name)).unwrap()).unwrap()
        };
        assert_eq!(read("a.arw.rrdata")["adjustments"]["exposure"], 1);
        assert_eq!(read("a.arw.c0ffee.rrdata")["adjustments"]["exposure"], 2);
        assert_eq!(read("b.arw.b0b0b0.rrdata")["adjustments"]["exposure"], 3);
        assert!(!untouched.with_file_name("b.arw.rrdata").exists());
        assert_eq!(fs::read(&photo).unwrap(), b"raw");
        assert_eq!(fs::read(&untouched).unwrap(), b"raw b");

        // What the app is told is out of date: the changed photographs once
        // each, with their copies, not the new ones.
        let report = rawtonic_catalog::catalog_import::Report {
            added: 1,
            touched: vec![b.clone(), id.clone(), id.clone()],
            ..Default::default()
        };
        let shown = lib.asset(&id).unwrap().path.display().to_string();
        assert_eq!(
            changed_paths(&lib, &report),
            [shown.clone(), format!("{shown}?vc=c0ffee")]
        );
    }

    /// Develop saves while an import writes: the save waits for it and is
    /// refused, instead of checking the edit from before and writing that
    /// photograph's edit and rating over what was imported.
    #[test]
    fn an_editor_save_waits_for_the_import_and_is_refused() {
        use rawtonic_catalog::catalog_import::Choice;
        use rawtonic_ingest::catalog_import::{NewPhotos, Options};
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonical().unwrap();
        let catalog = |name: &str| {
            let lib = Library::create(&root.join(name), name, Mode::Catalog).unwrap();
            let photo = root.join(name).join("Photos/a.arw");
            fs::create_dir_all(photo.parent().unwrap()).unwrap();
            fs::write(&photo, b"raw").unwrap();
            let id = lib.add_asset(&photo).unwrap().id;
            (lib, photo, id)
        };
        let (main, photo, id) = catalog("Main");
        let (other, _, theirs) = catalog("Other");
        other
            .save_editor_state(
                &theirs,
                &serde_json::json!({"version": 1, "rating": 4, "tags": [],
                    "adjustments": {"exposure": 1.5}}),
            )
            .unwrap();
        drop(other);
        let options = Options {
            new_photos: NewPhotos::Reference,
            changed: Some(Choice::Replace),
            overrides: Default::default(),
            include_new: true,
            before_snapshot: "Before import".into(),
            kept_snapshot: "Not imported".into(),
        };
        // What the editor showed: a photograph never edited.
        let shown = crate::file_management::recipe_revision(&serde_json::Value::Null);
        let mut save = None;
        import_catalog(&main, &root.join("Other"), &options, |progress| {
            if progress.phase != "applying" {
                return;
            }
            let (path, shown) = (photo.to_string_lossy().into_owned(), shown.clone());
            let saving = std::thread::spawn(move || {
                crate::file_management::write_editor_save_from(
                    &path,
                    serde_json::json!({"exposure": -2.5}),
                    None,
                    Some(&shown),
                )
                .map(|_| ())
            });
            // Time enough to save, were it allowed to meanwhile.
            std::thread::sleep(std::time::Duration::from_millis(500));
            save = Some(saving);
        })
        .unwrap();
        let refused = save.expect("the import wrote").join().unwrap();
        assert!(
            refused
                .as_ref()
                .is_err_and(|e| e.contains("saved edits changed on disk")),
            "{refused:?}"
        );
        let state = main.editor_state(&id).unwrap().unwrap();
        assert_eq!(state["adjustments"]["exposure"], 1.5);
        assert_eq!(state["rating"], 4);
    }

    /// Develop saves while the Undo of an import puts the metadata back: the
    /// save, checked before, does not write the imported rating over it.
    #[test]
    fn an_editor_save_under_way_does_not_write_over_the_undone_metadata() {
        use rawtonic_catalog::catalog_import::Choice;
        use rawtonic_ingest::catalog_import::{NewPhotos, Options};
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonical().unwrap();
        let catalog = |name: &str| {
            let lib = Library::create(&root.join(name), name, Mode::Catalog).unwrap();
            let photo = root.join(name).join("Photos/a.arw");
            fs::create_dir_all(photo.parent().unwrap()).unwrap();
            fs::write(&photo, b"raw").unwrap();
            let id = lib.add_asset(&photo).unwrap().id;
            (lib, photo, id)
        };
        let (main, photo, id) = catalog("Main");
        let (other, _, theirs) = catalog("Other");
        other
            .save_editor_state(
                &theirs,
                &serde_json::json!({"version": 1, "rating": 4, "tags": [],
                    "adjustments": {"exposure": 1.5}}),
            )
            .unwrap();
        drop(other);
        let options = Options {
            new_photos: NewPhotos::Reference,
            changed: Some(Choice::Replace),
            overrides: Default::default(),
            include_new: true,
            before_snapshot: "Before import".into(),
            kept_snapshot: "Not imported".into(),
        };
        let imported = import_catalog(&main, &root.join("Other"), &options, |_| {}).unwrap();
        let steps = imported.receipt.report.undo;
        assert_eq!(steps.len(), 1);
        let shown = crate::file_management::recipe_revision(
            &main.editor_state(&id).unwrap().unwrap()["adjustments"],
        );
        let (checked, wait) = std::sync::mpsc::channel();
        let path = photo.to_string_lossy().into_owned();
        let save = std::thread::spawn(move || {
            crate::file_management::AFTER_RECIPE_CHECK.set(Some(Box::new(move || {
                checked.send(()).unwrap();
                std::thread::sleep(std::time::Duration::from_millis(500));
            })));
            crate::file_management::write_editor_save_from(
                &path,
                serde_json::json!({"exposure": -2.5}),
                None,
                Some(&shown),
            )
            .map(|_| ())
        });
        wait.recv().expect("the save read the edit");
        let target = root.join("Main").to_string_lossy().into_owned();
        tauri::async_runtime::block_on(library_import_catalog_travel(target, steps, true)).unwrap();
        save.join().unwrap().unwrap();
        let state = main.editor_state(&id).unwrap().unwrap();
        assert_eq!(state["rating"], 0, "the Undo: {state}");
        assert_eq!(state["adjustments"]["exposure"], -2.5, "the save: {state}");
    }

    /// An import that only rated a photograph never edited, undone: until its
    /// sidecar follows, that file is what a save reads, so none may be made.
    #[test]
    fn an_editor_save_during_the_undo_does_not_read_the_sidecar_from_before() {
        use rawtonic_catalog::catalog_import::Choice;
        use rawtonic_ingest::catalog_import::{NewPhotos, Options};
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonical().unwrap();
        let catalog = |name: &str| {
            let lib = Library::create(&root.join(name), name, Mode::Catalog).unwrap();
            let photo = root.join(name).join("Photos/a.arw");
            fs::create_dir_all(photo.parent().unwrap()).unwrap();
            fs::write(&photo, b"raw").unwrap();
            let id = lib.add_asset(&photo).unwrap().id;
            (lib, photo, id)
        };
        let (main, photo, id) = catalog("Main");
        let (other, _, theirs) = catalog("Other");
        other
            .save_editor_state(
                &theirs,
                &serde_json::json!({"version": 1, "rating": 4, "tags": [], "adjustments": null}),
            )
            .unwrap();
        drop(other);
        let options = Options {
            new_photos: NewPhotos::Reference,
            changed: Some(Choice::Replace),
            overrides: Default::default(),
            include_new: true,
            before_snapshot: "Before import".into(),
            kept_snapshot: "Not imported".into(),
        };
        let imported = import_catalog(&main, &root.join("Other"), &options, |_| {}).unwrap();
        let steps = imported.receipt.report.undo;
        assert_eq!(steps.len(), 1);
        let shown = crate::file_management::recipe_revision(&serde_json::Value::Null);
        let path = photo.to_string_lossy().into_owned();
        let (started, save) = std::sync::mpsc::channel();
        *BEFORE_UNDO_SIDECARS.lock().unwrap() = Some(Box::new(move || {
            let saving = std::thread::spawn(move || {
                crate::file_management::write_editor_save_from(
                    &path,
                    serde_json::json!({"exposure": -2.5}),
                    None,
                    Some(&shown),
                )
                .map(|_| ())
            });
            // Long enough to finish, were it allowed to meanwhile.
            let begun = std::time::Instant::now();
            while !saving.is_finished() && begun.elapsed() < std::time::Duration::from_secs(2) {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            started.send(saving).unwrap();
        }));
        let target = root.join("Main").to_string_lossy().into_owned();
        tauri::async_runtime::block_on(library_import_catalog_travel(target, steps, true)).unwrap();
        save.recv().unwrap().join().unwrap().unwrap();
        let state = main.editor_state(&id).unwrap().unwrap();
        assert_eq!(state["rating"], 0, "the Undo: {state}");
        assert_eq!(state["adjustments"]["exposure"], -2.5, "the save: {state}");
    }
}
