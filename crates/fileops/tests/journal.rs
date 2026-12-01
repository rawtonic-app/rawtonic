use rawtonic_fileops::{Journal, State, Step, SystemTrash, Target};
use rawtonic_fs::Canonical;
use rawtonic_fs::rename_no_clobber;
use std::{
    cell::Cell,
    fs,
    path::{Path, PathBuf},
};

/// A system Trash stand-in: a folder with numbered items.
struct FolderTrash {
    dir: PathBuf,
    next: Cell<u32>,
    fail_after: Option<u32>,
}

impl FolderTrash {
    fn new(dir: &Path) -> Self {
        fs::create_dir_all(dir).unwrap();
        Self {
            dir: dir.to_path_buf(),
            next: Cell::new(0),
            fail_after: None,
        }
    }
}

impl SystemTrash for FolderTrash {
    fn trash(&self, path: &Path) -> anyhow::Result<String> {
        let n = self.next.get();
        if self.fail_after.is_some_and(|limit| n >= limit) {
            anyhow::bail!("Trash refused");
        }
        self.next.set(n + 1);
        let item = self.dir.join(n.to_string());
        rename_no_clobber(path, &item)?;
        Ok(item.to_string_lossy().into_owned())
    }
    fn restore(&self, item: &str, original: &Path) -> anyhow::Result<()> {
        Ok(rename_no_clobber(Path::new(item), original).map(drop)?)
    }
    fn contains(&self, item: &str) -> bool {
        Path::new(item).exists()
    }
}

