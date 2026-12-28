//! A saved edit that is there but cannot be read is never taken for "no
//! edits": nothing writes over its file (BADSIDECAR1).
use super::*;
use serde_json::json;
use std::path::PathBuf;

const SAVED: &str =
    r#"{"version":1,"rating":4,"tags":["sea"],"adjustments":{"exposure":1.5,"contrast":20}}"#;

/// A photo outside any library with its saved edits.
fn edited_photo(folder: &Path, name: &str) -> (String, PathBuf) {
    let photo = folder.join(name);
    fs::write(&photo, b"synthetic original").unwrap();
    let path = photo.to_string_lossy().into_owned();
    let (_, sidecar) = parse_virtual_path(&path);
    fs::write(&sidecar, SAVED).unwrap();
    (path, sidecar)
}

/// Ways a saved edit cannot be read.
#[derive(Clone, Copy, Debug)]
enum Damage {
    CutOff,
    Empty,
    NotText,
    Folder,
    #[cfg(unix)]
    NoPermission,
}

const DAMAGES: &[Damage] = &[
    Damage::CutOff,
    Damage::Empty,
    Damage::NotText,
    Damage::Folder,
    #[cfg(unix)]
    Damage::NoPermission,
];

impl Damage {
    fn apply(self, sidecar: &Path) {
        match self {
            Self::CutOff => fs::write(sidecar, &SAVED[..60]).unwrap(),
            Self::Empty => fs::write(sidecar, "").unwrap(),
            Self::NotText => fs::write(sidecar, [0xff, 0xfe, 0x00, 0x80]).unwrap(),
            Self::Folder => {
                fs::remove_file(sidecar).unwrap();
                fs::create_dir(sidecar).unwrap();
            }
            #[cfg(unix)]
            Self::NoPermission => permit(sidecar, 0o000),
        }
    }
}

