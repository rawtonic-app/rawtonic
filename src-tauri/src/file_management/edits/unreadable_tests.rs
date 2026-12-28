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