fn setup() -> (tempfile::TempDir, PathBuf, Journal) {
    let dir = tempfile::tempdir().unwrap();
    // Canonical, so that /var and /private/var do not differ on macOS.
    let root = dir.path().canonical().unwrap();
    let journal = Journal::open(&root.join("journal/file-operations.sqlite")).unwrap();
    (dir, root, journal)
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

#[test]
fn rename_with_sidecars_and_undo_restore_names_and_bytes() {
    let (_tmp, root, journal) = setup();
    let trash = FolderTrash::new(&root.join("system-trash"));
    write(&root.join("a.RAF"), "raw");
    write(&root.join("a.RAF.rrdata"), "edit");
    write(&root.join("a.xmp"), "xmp");
    let op = journal
        .execute(
            "rename",
            "Rename 1 photo",
            vec![
                Step::rename(root.join("a.RAF"), root.join("b.RAF")),
                Step::rename(root.join("a.RAF.rrdata"), root.join("b.RAF.rrdata")),
                Step::rename(root.join("a.xmp"), root.join("b.xmp")),
            ],
            &trash,
        )
        .unwrap();
    assert_eq!(op.state, State::Done);
    assert!(!op.synced);
    assert_eq!(fs::read_to_string(root.join("b.RAF")).unwrap(), "raw");
    assert!(!root.join("a.RAF").exists());
    assert_eq!(journal.last_undoable().unwrap().unwrap().id, op.id);

    let undone = journal.undo(&op.id, &trash).unwrap();
    assert_eq!(undone.state, State::Undone);
    assert_eq!(fs::read_to_string(root.join("a.RAF")).unwrap(), "raw");
    assert_eq!(
        fs::read_to_string(root.join("a.RAF.rrdata")).unwrap(),
        "edit"
    );
    assert_eq!(fs::read_to_string(root.join("a.xmp")).unwrap(), "xmp");
    assert!(!root.join("b.RAF").exists());
    assert!(journal.last_undoable().unwrap().is_none());
    // Undoing twice is refused.
    assert!(journal.undo(&op.id, &trash).is_err());
}

#[test]
fn an_existing_target_refuses_the_whole_plan() {
    let (_tmp, root, journal) = setup();
    write(&root.join("a.RAF"), "a");
    write(&root.join("c.RAF"), "c");
    write(&root.join("b.RAF"), "b");
    let error = journal
        .execute(
            "rename",
            "Rename",
            vec![
                Step::rename(root.join("a.RAF"), root.join("x.RAF")),
                Step::rename(root.join("c.RAF"), root.join("b.RAF")),
            ],
            &rawtonic_fileops::NoSystemTrash,
        )
        .unwrap_err();
    assert!(format!("{error:#}").contains("already exists"), "{error:#}");
    assert_eq!(fs::read_to_string(root.join("a.RAF")).unwrap(), "a");
    assert_eq!(fs::read_to_string(root.join("b.RAF")).unwrap(), "b");
    assert!(!root.join("x.RAF").exists());
    // Refused before journaling.
    assert!(journal.history(10).unwrap().is_empty());
}

#[test]
fn chains_swaps_and_duplicate_targets_are_refused() {
    let (_tmp, root, journal) = setup();
    write(&root.join("a"), "a");
    write(&root.join("b"), "b");
    let none = &rawtonic_fileops::NoSystemTrash;
    // Swap: each target is the other's source.
    assert!(
        journal
            .execute(
                "rename",
                "Swap",
                vec![
                    Step::rename(root.join("a"), root.join("b")),
                    Step::rename(root.join("b"), root.join("a")),
                ],
                none,
            )
            .is_err()
    );
    // Two files onto one name.
    assert!(
        journal
            .execute(
                "rename",
                "Same name",
                vec![
                    Step::rename(root.join("a"), root.join("c")),
                    Step::rename(root.join("b"), root.join("c")),
                ],
                none,
            )
            .is_err()
    );
    // A folder into itself.
    fs::create_dir(root.join("dir")).unwrap();
    assert!(
        journal
            .execute(
                "move",
                "Into itself",
                vec![Step::rename(root.join("dir"), root.join("dir/inner"))],
                none,
            )
            .is_err()
    );
    assert_eq!(fs::read_to_string(root.join("a")).unwrap(), "a");
    assert_eq!(fs::read_to_string(root.join("b")).unwrap(), "b");
    assert!(!root.join("c").exists());
}

#[test]
fn a_failing_step_rolls_back_the_applied_ones() {
    let (_tmp, root, journal) = setup();
    let mut trash = FolderTrash::new(&root.join("system-trash"));
    trash.fail_after = Some(1);
    write(&root.join("a.RAF"), "a");
    write(&root.join("b.RAF"), "b");
    write(&root.join("c.RAF"), "c");
    let error = journal
        .execute(
            "trash",
            "Trash 3 photos",
            vec![
                Step::rename(root.join("a.RAF"), root.join("Trash/a.RAF")),
                Step::system_trash(root.join("b.RAF")),
                Step::system_trash(root.join("c.RAF")),
            ],
            &trash,
        )
        .unwrap_err();
    assert!(format!("{error:#}").contains("Trash refused"), "{error:#}");
    for name in ["a.RAF", "b.RAF", "c.RAF"] {
        assert!(root.join(name).is_file(), "{name} was not put back");
    }
    // The created Trash folder is gone again, the trash stand-in is empty.
    assert!(!root.join("Trash").exists());
    assert_eq!(fs::read_dir(root.join("system-trash")).unwrap().count(), 0);
    let history = journal.history(1).unwrap();
    assert_eq!(history[0].state, State::RolledBack);
    assert!(
        history[0]
            .note
            .as_deref()
            .unwrap()
            .contains("Trash refused")
    );
}

#[test]
fn system_trash_round_trip_records_the_item() {
    let (_tmp, root, journal) = setup();
    let trash = FolderTrash::new(&root.join("system-trash"));
    write(&root.join("a.RAF"), "a");
    let op = journal
        .execute(
            "trash",
            "Trash",
            vec![Step::system_trash(root.join("a.RAF"))],
            &trash,
        )
        .unwrap();
    let Target::SystemTrash { item: Some(item) } = &op.steps[0].to else {
        panic!("item not recorded: {:?}", op.steps[0]);
    };
    assert!(Path::new(item).is_file());
    assert_eq!(op.trashed(), vec![root.join("a.RAF")]);
    journal.undo(&op.id, &trash).unwrap();
    assert_eq!(fs::read_to_string(root.join("a.RAF")).unwrap(), "a");
}

/// WQA7b (Trash on an exFAT volume): Windows recycled the file, then the
/// adapter's check of the recycled entry failed. The app said "Nothing was
/// changed" while the photo's file was gone. The message must name what
/// happened and where to find it.
#[test]
fn a_trash_that_takes_the_file_but_reports_a_failure_never_says_nothing_changed() {
    struct UnconfirmedTrash(FolderTrash);
    impl SystemTrash for UnconfirmedTrash {
        fn trash(&self, path: &Path) -> anyhow::Result<String> {
            let item = self.0.trash(path)?;
            anyhow::bail!("Recycled into {item}, but its identity was not proven")
        }
        fn restore(&self, item: &str, original: &Path) -> anyhow::Result<()> {
            self.0.restore(item, original)
        }
        fn contains(&self, item: &str) -> bool {
            self.0.contains(item)
        }
    }
    let (_tmp, root, journal) = setup();
    let trash = UnconfirmedTrash(FolderTrash::new(&root.join("system-trash")));
    write(&root.join("a.SRW"), "a");
    let error = journal
        .execute(
            "trash",
            "Trash",
            vec![Step::system_trash(root.join("a.SRW"))],
            &trash,
        )
        .unwrap_err();
    let error = format!("{error:#}");
    assert!(!error.contains("Nothing was changed"), "{error}");
    assert!(error.starts_with("Not everything was put back"), "{error}");
    assert!(error.contains("a.SRW went to the Trash"), "{error}");
    assert!(
        error.contains("system-trash"),
        "names where it went: {error}"
    );
    assert!(error.contains("put it back from there"), "{error}");
    // The file is untouched in the Trash.
    assert_eq!(
        fs::read_to_string(root.join("system-trash").join("0")).unwrap(),
        "a"
    );

    // A refusal that left the file in place still changes nothing.
    let refusing = FolderTrash {
        fail_after: Some(0),
        ..FolderTrash::new(&root.join("other-trash"))
    };
    write(&root.join("b.SRW"), "b");
    let error = journal
        .execute(
            "trash",
            "Trash",
            vec![Step::system_trash(root.join("b.SRW"))],
            &refusing,
        )
        .unwrap_err();
    let error = format!("{error:#}");
    assert!(error.starts_with("Nothing was changed"), "{error}");
    assert_eq!(fs::read_to_string(root.join("b.SRW")).unwrap(), "b");

    // Redo of a Trash whose Trash takes the file but reports a failure.
    struct SecondUnconfirmed(FolderTrash);
    impl SystemTrash for SecondUnconfirmed {
        fn trash(&self, path: &Path) -> anyhow::Result<String> {
            let first = self.0.next.get() == 0;
            let item = self.0.trash(path)?;
            anyhow::ensure!(
                first,
                "Recycled into {item}, but its identity was not proven"
            );
            Ok(item)
        }
        fn restore(&self, item: &str, original: &Path) -> anyhow::Result<()> {
            self.0.restore(item, original)
        }
        fn contains(&self, item: &str) -> bool {
            self.0.contains(item)
        }
    }
    let trash = SecondUnconfirmed(FolderTrash::new(&root.join("redo-trash")));
    write(&root.join("c.SRW"), "c");
    let op = journal
        .execute(
            "trash",
            "Trash",
            vec![Step::system_trash(root.join("c.SRW"))],
            &trash,
        )
        .unwrap();
    journal.undo(&op.id, &trash).unwrap();
    let error = format!("{:#}", journal.redo(&op.id, &trash).unwrap_err());
    assert!(!error.contains("Nothing was redone"), "{error}");
    assert!(error.starts_with("Not everything was put back"), "{error}");
    assert!(error.contains("c.SRW went to the Trash"), "{error}");
    assert_eq!(
        fs::read_to_string(root.join("redo-trash").join("1")).unwrap(),
        "c"
    );
}

#[test]
fn undo_is_refused_when_something_moved_on_and_changes_nothing() {
    let (_tmp, root, journal) = setup();
    let trash = FolderTrash::new(&root.join("system-trash"));
    write(&root.join("a"), "a");
    write(&root.join("b"), "b");
    let op = journal
        .execute(
            "move",
            "Move",
            vec![
                Step::rename(root.join("a"), root.join("sub/a")),
                Step::rename(root.join("b"), root.join("sub/b")),
            ],
            &trash,
        )
        .unwrap();
    // Someone created a new "a" where the original was.
    write(&root.join("a"), "new");
    let error = journal.undo(&op.id, &trash).unwrap_err();
    assert!(format!("{error:#}").contains("exists again"), "{error:#}");
    assert_eq!(fs::read_to_string(root.join("a")).unwrap(), "new");
    assert_eq!(fs::read_to_string(root.join("sub/a")).unwrap(), "a");
    assert_eq!(fs::read_to_string(root.join("sub/b")).unwrap(), "b");
    assert_eq!(journal.operation(&op.id).unwrap().state, State::Done);

    // A moved-away target refuses too.
    fs::remove_file(root.join("a")).unwrap();
    fs::rename(root.join("sub/b"), root.join("elsewhere")).unwrap();
    assert!(journal.undo(&op.id, &trash).is_err());
    assert_eq!(fs::read_to_string(root.join("sub/a")).unwrap(), "a");
}

#[test]
fn undo_removes_folders_the_operation_created_when_empty() {
    let (_tmp, root, journal) = setup();
    let none = &rawtonic_fileops::NoSystemTrash;
    write(&root.join("a"), "a");
    let op = journal
        .execute(
            "trash",
            "Trash",
            vec![Step::rename(root.join("a"), root.join("Trash/Capture/a"))],
            none,
        )
        .unwrap();
    assert_eq!(
        op.created_dirs,
        vec![root.join("Trash"), root.join("Trash/Capture")]
    );
    journal.undo(&op.id, none).unwrap();
    assert!(!root.join("Trash").exists());
    assert!(root.join("a").is_file());
}

#[test]
fn folders_rename_and_undo() {
    let (_tmp, root, journal) = setup();
    let none = &rawtonic_fileops::NoSystemTrash;
    write(&root.join("Day 1/a.RAF"), "a");
    let op = journal
        .execute(
            "renameFolder",
            "Rename folder",
            vec![Step::rename(root.join("Day 1"), root.join("Day one"))],
            none,
        )
        .unwrap();
    assert!(root.join("Day one/a.RAF").is_file());
    journal.undo(&op.id, none).unwrap();
    assert!(root.join("Day 1/a.RAF").is_file());
    assert!(!root.join("Day one").exists());
}

#[test]
fn case_only_rename_works_on_case_insensitive_volumes() {
    let (_tmp, root, journal) = setup();
    let none = &rawtonic_fileops::NoSystemTrash;
    write(&root.join("dscf0001.raf"), "a");
    let op = journal
        .execute(
            "rename",
            "Rename",
            vec![Step::rename(
                root.join("dscf0001.raf"),
                root.join("DSCF0001.RAF"),
            )],
            none,
        )
        .unwrap();
    let names: Vec<_> = fs::read_dir(&root)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".raf") || n.ends_with(".RAF"))
        .collect();
    assert_eq!(names, vec!["DSCF0001.RAF".to_string()]);
    journal.undo(&op.id, none).unwrap();
    assert!(
        fs::read_dir(&root)
            .unwrap()
            .any(|e| e.unwrap().file_name() == "dscf0001.raf")
    );
}

