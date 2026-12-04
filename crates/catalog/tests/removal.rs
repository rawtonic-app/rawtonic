//! Remove from Library (RFL1, G40): photographs leave the library, their
//! files and sidecars stay untouched; Undo and an explicit import bring
//! them back with their records.
use rawtonic_catalog::folder_sync::{SyncAction, SyncOptions, is_photo};
use rawtonic_catalog::{ImportKind, Library, Mode, Rule};
use rawtonic_fs::Canonical;
use std::{fs, path::Path, sync::atomic::AtomicBool};

fn photo(path: &Path, seed: u8) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut bytes = vec![seed; 300_000];
    bytes[150_000] = seed.wrapping_add(1);
    fs::write(path, bytes).unwrap();
}

fn visible(lib: &Library) -> usize {
    lib.summary().unwrap().assets
}

#[test]
fn removed_photos_keep_their_files_and_come_back_on_undo_with_their_records() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("Job");
    let lib = Library::create(&dir, "Job", Mode::Session).unwrap();
    let a = dir.join("Capture/A.ARW");
    let b = dir.join("Capture/B.ARW");
    photo(&a, 1);
    photo(&b, 2);
    let sidecar = dir.join("Capture/A.ARW.rrdata");
    fs::write(&sidecar, b"{\"keep\":true}").unwrap();
    let xmp = dir.join("Capture/A.xmp");
    fs::write(&xmp, b"<x/>").unwrap();
    let asset = lib.add_asset(&a).unwrap();
    lib.add_asset(&b).unwrap();
    let mut metadata = lib.metadata(&asset.id).unwrap();
    metadata.rating = 4;
    lib.set_metadata(&asset.id, &metadata).unwrap();
    lib.save_editor_state(
        &asset.id,
        &serde_json::json!({"adjustments":{"exposure":1}}),
    )
    .unwrap();
    let album = lib.create_collection("Picks", None).unwrap();
    lib.add_to_collection(&album.id, std::slice::from_ref(&asset.id))
        .unwrap();
    let before: Vec<_> = [&a, &sidecar, &xmp]
        .iter()
        .map(|p| fs::read(p).unwrap())
        .collect();
    assert_eq!(visible(&lib), 2);

    let removal = lib.remove_photos(std::slice::from_ref(&a)).unwrap();
    assert_eq!(removal.removed, vec![asset.id.clone()]);
    assert!(removal.not_in_library.is_empty());

    // The file, its sidecar and its XMP are untouched.
    let after: Vec<_> = [&a, &sidecar, &xmp]
        .iter()
        .map(|p| fs::read(p).unwrap())
        .collect();
    assert_eq!(before, after);
    // Gone from every view: counts, searches, albums; listed as removed.
    assert_eq!(visible(&lib), 1);
    assert!(lib.search(&Rule::text("A.ARW")).unwrap().is_empty());
    assert!(lib.collection_assets(&album.id).unwrap().is_empty());
    assert_eq!(
        lib.removed_below(&dir.join("Capture")).unwrap(),
        vec![Path::new("A.ARW").to_path_buf()]
    );
    let index = lib.index_entries().unwrap();
    assert!(index.values().any(|e| e.id == asset.id && e.removed));
    // Removing it again changes nothing (no second Undo step).
    assert!(
        lib.remove_photos(std::slice::from_ref(&a))
            .unwrap()
            .removed
            .is_empty()
    );
    // An edit's implicit registration does not bring it back.
    lib.add_asset(&a).unwrap();
    assert_eq!(visible(&lib), 1);

    // Undo: back with its rating, edit and album.
    assert_eq!(
        lib.set_removed(&removal.removed, false).unwrap(),
        removal.removed
    );
    assert_eq!(visible(&lib), 2);
    let back = lib.asset_at(&a).unwrap().unwrap();
    assert_eq!(back.id, asset.id);
    assert_eq!(back.rating, 4);
    assert!(lib.editor_state(&asset.id).unwrap().is_some());
    assert_eq!(lib.collection_assets(&album.id).unwrap().len(), 1);
    assert!(lib.removed_below(&dir).unwrap().is_empty());
    // Redo.
    assert_eq!(
        lib.set_removed(&removal.removed, true).unwrap(),
        removal.removed
    );
    assert_eq!(visible(&lib), 1);
}

