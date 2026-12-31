// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;
use rawtonic_fileops::Operation;

fn operation(kind: &str, state: State, steps: Vec<Step>, note: Option<&str>) -> Operation {
    Operation {
        id: "id".into(),
        kind: kind.into(),
        label: "label".into(),
        state,
        steps,
        created_dirs: Vec::new(),
        note: note.map(str::to_string),
        context: None,
        removed: Vec::new(),
        kept: Vec::new(),
        synced: true,
        created_at: String::new(),
    }
}

/// A move of `photos` photos from `root/A` to `root/B`, all copies there and
/// the originals of those from `trashed` on still there.
fn broken_move(root: &Path, photos: usize, trashed: usize) -> Vec<Step> {
    for folder in ["A", "B"] {
        fs::create_dir_all(root.join(folder)).unwrap();
    }
    (0..photos)
        .map(|i| {
            let name = format!("{i}.jpg");
            let mut step =
                Step::other_volume(root.join("A").join(&name), root.join("B").join(&name));
            fs::write(root.join("B").join(&name), b"x").unwrap();
            if i >= trashed {
                fs::write(root.join("A").join(&name), b"x").unwrap();
                if let Target::OtherVolume { copy, .. } = &mut step.to {
                    copy.kept = true;
                }
            }
            step
        })
        .collect()
}

#[test]
fn a_rolled_back_move_says_everything_is_where_it_was() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let steps = broken_move(root, 3, 0);
    let notice = notice(&Recovered {
        before: State::Applying,
        operation: operation("move", State::RolledBack, steps, None),
    });
    assert_eq!(
        (notice.what, notice.outcome),
        (What::Move, Outcome::Restored)
    );
    assert_eq!(notice.count, 3);
    assert_eq!(notice.name.as_deref(), Some("B"));
    assert_eq!(notice.folder, Some(text(&root.join("A"))));
}

#[test]
fn a_finished_move_says_where_the_photos_and_the_originals_are() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let steps = broken_move(root, 5, 3);
    let notice = notice(&Recovered {
        before: State::Finishing,
        operation: operation("move", State::Done, steps, Some("kept …")),
    });
    assert_eq!((notice.what, notice.outcome), (What::Move, Outcome::Moved));
    assert_eq!((notice.count, notice.left_photos), (5, 2));
    assert_eq!(notice.folder, Some(text(&root.join("B"))));
    assert_eq!(notice.left_folder, Some(text(&root.join("A"))));
    assert_eq!(notice.detail, None);
}

#[test]
fn what_could_not_be_put_back_is_said() {
    let notice = notice(&Recovered {
        before: State::Applying,
        operation: operation(
            "trash",
            State::RolledBack,
            vec![Step::system_trash("/p/a.jpg")],
            Some("Recovery: a.jpg may be in the system Trash"),
        ),
    });
    assert_eq!(
        (notice.what, notice.outcome),
        (What::Trash, Outcome::Problems)
    );
    assert!(notice.detail.unwrap().contains("system Trash"));
}

/// A paste of `a.jpg`, its sidecar and `b.jpg`, killed while the last one is
/// written: its record and temporary file stay.
fn broken_paste(root: &Path) -> (PathBuf, PathBuf) {
    let (records, dest) = (root.join("records"), root.join("dest"));
    fs::create_dir_all(&dest).unwrap();
    let source = root.join("source");
    fs::write(&source, b"a").unwrap();
    let mut record = CopyRecord::new(Some(&records), &dest, 2);
    for (name, photo, last) in [("a.jpg", true, false), ("a.jpg.rrdata", false, true)] {
        record.copying(
            &source,
            &dest.join(name),
            &dest.join(".rawtonic-tmp-x-1"),
            photo,
            last,
        );
        fs::write(dest.join(name), b"a").unwrap();
        record.copied();
    }
    let temp = dest.join(".rawtonic-tmp-b.jpg-Ab12");
    record.copying(&source, &dest.join("b.jpg"), &temp, true, true);
    fs::write(&temp, b"half").unwrap();
    std::mem::forget(record);
    (records, temp)
}

#[test]
fn a_broken_off_paste_is_said_once_and_only_its_own_temporary_file_goes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (records, temp) = broken_paste(root);
    let dest = root.join("dest");
    // Another computer's copy of the same photo, under the same pattern.
    let theirs = dest.join(".rawtonic-tmp-b.jpg-Zz99");
    fs::write(&theirs, b"theirs").unwrap();
    let found = records_in(&records);
    assert_eq!(found.len(), 1);
    let notice = broken_copy(&found[0]).unwrap();
    assert_eq!((notice.what, notice.outcome), (What::Copy, Outcome::Copied));
    assert_eq!((notice.done, notice.count), (1, 2));
    assert_eq!(notice.folder, Some(text(&dest)));
    assert!(!temp.exists());
    assert!(theirs.exists() && dest.join("a.jpg").exists());
    assert!(dest.join("a.jpg.rrdata").exists());
    assert!(records_in(&records).is_empty(), "never again");
}