#[test]
fn rename_no_clobber_never_replaces() {
    let (_tmp, root, _journal) = setup();
    write(&root.join("a"), "a");
    write(&root.join("b"), "b");
    let error = rename_no_clobber(&root.join("a"), &root.join("b")).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
    assert_eq!(fs::read_to_string(root.join("b")).unwrap(), "b");
    assert_eq!(fs::read_to_string(root.join("a")).unwrap(), "a");
}

#[test]
fn journal_survives_reopening_and_tracks_sync() {
    let (_tmp, root, journal) = setup();
    let none = &rawtonic_fileops::NoSystemTrash;
    write(&root.join("a"), "a");
    let op = journal
        .execute(
            "rename",
            "Rename",
            vec![Step::rename(root.join("a"), root.join("b"))],
            none,
        )
        .unwrap();
    drop(journal);
    let journal = Journal::open(&root.join("journal/file-operations.sqlite")).unwrap();
    // Not yet synced: recovery hands it back to the caller.
    let pending = journal.recover(none).unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].id, op.id);
    assert_eq!(pending[0].renames(), vec![(root.join("a"), root.join("b"))]);
    // Until a sync succeeds it stays pending for the next try, too.
    assert_eq!(journal.unsynced().unwrap().len(), 1);
    journal.mark_synced(&op.id).unwrap();
    assert!(journal.recover(none).unwrap().is_empty());
    assert!(journal.unsynced().unwrap().is_empty());
    // Undo makes it unsynced again.
    journal.undo(&op.id, none).unwrap();
    assert_eq!(journal.recover(none).unwrap().len(), 1);
    assert_eq!(journal.unsynced().unwrap()[0].state, State::Undone);
}