#[test]
fn an_import_of_a_removed_photo_brings_it_back_and_synchronize_offers_it_as_new() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("Catalog");
    let lib = Library::create(&dir, "Catalog", Mode::Catalog).unwrap();
    fs::create_dir_all(tmp.path().join("Shoot")).unwrap();
    let shoot = tmp.path().join("Shoot").canonical().unwrap();
    let a = shoot.join("A.NEF");
    let never = shoot.join("B.NEF");
    photo(&a, 3);
    photo(&never, 4);
    let asset = lib.add_asset(&a).unwrap();
    assert_eq!(lib.folders().unwrap()[0].photos, 1);

    // A listed file never registered leaves the views too; a path that is
    // no file is left alone.
    let gone = shoot.join("Gone.NEF");
    let removal = lib
        .remove_photos(&[a.clone(), never.clone(), gone.clone()])
        .unwrap();
    assert_eq!(removal.removed.len(), 2);
    assert_eq!(removal.not_in_library, vec![gone]);
    assert!(a.is_file() && never.is_file());
    assert_eq!(visible(&lib), 0);
    assert!(lib.folders().unwrap().iter().all(|f| f.photos == 0));
    let mut listed = lib.removed_below(&shoot).unwrap();
    listed.sort();
    assert_eq!(
        listed,
        vec![Path::new("A.NEF").to_path_buf(), "B.NEF".into()]
    );
    // Synchronize Folder offers the files as new, as Lightroom does.
    let cancel = AtomicBool::new(false);
    let plan = lib
        .scan_folder_sync(
            Some(&shoot),
            &SyncOptions {
                accept: &is_photo,
                cancel: &cancel,
                progress: &|_| {},
            },
        )
        .unwrap();
    let mut new: Vec<_> = plan.new_files.iter().map(|f| f.path.clone()).collect();
    new.sort();
    assert_eq!(new, vec![a.clone(), never.clone()]);
    assert!(plan.removed.is_empty());
    // Nor is a removed photograph offline when its file goes.
    fs::remove_file(&never).unwrap();
    lib.check_files().unwrap();
    assert!(lib.offline_in(&shoot, false).unwrap().is_empty());

    // Importing the file brings the photograph back with its record.
    let report = {
        let _batch = lib.import_batch(ImportKind::Sync);
        lib.add_files(std::slice::from_ref(&a)).unwrap()
    };
    // Counted as added (Synchronize Folder's summary) and Previous Import.
    assert_eq!(report.added.len(), 1);
    assert!(report.known.is_empty());
    assert_eq!(lib.previous_import().unwrap().unwrap().count, 1);
    assert_eq!(lib.asset_at(&a).unwrap().unwrap().id, asset.id);
    assert_eq!(visible(&lib), 1);
}

#[test]
fn a_session_does_not_take_a_file_outside_it_to_remove() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("Job");
    let lib = Library::create(&dir, "Job", Mode::Session).unwrap();
    let outside = tmp.path().join("Elsewhere/C.ARW");
    photo(&outside, 5);
    let removal = lib.remove_photos(std::slice::from_ref(&outside)).unwrap();
    assert!(removal.removed.is_empty());
    assert_eq!(removal.not_in_library, vec![outside]);
}