#[test]
fn a_paste_killed_after_the_last_file_got_its_name_counts_it() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (records, temp) = broken_paste(root);
    fs::write(&temp, b"a").unwrap();
    fs::rename(&temp, root.join("dest/b.jpg")).unwrap();
    let notice = broken_copy(&records_in(&records)[0]).unwrap();
    assert_eq!(notice.done, 2);
    assert!(root.join("dest/b.jpg").exists(), "a finished copy stays");
}

#[test]
fn a_paste_that_ends_leaves_no_record() {
    let dir = tempfile::tempdir().unwrap();
    let records = dir.path().join("records");
    let mut record = CopyRecord::new(Some(&records), dir.path(), 1);
    record.copying(
        &dir.path().join("source"),
        &dir.path().join("a.jpg"),
        &dir.path().join("t"),
        true,
        true,
    );
    assert_eq!(records_in(&records).len(), 1);
    drop(record);
    assert!(records_in(&records).is_empty());
}

#[test]
fn a_file_someone_else_put_under_the_name_is_not_counted() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (records, temp) = broken_paste(root);
    fs::write(root.join("dest/b.jpg"), b"theirs").unwrap();
    for stale_gone in [false, true] {
        if stale_gone {
            let (records, temp) = broken_paste(&root.join("again"));
            fs::remove_file(temp).unwrap();
            fs::write(root.join("again/dest/b.jpg"), b"theirs").unwrap();
            assert_eq!(broken_copy(&records_in(&records)[0]).unwrap().done, 1);
        }
    }
    let notice = broken_copy(&records_in(&records)[0]).unwrap();
    assert_eq!(notice.done, 1);
    assert!(!temp.exists() && root.join("dest/b.jpg").exists());
}

#[test]
fn a_photo_copied_without_all_its_files_counts_and_is_said() {
    let dir = tempfile::tempdir().unwrap();
    let (records, dest) = (dir.path().join("records"), dir.path());
    let mut record = CopyRecord::new(Some(&records), dest, 1);
    let temp = dest.join(".rawtonic-tmp-a.jpg.rrdata-1");
    let source = dest.join("source");
    record.copying(
        &source,
        &dest.join("a.jpg"),
        &dest.join("gone"),
        true,
        false,
    );
    fs::write(dest.join("a.jpg"), b"a").unwrap();
    record.copied();
    record.copying(&source, &dest.join("a.jpg.rrdata"), &temp, false, true);
    fs::write(&temp, b"half").unwrap();
    std::mem::forget(record);
    let notice = broken_copy(&records_in(&records)[0]).unwrap();
    assert_eq!((notice.done, notice.incomplete), (1, true));
    assert_eq!(notice.show, Some(text(&dest.join("a.jpg"))));
}

#[test]
fn one_step_of_several_claims_only_that_step() {
    let rolled_back = |kind: &str, label: &str, step: Step| {
        let mut operation = operation(kind, State::RolledBack, vec![step], None);
        operation.label = label.into();
        notice(&Recovered {
            before: State::Applying,
            operation,
        })
    };
    let entry = rolled_back(
        "trash",
        "Empty Trash: a.jpg",
        Step::system_trash("/s/Trash/a.jpg"),
    );
    assert_eq!(
        (entry.what, entry.outcome, entry.name.as_deref()),
        (What::EmptyTrash, Outcome::StillInTrash, Some("a.jpg"))
    );
    let part = rolled_back(
        "move",
        "Move contents to B",
        Step::rename("/p/A/a.jpg", "/p/B/a.jpg"),
    );
    assert_eq!(
        (part.what, part.outcome),
        (What::MoveFiles, Outcome::PartRestored)
    );
}

#[test]
fn the_folder_is_shown_by_something_in_it() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let steps = broken_move(root, 2, 1);
    let notice = notice(&Recovered {
        before: State::Finishing,
        operation: operation("move", State::Done, steps, None),
    });
    assert_eq!(notice.show, Some(text(&root.join("B/0.jpg"))));
    assert_eq!(notice.left_show, Some(text(&root.join("A/1.jpg"))));
}

#[test]
fn photos_no_longer_where_the_move_put_them_are_not_claimed() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let steps = broken_move(root, 3, 3);
    fs::remove_file(root.join("B/1.jpg")).unwrap();
    let notice = notice(&Recovered {
        before: State::Finishing,
        operation: operation("move", State::Done, steps, None),
    });
    assert_eq!((notice.count, notice.missing), (3, 1));
}