#[test]
fn folder_trash_recovery_finishes_restore_before_commit_and_partial_multi_file_undo() {
    use std::panic::{AssertUnwindSafe, catch_unwind};
    struct InterruptedRestore<'a> {
        trash: &'a FolderTrash,
        restored: Cell<usize>,
        crash_after: usize,
    }
    impl SystemTrash for InterruptedRestore<'_> {
        fn trash(&self, path: &Path) -> anyhow::Result<String> {
            self.trash.trash(path)
        }
        fn restore(&self, item: &str, original: &Path) -> anyhow::Result<()> {
            self.trash.restore(item, original)?;
            self.restored.set(self.restored.get() + 1);
            assert_ne!(
                self.restored.get(),
                self.crash_after,
                "simulated crash after restore"
            );
            Ok(())
        }
        fn contains(&self, item: &str) -> bool {
            self.trash.contains(item)
        }
    }
    for (count, crash_after) in [(1, 1), (2, 1), (2, 2)] {
        let (_temp, root, journal) = setup();
        let trash = FolderTrash::new(&root.join("system-trash"));
        let photos: Vec<_> = (0..count)
            .map(|n| root.join(format!("photo-{n}.raw")))
            .collect();
        for (n, photo) in photos.iter().enumerate() {
            write(photo, &format!("synthetic photo {n}"));
        }
        let operation = journal
            .execute(
                "trash",
                "Trash synthetic photos",
                photos.iter().map(Step::system_trash).collect(),
                &trash,
            )
            .unwrap();
        journal.mark_synced(&operation.id).unwrap();
        let interrupted = InterruptedRestore {
            trash: &trash,
            restored: Cell::new(0),
            crash_after,
        };
        assert!(
            catch_unwind(AssertUnwindSafe(
                || journal.undo(&operation.id, &interrupted)
            ))
            .is_err()
        );
        assert_eq!(
            journal.operation(&operation.id).unwrap().state,
            State::Undoing
        );
        drop(journal);
        let journal = Journal::open(&root.join("journal/file-operations.sqlite")).unwrap();
        let pending = journal.recover(&trash).unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].id, operation.id);
        assert_eq!(pending[0].state, State::Undone);
        for (n, photo) in photos.iter().enumerate() {
            assert_eq!(
                fs::read_to_string(photo).unwrap(),
                format!("synthetic photo {n}")
            );
        }
        assert_eq!(fs::read_dir(&trash.dir).unwrap().count(), 0);
        journal.mark_synced(&operation.id).unwrap();
        assert!(journal.recover(&trash).unwrap().is_empty());
    }
}