#[cfg(unix)]
#[test]
fn a_removed_hard_link_name_is_new_to_synchronize_not_a_copy_of_the_other() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("Job");
    let lib = Library::create(&dir, "Job", Mode::Session).unwrap();
    let capture = dir.join("Capture/A.ARW");
    let selects = dir.join("Selects/A.ARW");
    photo(&capture, 6);
    fs::create_dir_all(selects.parent().unwrap()).unwrap();
    fs::hard_link(&capture, &selects).unwrap();
    lib.add_asset(&capture).unwrap();
    let id = lib.add_asset(&selects).unwrap().id;
    lib.remove_photos(std::slice::from_ref(&selects)).unwrap();
    let cancel = AtomicBool::new(false);
    let plan = lib
        .scan_folder_sync(
            None,
            &SyncOptions {
                accept: &is_photo,
                cancel: &cancel,
                progress: &|_| {},
            },
        )
        .unwrap();
    let new: Vec<_> = plan.new_files.iter().map(|f| f.path.clone()).collect();
    assert_eq!(new, vec![selects.canonical().unwrap()]);
    assert!(plan.copies.is_empty());
    let report = lib.add_files(&new).unwrap();
    assert_eq!(report.added.len(), 1);
    assert_eq!(lib.asset_at(&selects).unwrap().unwrap().id, id);
}

#[test]
fn applying_synchronize_folder_brings_a_removed_photo_back_as_added() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("Job");
    let lib = Library::create(&dir, "Job", Mode::Session).unwrap();
    let a = dir.join("Capture/A.ARW");
    photo(&a, 8);
    let id = lib.add_asset(&a).unwrap().id;
    lib.remove_photos(std::slice::from_ref(&a)).unwrap();
    let cancel = AtomicBool::new(false);
    let plan = lib
        .scan_folder_sync(
            None,
            &SyncOptions {
                accept: &is_photo,
                cancel: &cancel,
                progress: &|_| {},
            },
        )
        .unwrap();
    let actions: Vec<_> = plan
        .new_files
        .iter()
        .map(|f| SyncAction::Add {
            path: f.path.clone(),
            identity: f.identity.clone(),
        })
        .collect();
    assert_eq!(actions.len(), 1);
    let applied = {
        let _batch = lib.import_batch(ImportKind::Sync);
        lib.apply_folder_sync(&actions).unwrap()
    };
    assert!(applied.skipped.is_empty(), "{:?}", applied.skipped);
    assert_eq!(applied.added.len(), 1);
    assert_eq!(lib.asset_at(&a).unwrap().unwrap().id, id);
    assert!(!lib.asset(&id).unwrap().removed);
}

#[test]
fn a_removed_photos_companion_leaves_the_listing_with_it() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("Job");
    let lib = Library::create(&dir, "Job", Mode::Session).unwrap();
    let raw = dir.join("Capture/A.ARW");
    photo(&raw, 9);
    fs::write(dir.join("Capture/A.JPG"), b"jpeg").unwrap();
    let id = lib.add_asset(&raw).unwrap().id;
    lib.set_companion(&id, Some("A.JPG")).unwrap();
    lib.remove_photos(std::slice::from_ref(&raw)).unwrap();
    let mut below = lib.removed_below(&dir.join("Capture")).unwrap();
    below.sort();
    assert_eq!(
        below,
        vec![Path::new("A.ARW").to_path_buf(), "A.JPG".into()]
    );
}

#[test]
fn another_file_at_a_removed_photos_place_comes_in_as_a_new_photo() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("Catalog");
    let lib = Library::create(&dir, "Catalog", Mode::Catalog).unwrap();
    fs::create_dir_all(tmp.path().join("Shoot")).unwrap();
    let shoot = tmp.path().join("Shoot").canonical().unwrap();
    let a = shoot.join("DSC_0001.NEF");
    photo(&a, 5);
    let asset = lib.add_asset(&a).unwrap();
    let mut metadata = lib.metadata(&asset.id).unwrap();
    metadata.rating = 5;
    lib.set_metadata(&asset.id, &metadata).unwrap();
    lib.remove_photos(std::slice::from_ref(&a)).unwrap();
    // The camera reuses the file name for another picture.
    photo(&a, 6);
    let report = lib.add_files(std::slice::from_ref(&a)).unwrap();
    assert_eq!(report.added.len(), 1);
    let now = lib.asset_at(&a).unwrap().unwrap();
    assert_ne!(now.id, asset.id, "a new photograph, not the removed one");
    assert_eq!(
        lib.metadata(&now.id).unwrap().rating,
        0,
        "no inherited edit"
    );
    assert_eq!(visible(&lib), 1);
}
