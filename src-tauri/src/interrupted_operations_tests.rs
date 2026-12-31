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
    let mut record = CopyRecord::new(Some(&records), &dest, 2);
    for (name, last) in [("a.jpg", false), ("a.jpg.rrdata", true)] {
        record.copying(&dest.join(name), &dest.join(".rawtonic-tmp-x-1"), last);
        fs::write(dest.join(name), b"a").unwrap();
        record.copied();
    }
    let temp = dest.join(".rawtonic-tmp-b.jpg-Ab12");
    record.copying(&dest.join("b.jpg"), &temp, true);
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
    record.copying(&dir.path().join("a.jpg"), &dir.path().join("t"), true);
    assert_eq!(records_in(&records).len(), 1);
    drop(record);
    assert!(records_in(&records).is_empty());
}