#[test]
fn a_legacy_trash_receipt_removed_after_a_crash_finishes_with_a_note() {
    let (_temp, root, journal) = setup();
    let trash = FolderTrash::new(&root.join("system-trash"));
    let source = root.join("synthetic-photo.raw");
    write(&source, "synthetic bytes");
    let operation = journal
        .execute(
            "trash",
            "Trash synthetic photo",
            vec![Step::system_trash(&source)],
            &trash,
        )
        .unwrap();
    journal.mark_synced(&operation.id).unwrap();
    drop(journal);
    let database = root.join("journal/file-operations.sqlite");
    let connection = rusqlite::Connection::open(&database).unwrap();
    connection
        .execute(
            "UPDATE operations SET state='undoing' WHERE id=?",
            [&operation.id],
        )
        .unwrap();
    drop(connection);
    let Target::SystemTrash { item: Some(item) } = &operation.steps[0].to else {
        panic!("Missing synthetic receipt")
    };
    // Simulate the user emptying only this fixture's synthetic Trash item.
    fs::remove_file(item).unwrap();
    let journal = Journal::open(&database).unwrap();
    let pending = journal.recover(&trash).unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].state, State::Undone);
    assert!(
        pending[0]
            .note
            .as_ref()
            .unwrap()
            .contains("no longer available")
    );
    assert!(!source.exists());
    journal.mark_synced(&operation.id).unwrap();
    assert!(journal.recover(&trash).unwrap().is_empty());
    assert_eq!(
        journal.operation(&operation.id).unwrap().state,
        State::Undone
    );
}