#[cfg(unix)]
fn permit(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

/// What is at `sidecar`, whoever may read it.
fn at(sidecar: &Path) -> Option<Vec<u8>> {
    #[cfg(unix)]
    if sidecar.is_file() {
        permit(sidecar, 0o644);
    }
    fs::read(sidecar).ok()
}

/// Runs `write` on a photo with each damage: it must fail, name the file and
/// leave it as it was.
fn refused(write: impl Fn(&str, &Path) -> Result<(), String>) {
    for damage in DAMAGES {
        let temp = tempfile::tempdir().unwrap();
        let (path, sidecar) = edited_photo(temp.path(), "a.jpg");
        damage.apply(&sidecar);
        let before = {
            let twin = tempfile::tempdir().unwrap();
            let (_, same) = edited_photo(twin.path(), "a.jpg");
            damage.apply(&same);
            at(&same)
        };
        let result = write(&path, &sidecar);
        assert_eq!(at(&sidecar), before, "{damage:?}: the file was replaced");
        let error = result.expect_err(&format!("{damage:?}: written"));
        assert!(error.contains("a.jpg.rrdata"), "{damage:?}: {error}");
        let names: Vec<_> = fs::read_dir(temp.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names.len(), 2, "{damage:?}: {names:?}");
    }
}

fn exposure(_: &str, _: &Path, sidecar: &Path) -> Result<ImageMetadata, String> {
    let mut metadata = crate::exif_processing::load_sidecar(sidecar);
    metadata.adjustments["exposure"] = json!(0.25);
    Ok(metadata)
}

fn only_failure(edits: SidecarEdits) -> Result<(), String> {
    match edits.failures.into_iter().next() {
        Some((_, error)) => Err(error),
        None => Ok(()),
    }
}

#[test]
fn an_editor_save_leaves_unreadable_edits_alone() {
    refused(|path, _| write_editor_save(path, json!({"exposure": 0.25}), None).map(|_| ()));
}

/// Paste, preset, Reset and the undo of a batch all write through
/// `edit_sidecars`.
#[test]
fn a_batch_edit_leaves_unreadable_edits_alone() {
    refused(|path, _| {
        let (changes, edits) = edit_sidecars_recorded(&[path.to_string()], None, exposure);
        assert!(changes.is_empty(), "no undo step for what was not written");
        only_failure(edits)
    });
    refused(|path, _| {
        only_failure(edit_sidecars(&[path.to_string()], None, |_, _, sidecar| {
            let mut metadata = crate::exif_processing::load_sidecar(sidecar);
            metadata.adjustments = reset_recipe(&metadata.adjustments, true);
            Ok(metadata)
        }))
    });
}

#[test]
fn the_others_of_a_batch_are_still_written() {
    let temp = tempfile::tempdir().unwrap();
    let photos: Vec<_> = ["a.jpg", "b.jpg", "c.jpg"]
        .iter()
        .map(|name| edited_photo(temp.path(), name))
        .collect();
    Damage::CutOff.apply(&photos[1].1);
    let paths: Vec<String> = photos.iter().map(|(path, _)| path.clone()).collect();
    let (changes, edits) = edit_sidecars_recorded(&paths, None, exposure);
    assert_eq!(changes.len(), 2);
    assert_eq!(edits.failures.len(), 1);
    assert_eq!(edits.failures[0].0, paths[1]);
    for at in [0, 2] {
        let saved = crate::exif_processing::load_sidecar(&photos[at].1);
        assert_eq!(saved.adjustments["exposure"], 0.25);
        assert_eq!(saved.rating, 4);
    }
}

#[test]
fn ratings_and_labels_leave_unreadable_edits_alone() {
    for value in [
        CullingValue::Rating(2),
        CullingValue::Color(Some("red".into())),
    ] {
        refused(|path, _| {
            let write = CullingWrite {
                path: path.to_string(),
                value: value.clone(),
                asset_id: None,
                directory: None,
            };
            write_culling_sidecar(write, None).map(|_| ())
        });
    }
}

#[test]
fn exif_text_leaves_unreadable_edits_alone() {
    refused(|path, _| {
        let updates = HashMap::from([("Artist".to_string(), "Someone".to_string())]);
        crate::file_management::update_exif_of(path, &updates)
    });
}

/// A virtual copy of a photo whose edits cannot be read would silently
/// start without them.
#[test]
fn a_virtual_copy_is_not_made_from_unreadable_edits() {
    refused(|_, sidecar| crate::file_management::operations::new_copy_state(sidecar).map(|_| ()));
}

/// With XMP sync on, opening or listing a photo writes what its XMP adds.
#[test]
fn opening_with_xmp_sync_leaves_unreadable_edits_alone() {
    for damage in DAMAGES {
        let temp = tempfile::tempdir().unwrap();
        let (path, sidecar) = edited_photo(temp.path(), "a.jpg");
        let xmp = rawtonic_metadata::sidecar_path(Path::new(&path)).unwrap();
        fs::write(&xmp, r#"<x xmp:Rating="3"/>"#).unwrap();
        damage.apply(&sidecar);
        #[cfg(unix)]
        let unreadable = matches!(damage, Damage::NoPermission);
        #[cfg(not(unix))]
        let unreadable = false;
        let before = if unreadable {
            Some(SAVED.as_bytes().to_vec())
        } else {
            at(&sidecar)
        };
        load_sidecar_with_xmp(Path::new(&path), &sidecar, true);
        assert_eq!(at(&sidecar), before, "{damage:?}");
    }
}

/// A network drive that fails for a moment: the read fails, the write a
/// moment later would succeed, over edits that are whole.
#[test]
fn a_read_that_failed_for_a_moment_is_not_written_over() {
    let temp = tempfile::tempdir().unwrap();
    let (path, sidecar) = edited_photo(temp.path(), "a.jpg");
    Damage::Folder.apply(&sidecar);
    let (_, edits) = edit_sidecars_recorded(&[path], None, |path, source, sidecar| {
        // The drive is back between the read and the write.
        fs::remove_dir(sidecar).unwrap();
        fs::write(sidecar, SAVED).unwrap();
        exposure(path, source, sidecar)
    });
    assert_eq!(edits.failures.len(), 1, "{edits:?}");
    // Refused before the edit ran: nothing touched the photo's file.
    assert!(sidecar.is_dir());
}

/// The library holds the photo's edits: its sidecar is only derived, so a
/// damaged one costs nothing and the next edit writes it anew.
#[test]
fn a_library_photo_keeps_its_edits_and_heals_a_damaged_sidecar() {
    use rawtonic_catalog::{Library, Mode};
    let temp = tempfile::tempdir().unwrap();
    let _lib = Library::create(temp.path(), "Damaged", Mode::Session).unwrap();
    let source = temp.path().join("Capture/a.jpg");
    fs::write(&source, b"synthetic original").unwrap();
    let paths = [source.to_string_lossy().into_owned()];
    let (_, sidecar) = parse_virtual_path(&paths[0]);
    crate::session_bridge::write_editor_sidecar(&sidecar, SAVED).unwrap();
    fs::write(&sidecar, &SAVED[..60]).unwrap();

    let (changes, edits) = edit_sidecars_recorded(&paths, None, exposure);
    assert!(edits.failures.is_empty(), "{edits:?}");
    assert_eq!(changes[0].before["exposure"], 1.5);
    let file: Value = serde_json::from_slice(&fs::read(&sidecar).unwrap()).unwrap();
    assert_eq!(file["adjustments"]["exposure"], 0.25);
    assert_eq!(file["adjustments"]["contrast"], 20);
    assert_eq!(file["rating"], 4);
}

/// In a library's folder but its edits not taken over yet, and a virtual
/// copy, whose own file decides: as outside a library.
#[test]
fn library_photos_whose_file_decides_are_refused_too() {
    use rawtonic_catalog::{Library, Mode};
    let temp = tempfile::tempdir().unwrap();
    let lib = Library::create(temp.path(), "Not taken over", Mode::Session).unwrap();
    let capture = temp.path().join("Capture");
    // Not registered.
    let (new, new_sidecar) = edited_photo(&capture, "new.jpg");
    // Registered while it had no edits.
    let bare = capture.join("bare.jpg");
    fs::write(&bare, b"another original").unwrap();
    lib.add_asset(&bare).unwrap();
    let (bare, bare_sidecar) = edited_photo(&capture, "bare.jpg");
    // A virtual copy.
    let copy = format!("{new}?vc=c0ffee");
    let (_, copy_sidecar) = parse_virtual_path(&copy);
    for (path, sidecar) in [
        (new, new_sidecar),
        (bare, bare_sidecar),
        (copy, copy_sidecar),
    ] {
        fs::write(&sidecar, &SAVED[..60]).unwrap();
        let (changes, edits) = edit_sidecars_recorded(std::slice::from_ref(&path), None, exposure);
        assert_eq!(edits.failures.len(), 1, "{path}: {edits:?}");
        assert!(changes.is_empty());
        assert!(write_editor_save(&path, json!({"exposure": 0.25}), None).is_err());
        assert_eq!(
            fs::read(&sidecar).unwrap(),
            &SAVED.as_bytes()[..60],
            "{path}"
        );
    }
}

/// No file is no edits, as before.
#[test]
fn a_photo_without_saved_edits_is_edited_as_before() {
    let temp = tempfile::tempdir().unwrap();
    let (path, sidecar) = edited_photo(temp.path(), "a.jpg");
    fs::remove_file(&sidecar).unwrap();
    write_editor_save(&path, json!({"exposure": 0.25}), None).unwrap();
    let saved = crate::exif_processing::load_sidecar(&sidecar);
    assert_eq!(saved.adjustments["exposure"], 0.25);
}

/// Develop saves the whole recipe it shows: opening must not pass "cannot be
/// read" off as "no edits" (the webview then saves nothing over them,
/// src/utils/unreadableEdits.ts).
#[test]
fn opening_says_that_edits_cannot_be_read() {
    refused(|path, sidecar| readable_metadata(Path::new(path), sidecar, false).map(|_| ()));
    let temp = tempfile::tempdir().unwrap();
    let (path, sidecar) = edited_photo(temp.path(), "a.jpg");
    let open = |path: &str, sidecar: &Path| readable_metadata(Path::new(path), sidecar, false);
    assert_eq!(open(&path, &sidecar).unwrap().adjustments["exposure"], 1.5);
    fs::remove_file(&sidecar).unwrap();
    assert!(open(&path, &sidecar).unwrap().adjustments.is_null());
    // The drive is gone, and the folder with it.
    let gone = temp.path().join("gone/a.jpg");
    let (_, sidecar) = parse_virtual_path(&gone.to_string_lossy());
    let error = open(&gone.to_string_lossy(), &sidecar).unwrap_err();
    assert!(error.contains("saved edits cannot be read"), "{error}");
}

/// A photo of a library opens and is edited while its drive is away.
#[test]
fn an_offline_library_photo_still_opens() {
    use rawtonic_catalog::{Library, Mode};
    let temp = tempfile::tempdir().unwrap();
    let _lib = Library::create(temp.path(), "Offline", Mode::Session).unwrap();
    let folder = temp.path().join("Capture/day");
    fs::create_dir(&folder).unwrap();
    let source = folder.join("a.jpg");
    fs::write(&source, b"synthetic original").unwrap();
    let (_, sidecar) = parse_virtual_path(&source.to_string_lossy());
    crate::session_bridge::write_editor_sidecar(&sidecar, SAVED).unwrap();
    fs::remove_dir_all(&folder).unwrap();
    let metadata = readable_metadata(&source, &sidecar, false).unwrap();
    assert_eq!(metadata.adjustments["exposure"], 1.5);
}

fn paste(path: &str, source: &Path, sidecar: &Path) -> Result<ImageMetadata, String> {
    let from = PasteFrom {
        source: "from.jpg".into(),
        replace_layers: false,
        new_edit: None,
        as_chosen: true,
    };
    pasted_metadata(
        path,
        source,
        sidecar,
        &json!({"exposure": 0.25}),
        Some(&from),
        None,
        None,
        None,
    )
}

#[test]
#[ignore = "local timing of the recorded paste, without thumbnail generation"]
fn time_sidecar_paste() {
    let temp = tempfile::tempdir().unwrap();
    let paths: Vec<_> = (0..1000)
        .map(|i| edited_photo(temp.path(), &format!("{i}.jpg")).0)
        .collect();
    let start = std::time::Instant::now();
    let (changes, edits) = edit_sidecars_recorded(&paths, None, paste);
    eprintln!("1000 pastes: {:?}", start.elapsed());
    assert!(edits.failures.is_empty(), "{:?}", edits.failures.first());
    assert_eq!(changes.len(), 1000);
    assert!(changes.iter().all(|c| c.after["exposure"] == 0.25));
}

#[test]
fn synced_edits_are_not_replaced() {
    // A sync client restores a valid file after the read, either to an
    // empty slot or over a different recipe of exactly the same size.
    let mut overwritten = Vec::new();
    for missing in [true, false] {
        for operation in [
            "develop",
            "paste/sync",
            "rating",
            "label",
            "reset",
            "undo",
            "redo",
            "retry",
        ] {
            let temp = tempfile::tempdir().unwrap();
            let (path, sidecar) = edited_photo(temp.path(), "sync.jpg");
            if missing {
                fs::remove_file(&sidecar).unwrap();
            } else {
                fs::write(&sidecar, SAVED.replace("1.5", "0.5")).unwrap();
            }
            crate::session_bridge::BEFORE_SIDECAR_WRITE
                .lock()
                .unwrap()
                .push((sidecar.clone(), SAVED));
            let result = match operation {
                "develop" | "retry" => {
                    write_editor_save(&path, json!({"exposure":0.25}), None).map(|_| ())
                }
                "rating" | "label" => write_culling_sidecar(
                    CullingWrite {
                        path,
                        value: if operation == "rating" {
                            CullingValue::Rating(2)
                        } else {
                            CullingValue::Color(Some("red".into()))
                        },
                        asset_id: None,
                        directory: None,
                    },
                    None,
                )
                .map(|_| ()),
                _ => {
                    let (changes, edits) =
                        edit_sidecars_recorded(&[path], None, |path, source, sidecar| {
                            if operation == "paste/sync" {
                                return paste(path, source, sidecar);
                            }
                            let mut meta = crate::exif_processing::load_sidecar(sidecar);
                            meta.adjustments = match operation {
                                "reset" => reset_recipe(&meta.adjustments, true),
                                "undo" => Value::Null,
                                _ => json!({"exposure":0.25}),
                            };
                            Ok(meta)
                        });
                    assert_eq!(changes.is_empty(), !edits.failures.is_empty());
                    only_failure(edits)
                }
            };
            if fs::read_to_string(&sidecar).unwrap() != SAVED
                || !result.is_err_and(|e| e.contains("sync.jpg.rrdata") && e.contains("Reload"))
            {
                overwritten.push((missing, operation));
            }
        }
    }
    assert!(overwritten.is_empty(), "{overwritten:?}");
}

#[test]
fn only_damaged_files_offer_start_over() {
    for damage in DAMAGES {
        let temp = tempfile::tempdir().unwrap();
        let (path, sidecar) = edited_photo(temp.path(), "a.jpg");
        damage.apply(&sidecar);
        let error = readable_metadata(Path::new(&path), &sidecar, false).unwrap_err();
        assert_eq!(
            error.contains("damaged edit file"),
            matches!(damage, Damage::Empty | Damage::NotText | Damage::CutOff),
            "{damage:?}: {error}"
        );
    }
}

#[test]
fn develop_does_not_save_a_recipe_shown_while_the_file_was_missing() {
    let temp = tempfile::tempdir().unwrap();
    let (path, sidecar) = edited_photo(temp.path(), "develop.jpg");
    fs::remove_file(&sidecar).unwrap();
    let shown = readable_metadata(Path::new(&path), &sidecar, false).unwrap();
    assert!(shown.adjustments.is_null());
    fs::write(&sidecar, SAVED).unwrap();
    let result = write_editor_save_from(
        &path,
        json!({"exposure":0.25}),
        None,
        Some(&recipe_revision(&shown.adjustments)),
    );
    assert_eq!(fs::read_to_string(&sidecar).unwrap(), SAVED);
    assert!(result.is_err());
}

#[test]
fn a_sync_cannot_replace_the_basis_of_a_first_library_save_or_a_copy() {
    use rawtonic_catalog::{Library, Mode};
    let temp = tempfile::tempdir().unwrap();
    let _lib = Library::create(temp.path(), "Sync", Mode::Session).unwrap();
    let (path, sidecar) = edited_photo(&temp.path().join("Capture"), "library.jpg");
    fs::remove_file(&sidecar).unwrap();
    for path in [format!("{path}?vc=abc123"), path] {
        let (_, sidecar) = parse_virtual_path(&path);
        crate::session_bridge::BEFORE_SIDECAR_WRITE
            .lock()
            .unwrap()
            .push((sidecar.clone(), SAVED));
        let (changes, edits) = edit_sidecars_recorded(&[path], None, exposure);
        assert_eq!(fs::read_to_string(&sidecar).unwrap(), SAVED);
        assert!(changes.is_empty());
        assert_eq!(edits.failures.len(), 1);
        assert_eq!(
            crate::exif_processing::load_sidecar(&sidecar).adjustments["exposure"],
            1.5
        );
    }
}

#[test]
fn start_over_keeps_the_damage_and_any_existing_backup() {
    let temp = tempfile::tempdir().unwrap();
    let (path, sidecar) = edited_photo(temp.path(), "start.jpg");
    Damage::CutOff.apply(&sidecar);
    let broken = fs::read(&sidecar).unwrap();
    let digest = rawtonic_fs::sha256_hex(&broken);
    let backup = sidecar.with_added_extension("damaged");
    fs::write(&backup, b"previous file").unwrap();
    let name = keep_damaged_file(&path, &digest).unwrap();
    assert_eq!(name, "start.jpg.rrdata.damaged.1");
    assert_eq!(fs::read(temp.path().join(name)).unwrap(), broken);
    assert_eq!(fs::read(backup).unwrap(), b"previous file");
    assert!(!sidecar.exists());
    assert!(
        readable_metadata(Path::new(&path), &sidecar, false)
            .unwrap()
            .adjustments
            .is_null()
    );
    write_editor_save(&path, json!({"exposure":0.25}), None).unwrap();
    assert_eq!(
        crate::exif_processing::load_sidecar(&sidecar).adjustments["exposure"],
        0.25
    );
}

#[test]
fn start_over_refuses_a_file_that_changed_since_the_notice() {
    let temp = tempfile::tempdir().unwrap();
    let (path, sidecar) = edited_photo(temp.path(), "start.jpg");
    let digest = rawtonic_fs::sha256_hex(b"cut off");
    for current in [SAVED, "different damage"] {
        fs::write(&sidecar, current).unwrap();
        assert!(keep_damaged_file(&path, &digest).is_err());
        assert_eq!(fs::read_to_string(&sidecar).unwrap(), current);
        assert!(!sidecar.with_added_extension("damaged").exists());
    }
    fs::remove_file(&sidecar).unwrap();
    assert!(keep_damaged_file(&path, &digest).is_err());
}

#[test]
fn two_views_keep_independent_fields_and_refuse_only_the_stale_recipe() {
    let temp = tempfile::tempdir().unwrap();
    let (path, sidecar) = edited_photo(temp.path(), "open.jpg");
    let old = recipe_revision(
        &readable_metadata(Path::new(&path), &sidecar, false)
            .unwrap()
            .adjustments,
    );
    write_culling_sidecar(
        CullingWrite {
            path: path.clone(),
            value: CullingValue::Rating(3),
            asset_id: None,
            directory: None,
        },
        None,
    )
    .unwrap();
    let save = |revision: &str, exposure: f64| {
        write_editor_save_from(
            &path,
            json!({"exposure":exposure, "contrast":20}),
            None,
            Some(revision),
        )
    };
    let (_, first) = save(&old, 0.25).unwrap();
    let (_, second) = save(first.recipe_revision.as_deref().unwrap(), 0.1).unwrap();
    assert!(save(&old, 0.75).is_err());
    let now = readable_metadata(Path::new(&path), &sidecar, false).unwrap();
    assert_eq!(now.rating, 3);
    assert_eq!(now.adjustments["exposure"], 0.1);
    assert_eq!(
        Some(recipe_revision(&now.adjustments)),
        second.recipe_revision
    );
    save(&recipe_revision(&now.adjustments), 0.75).unwrap();
}

#[cfg(unix)]
#[test]
fn a_rename_failure_keeps_the_damaged_file_in_place() {
    let temp = tempfile::tempdir().unwrap();
    let (path, sidecar) = edited_photo(temp.path(), "readonly.jpg");
    Damage::CutOff.apply(&sidecar);
    let broken = fs::read(&sidecar).unwrap();
    permit(temp.path(), 0o555);
    let result = keep_damaged_file(&path, &rawtonic_fs::sha256_hex(&broken));
    permit(temp.path(), 0o755);
    assert!(result.is_err());
    assert_eq!(fs::read(&sidecar).unwrap(), broken);
    assert!(!sidecar.with_added_extension("damaged").exists());
}

#[test]
fn two_selection_writes_keep_the_open_and_intermediate_revisions_valid() {
    let temp = tempfile::tempdir().unwrap();
    let (_, sidecar) = edited_photo(temp.path(), "selections.jpg");
    let before = recipe_revision(&json!({"exposure":1}));
    let first = json!({"exposure":1,"masks":[{"bitmap":"one"}]});
    let second = json!({"exposure":1,"masks":[{"bitmap":"two"}]});
    selection_written(&sidecar, before.clone(), &first);
    selection_written(&sidecar, recipe_revision(&first), &second);
    check_recipe(&sidecar, &second, Some(&before)).unwrap();
    check_recipe(&sidecar, &second, Some(&recipe_revision(&first))).unwrap();
    assert!(check_recipe(&sidecar, &json!({"exposure":2}), Some(&before)).is_err());
}

#[test]
fn consecutive_library_saves_use_the_committed_extensions() {
    use rawtonic_catalog::{Library, Mode};
    let temp = tempfile::tempdir().unwrap();
    let _lib = Library::create(temp.path(), "Edits", Mode::Session).unwrap();
    let (path, sidecar) = edited_photo(&temp.path().join("Capture"), "library.jpg");
    crate::session_bridge::write_editor_sidecar(&sidecar, SAVED).unwrap();
    let opened = crate::exif_processing::load_sidecar(&sidecar);
    let mut disk: Value = serde_json::from_str(SAVED).unwrap();
    disk["adjustments"]["externalKey"] = json!({"field": 3});
    fs::write(&sidecar, disk.to_string()).unwrap();
    let mut revision = recipe_revision(&opened.adjustments);
    for exposure in [0.25, 0.75] {
        let (_, receipt) =
            write_editor_save_from(&path, json!({"exposure":exposure}), None, Some(&revision))
                .unwrap();
        let actual = crate::exif_processing::load_sidecar(&sidecar);
        assert_eq!(
            actual.adjustments["externalKey"],
            disk["adjustments"]["externalKey"]
        );
        assert_eq!(actual.adjustments["exposure"], exposure);
        revision = receipt.recipe_revision.unwrap();
        assert_eq!(revision, recipe_revision(&actual.adjustments));
    }
}

#[test]
fn undo_checks_camera_tiff_before_frame_migration() {
    use rawtonic_engine::recipe_frame::{TiffFrames, pretend_frames};
    let temp = tempfile::tempdir().unwrap();
    let (path, sidecar) = edited_photo(temp.path(), "camera.tiff");
    pretend_frames(
        Path::new(&path),
        TiffFrames {
            thumbnail: (500, 400),
            full: (5000, 4000),
        },
    );
    let original = crate::exif_processing::load_sidecar(&sidecar).adjustments;
    let revision = recipe_revision(&original);
    let changes = undo_exposure(&path, revision);
    assert_ne!(changes[0].before, original);
}

fn undo_exposure(path: &str, revision: String) -> Vec<RecipeChange> {
    let (changes, edits) = replace_sidecars(
        &[path.to_string()],
        None,
        vec![RecipeReplacement {
            path: path.to_string(),
            adjustments: json!({"exposure":-0.25}),
            recipe_revision: Some(revision),
        }],
    );
    assert!(edits.failures.is_empty(), "{edits:?}");
    assert_eq!(changes.len(), 1);
    changes
}

#[test]
fn metadata_writes_keep_undo_and_the_next_develop_save_valid() {
    for kind in ["tags", "exif", "xmp", "snapshot", "copy"] {
        let temp = tempfile::tempdir().unwrap();
        let (path, sidecar) = edited_photo(temp.path(), "metadata.jpg");
        let opened = crate::exif_processing::load_sidecar(&sidecar);
        let revision = recipe_revision(&opened.adjustments);
        match kind {
            "tags" => crate::tagging::store_ai_tags(&sidecar, vec!["beach".into()]).unwrap(),
            "exif" => crate::file_management::update_exif_of(
                &path,
                &HashMap::from([("Artist".into(), "Test".into())]),
            )
            .unwrap(),
            "xmp" => {
                let xmp = rawtonic_metadata::sidecar_path(Path::new(&path)).unwrap();
                fs::write(xmp, r#"<x xmp:Rating="3"/>"#).unwrap();
                load_sidecar_with_xmp(Path::new(&path), &sidecar, true);
            }
            "snapshot" => {
                tauri::async_runtime::block_on(crate::snapshots::snapshot_create(
                    path.clone(),
                    "one".into(),
                    opened.adjustments.clone(),
                ))
                .unwrap();
            }
            "copy" => {
                let copy = format!("{path}?vc=abc123");
                let bytes = crate::file_management::operations::new_copy_state(&sidecar).unwrap();
                crate::session_bridge::write_editor_sidecar_from(
                    &parse_virtual_path(&copy).1,
                    bytes,
                    &SidecarBase::File(None),
                )
                .unwrap();
                undo_exposure(&copy, revision.clone());
                save_after_open(&copy);
            }
            _ => unreachable!(),
        }
        undo_exposure(&path, revision);
        save_after_open(&path);
    }
}

fn save_after_open(path: &str) {
    let (source, sidecar) = parse_virtual_path(path);
    let metadata = readable_metadata(&source, &sidecar, false).unwrap();
    assert_eq!(metadata.adjustments["exposure"], -0.25);
    write_editor_save_from(
        path,
        json!({"exposure":0.5}),
        None,
        Some(&recipe_revision(&metadata.adjustments)),
    )
    .unwrap();
    assert_eq!(
        crate::exif_processing::load_sidecar(&sidecar).adjustments["exposure"],
        0.5
    );
}