/// G40: a photo with two names (a hard link). Trashing one name, into a
/// library's Trash folder or the system Trash, moves only that name: the
/// other name keeps the photo and its bytes. Undo brings the name back as
/// the same file (still one photo with two names, not a copy), and redo
/// takes it again without touching the other name.
#[test]
fn trashing_one_name_of_a_hard_linked_photo_keeps_the_other_and_undo_restores_it() {
    let (_tmp, root, journal) = setup();
    let trash = FolderTrash::new(&root.join("system-trash"));
    let one = root.join("Job A/Capture/IMG_0001.CR3");
    let other = root.join("Job B/Selects/IMG_0001.CR3");
    write(&one, "raw bytes");
    fs::create_dir_all(other.parent().unwrap()).unwrap();
    fs::hard_link(&one, &other).unwrap();
    let library_trash = root.join("Job A/Trash/IMG_0001.CR3");
    for step in [Step::rename(&one, &library_trash), Step::system_trash(&one)] {
        let op = journal
            .execute("trash", "Delete 1 photo", vec![step], &trash)
            .unwrap();
        assert_eq!(op.state, State::Done);
        assert!(!one.exists());
        assert_eq!(fs::read_to_string(&other).unwrap(), "raw bytes");

        journal.undo(&op.id, &trash).unwrap();
        assert_eq!(fs::read_to_string(&one).unwrap(), "raw bytes");
        assert!(
            rawtonic_fileops::same_file(&one, &other),
            "restored as a copy"
        );
        assert!(!library_trash.exists());

        journal.redo(&op.id, &trash).unwrap();
        assert!(!one.exists());
        assert_eq!(fs::read_to_string(&other).unwrap(), "raw bytes");
        journal.undo(&op.id, &trash).unwrap();
        assert!(rawtonic_fileops::same_file(&one, &other));
    }
    // Nothing else was written to the other name's folder.
    let names: Vec<_> = fs::read_dir(other.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(names, ["IMG_0001.CR3"]);
}
