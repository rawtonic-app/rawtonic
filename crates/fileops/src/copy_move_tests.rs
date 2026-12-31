//! Moves to another volume (ADR 0016): copy, verify, publish, trash; undo
//! and redo; a simulated crash at every journal step.
//!
//! The target lives on a second file system: the folder named by
//! `RAWTONIC_TEST_OTHER_VOLUME` (e.g. an attached disk image on macOS:
//! APFS, FAT), else `/dev/shm` where it exists on another device than the
//! temporary folder (Linux, CI included; macOS has none); elsewhere both are on one volume
//! and the copy move is asked for explicitly (`Step::other_volume`), which
//! runs the same code.
use super::*;
use rawtonic_fs::Canonical;
use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};

mod attributes;
mod contents;
mod folders;
mod in_place;
mod reporting;

/// The system Trash for tests: a `.trash` folder beside the file's folder
/// (so on its volume). `refuse` plays a volume without a Trash; `on_trash`
/// runs before each trashing.
type TrashHook = Box<dyn FnMut(&Path)>;

struct FakeTrash {
    refuse: Cell<bool>,
    /// Moves the file, then fails (a Trash that cannot tell its item).
    lose_item: Cell<bool>,
    on_trash: RefCell<Option<TrashHook>>,
    dirs: RefCell<Vec<PathBuf>>,
}

impl FakeTrash {
    fn new() -> Self {
        Self {
            refuse: Cell::new(false),
            lose_item: Cell::new(false),
            on_trash: RefCell::new(None),
            dirs: RefCell::new(Vec::new()),
        }
    }
    fn items(&self) -> Vec<PathBuf> {
        let mut items: Vec<_> = self
            .dirs
            .borrow()
            .iter()
            .flat_map(|dir| World::names(dir).into_iter().map(|n| dir.join(n)))
            .collect();
        items.sort();
        items
    }
}

impl SystemTrash for FakeTrash {
    fn trash(&self, path: &Path) -> Result<String> {
        if let Some(hook) = self.on_trash.borrow_mut().as_mut() {
            hook(path);
        }
        ensure!(!self.refuse.get(), "this volume has no Trash");
        let dir = path.parent().unwrap().parent().unwrap().join(".trash");
        fs::create_dir_all(&dir)?;
        if !self.dirs.borrow().contains(&dir) {
            self.dirs.borrow_mut().push(dir.clone());
        }
        let item = dir.join(format!(
            "{}-{}",
            uuid::Uuid::new_v4(),
            path.file_name().unwrap().to_string_lossy()
        ));
        fs::rename(path, &item)?;
        ensure!(
            !self.lose_item.get(),
            "the trashed item was not found in the Trash"
        );
        Ok(item.to_string_lossy().into_owned())
    }
    fn restore(&self, item: &str, original: &Path) -> Result<()> {
        Ok(rename_no_clobber(Path::new(item), original).map(drop)?)
    }
    fn contains(&self, item: &str) -> bool {
        exists(Path::new(item))
    }
}

/// Makes a link at `link` (on the target volume): false, with SKIP printed,
/// where that volume cannot hold links (FAT, exFAT).
#[cfg(unix)]
fn symlink_or_skip(original: &Path, link: &Path) -> bool {
    match std::os::unix::fs::symlink(original, link) {
        Ok(()) => true,
        Err(e) if matches!(e.raw_os_error(), Some(libc::EPERM | libc::ENOTSUP)) => {
            eprintln!("SKIP: no links on the target volume ({e})");
            false
        }
        Err(e) => panic!("cannot make a link at {}: {e}", link.display()),
    }
}

/// Windows: symbolic links need Developer Mode or the symlink privilege;
/// without it (ERROR_PRIVILEGE_NOT_HELD) the test is skipped, as on FAT.
#[cfg(windows)]
fn symlink_or_skip(original: &Path, link: &Path) -> bool {
    use std::os::windows::fs::{symlink_dir, symlink_file};
    const ERROR_PRIVILEGE_NOT_HELD: i32 = 1314;
    let made = if original.is_dir() {
        symlink_dir(original, link)
    } else {
        symlink_file(original, link)
    };
    match made {
        Ok(()) => true,
        Err(e) if e.raw_os_error() == Some(ERROR_PRIVILEGE_NOT_HELD) => {
            eprintln!("SKIP: no right to make symbolic links ({e})");
            false
        }
        Err(e) => panic!("cannot make a link at {}: {e}", link.display()),
    }
}

/// A source folder, a target folder on another volume where possible, a
/// trash on the source volume and a journal.
struct World {
    _source_dir: tempfile::TempDir,
    _target_dir: tempfile::TempDir,
    source: PathBuf,
    target: PathBuf,
    journal_path: PathBuf,
    trash: FakeTrash,
    two_volumes: bool,
}

/// Bytes that differ per file and per position, longer than one copy block
/// for the photos (so a crash can come in the middle of a copy).
fn content(name: &str, len: usize) -> Vec<u8> {
    let seed = name
        .bytes()
        .fold(7u32, |h, b| h.wrapping_mul(31).wrapping_add(b as u32));
    (0..len)
        .map(|i| (seed.wrapping_add(i as u32).wrapping_mul(2_654_435_761) >> 24) as u8)
        .collect()
}

const FILES: [(&str, usize); 3] = [
    ("A.RAF", 2 * volume::BLOCK + 123),
    ("A.RAF.rrdata", 300),
    ("A.xmp", 50),
];

impl World {
    fn new() -> Self {
        let source_dir = tempfile::tempdir().unwrap();
        let named = std::env::var_os("RAWTONIC_TEST_OTHER_VOLUME").map(PathBuf::from);
        let shm = Path::new("/dev/shm");
        let target_dir = if let Some(other) = &named {
            assert!(
                !same_volume(source_dir.path(), &other.join("x")).unwrap(),
                "RAWTONIC_TEST_OTHER_VOLUME is on the temporary folder's volume"
            );
            tempfile::tempdir_in(other).unwrap()
        } else if !shm.is_dir() || same_volume(source_dir.path(), &shm.join("x")).unwrap_or(true) {
            tempfile::tempdir().unwrap()
        } else {
            tempfile::tempdir_in(shm).unwrap()
        };
        let source = source_dir.path().canonical().unwrap().join("Capture");
        let target = target_dir.path().canonical().unwrap().join("Archive");
        fs::create_dir_all(&source).unwrap();
        fs::create_dir_all(&target).unwrap();
        for (name, len) in FILES {
            fs::write(source.join(name), content(name, len)).unwrap();
        }
        let two_volumes = !same_volume(&source, &target.join("x")).unwrap();
        let trash = FakeTrash::new();
        let journal_path = source_dir.path().join("journal.sqlite");
        Self {
            _source_dir: source_dir,
            _target_dir: target_dir,
            source,
            target,
            journal_path,
            trash,
            two_volumes,
        }
    }
    fn journal(&self) -> Journal {
        Journal::open(&self.journal_path).unwrap()
    }
    /// Whether the target volume publishes copies in place (exFAT on
    /// macOS), printing SKIP: tests of staged copies and of folders then
    /// stop (`in_place` covers that mode).
    fn publishes_in_place(&self) -> bool {
        let in_place = self.target_publishes_in_place();
        if in_place {
            eprintln!("SKIP: the target volume publishes copies in place");
        }
        in_place
    }
    fn target_publishes_in_place(&self) -> bool {
        let probe = self.target.join(".publish-probe");
        fs::create_dir(&probe).unwrap();
        let mode = publish_mode(&probe).unwrap();
        fs::remove_dir(&probe).unwrap();
        mode == Publish::InPlace
    }
    /// On a target that publishes in place, a rolled-back move keeps the
    /// copies it created there (ADR 0016): each one left must be named in
    /// `text` (its error or note) and hold the start of its source's
    /// bytes; they are removed here, so the checks of a staged rollback
    /// apply to what is left.
    fn remove_kept_in_place(&self, text: &str) {
        if !self.target_publishes_in_place() {
            return;
        }
        for (name, len) in FILES {
            let copy = self.target.join(name);
            if text.contains(&format!("stays at {}", copy.display())) {
                let kept = fs::read(&copy).unwrap();
                assert!(content(name, len).starts_with(&kept), "{name}: {text}");
                fs::remove_file(&copy).unwrap();
            }
        }
    }
    fn steps(&self) -> Vec<Step> {
        FILES
            .iter()
            .map(|(name, _)| {
                let (from, to) = (self.source.join(name), self.target.join(name));
                if self.two_volumes {
                    let step = Step::moving(from, to).unwrap();
                    assert!(matches!(step.to, Target::OtherVolume { .. }));
                    step
                } else {
                    Step::other_volume(from, to)
                }
            })
            .collect()
    }
    /// The entries of `dir`, without the AppleDouble companions macOS
    /// keeps beside files with extended attributes on FAT and exFAT
    /// (`._A.RAF` for `A.RAF`; the system renames and removes them with
    /// their file). A companion without its file is listed.
    fn names(dir: &Path) -> Vec<String> {
        let all: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        let mut names: Vec<String> = all
            .iter()
            .filter(|n| {
                n.strip_prefix("._")
                    .is_none_or(|of| !all.iter().any(|m| m == of))
            })
            .cloned()
            .collect();
        names.sort();
        names
    }
    /// Every file is where the operation's state says, with its bytes; the
    /// other side holds nothing of it; no staging folder is left.
    fn assert_at(&self, side: &Path, other: &Path) {
        for (name, len) in FILES {
            assert_eq!(
                fs::read(side.join(name)).unwrap(),
                content(name, len),
                "{name} at {}",
                side.display()
            );
            assert!(
                !exists(&other.join(name)),
                "{name} also at {}",
                other.display()
            );
        }
        for dir in [side, other] {
            assert!(
                Self::names(dir).iter().all(|n| !n.starts_with('.')),
                "left in {}: {:?}",
                dir.display(),
                Self::names(dir)
            );
        }
    }
    /// Every file is at `side` with its bytes; at `other` a file is either
    /// gone (trashed) or its original kept unchanged (a crash in phase 3
    /// keeps the sources not yet trashed); no staging folder is left.
    fn assert_moved(&self, side: &Path, other: &Path) {
        for (name, len) in FILES {
            assert_eq!(
                fs::read(side.join(name)).unwrap(),
                content(name, len),
                "{name}"
            );
            if let Ok(kept) = fs::read(other.join(name)) {
                assert_eq!(kept, content(name, len), "{name} kept changed");
            }
        }
        for dir in [side, other] {
            assert!(
                Self::names(dir).iter().all(|n| !n.starts_with('.')),
                "left in {}: {:?}",
                dir.display(),
                Self::names(dir)
            );
        }
    }
    /// After a crash, before recovery: no file is lost, and a file under
    /// a final name in the target is complete.
    fn assert_nothing_lost(&self) {
        let trashed: Vec<Vec<u8>> = self
            .trash
            .items()
            .iter()
            .map(|p| fs::read(p).unwrap())
            .collect();
        for (name, len) in FILES {
            let bytes = content(name, len);
            let at_source = fs::read(self.source.join(name)).ok();
            let at_target = fs::read(self.target.join(name)).ok();
            if let Some(found) = &at_target {
                assert_eq!(found, &bytes, "{name}: a half file under its final name");
            }
            if let Some(found) = &at_source {
                assert_eq!(found, &bytes, "{name}: the original changed");
            }
            assert!(
                at_source.is_some() || at_target.is_some() || trashed.contains(&bytes),
                "{name} is lost"
            );
            assert!(
                at_source.is_some() || at_target.is_some(),
                "{name}: only the Trash holds it"
            );
        }
    }
}

#[test]
fn a_move_to_another_volume_copies_verifies_and_trashes_the_originals() {
    let world = World::new();
    // An old time on an even second, which every file system keeps exactly
    // (FAT in steps of 2 s): a copy that did not keep it has a new one.
    let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_600_000_000);
    fs::File::options()
        .write(true)
        .open(world.source.join("A.RAF"))
        .unwrap()
        .set_modified(old)
        .unwrap();
    eprintln!("two volumes: {}", world.two_volumes);
    let journal = world.journal();
    let op = journal
        .execute("move", "Move", world.steps(), &world.trash)
        .unwrap();
    assert_eq!(op.state, State::Done);
    assert_eq!(op.note, None);
    world.assert_at(&world.target, &world.source);
    let trashed: Vec<Vec<u8>> = world
        .trash
        .items()
        .iter()
        .map(|p| fs::read(p).unwrap())
        .collect();
    for (name, len) in FILES {
        assert!(
            trashed.contains(&content(name, len)),
            "{name} not in the Trash"
        );
    }
    assert_eq!(op.renames().len(), FILES.len());
    assert!(
        op.trashed().is_empty(),
        "the records relocate; nothing is missing"
    );
    let mtime = |p: &Path| fs::metadata(p).unwrap().modified().unwrap();
    let original = world
        .trash
        .items()
        .into_iter()
        .find(|p| p.to_string_lossy().ends_with("A.RAF"))
        .unwrap();
    assert_eq!(mtime(&original), old);
    assert_eq!(mtime(&world.target.join("A.RAF")), old, "the time travels");
}

#[test]
fn a_move_picks_a_rename_on_one_volume_and_a_copy_across() {
    let world = World::new();
    let step = Step::moving(world.source.join("A.RAF"), world.source.join("B.RAF")).unwrap();
    assert!(matches!(step.to, Target::Path { .. }));
    if !world.two_volumes {
        eprintln!("SKIP: no second volume here");
        return;
    }
    let step = Step::moving(world.source.join("A.RAF"), world.target.join("A.RAF")).unwrap();
    assert!(matches!(step.to, Target::OtherVolume { .. }));
    // A rename across volumes is still refused, never a silent copy.
    let error = world
        .journal()
        .execute(
            "move",
            "Move",
            vec![Step::rename(
                world.source.join("A.RAF"),
                world.target.join("A.RAF"),
            )],
            &world.trash,
        )
        .unwrap_err();
    assert!(format!("{error:#}").contains("another volume"), "{error:#}");
}

#[test]
fn undo_copies_back_what_is_there_now_and_redo_moves_again() {
    let world = World::new();
    let journal = world.journal();
    let op = journal
        .execute("move", "Move", world.steps(), &world.trash)
        .unwrap();
    // An edit made after the move travels back.
    fs::write(world.target.join("A.RAF.rrdata"), b"edited there").unwrap();
    let undone = journal.undo(&op.id, &world.trash).unwrap();
    assert_eq!(undone.state, State::Undone);
    assert_eq!(
        fs::read(world.source.join("A.RAF.rrdata")).unwrap(),
        b"edited there"
    );
    assert_eq!(
        fs::read(world.source.join("A.RAF")).unwrap(),
        content("A.RAF", FILES[0].1)
    );
    assert!(
        World::names(&world.target).is_empty(),
        "{:?}",
        World::names(&world.target)
    );
    assert!(
        World::names(&world.source)
            .iter()
            .all(|n| !n.starts_with('.'))
    );
    // The originals from the move and the copies from the undo are in the Trash.
    assert_eq!(world.trash.items().len(), 2 * FILES.len());
    assert_eq!(journal.last_redoable().unwrap().unwrap().id, op.id);

    let redone = journal.redo(&op.id, &world.trash).unwrap();
    assert_eq!(redone.state, State::Done);
    assert_eq!(
        fs::read(world.target.join("A.RAF.rrdata")).unwrap(),
        b"edited there"
    );
    assert!(!exists(&world.source.join("A.RAF")));
    assert!(journal.last_redoable().unwrap().is_none());
    assert_eq!(journal.last_undoable().unwrap().unwrap().id, op.id);
}

#[test]
fn undo_refuses_when_an_original_place_is_taken_again() {
    let world = World::new();
    let journal = world.journal();
    let op = journal
        .execute("move", "Move", world.steps(), &world.trash)
        .unwrap();
    fs::write(world.source.join("A.xmp"), b"a new file").unwrap();
    let error = journal.undo(&op.id, &world.trash).unwrap_err();
    assert!(format!("{error:#}").contains("exists again"), "{error:#}");
    assert_eq!(fs::read(world.source.join("A.xmp")).unwrap(), b"a new file");
    assert_eq!(journal.operation(&op.id).unwrap().state, State::Done);
    assert!(exists(&world.target.join("A.RAF")));
}

/// The bar of ADR 0016: nothing under a final name until its verified copy
/// is complete, the originals untouched until then.
#[test]
fn the_originals_stay_untouched_until_the_verified_copies_exist() {
    struct Watch<'a>(&'a World, Cell<u32>);
    impl CopyObserver for Watch<'_> {
        fn copied(&self, _done: u64, _total: u64) {
            self.1.set(self.1.get() + 1);
            for (name, len) in FILES {
                assert_eq!(
                    fs::read(self.0.source.join(name)).unwrap(),
                    content(name, len)
                );
                assert!(
                    !exists(&self.0.target.join(name)),
                    "{name} published while copying"
                );
            }
        }
    }
    let world = World::new();
    if world.publishes_in_place() {
        return;
    }
    let watch = Watch(&world, Cell::new(0));
    world
        .journal()
        .execute_with("move", "Move", world.steps(), &world.trash, &watch)
        .unwrap();
    assert!(watch.1.get() >= 4, "observed {} blocks", watch.1.get());
    world.assert_at(&world.target, &world.source);
}

/// A crash at every point of a move: recovery rolls back before the
/// sources go to the Trash and finishes after; nothing is ever lost.
#[test]
fn a_crash_at_any_step_of_a_move_loses_nothing() {
    let mut points = 0;
    for n in 0.. {
        let world = World::new();
        if world.publishes_in_place() {
            return;
        }
        crash::arm(n);
        let run = catch_unwind(AssertUnwindSafe(|| {
            world
                .journal()
                .execute("move", "Move", world.steps(), &world.trash)
        }));
        if crash::disarm() {
            run.expect("no crash").unwrap();
            break;
        }
        assert!(run.is_err(), "crash point {n}");
        points += 1;
        world.assert_nothing_lost();
        let journal = world.journal();
        let pending = journal.recover(&world.trash).unwrap();
        let op = journal.history(1).unwrap().remove(0);
        match op.state {
            State::RolledBack => {
                world.assert_at(&world.source, &world.target);
                assert!(world.trash.items().is_empty());
                assert!(pending.is_empty());
            }
            State::Done => {
                world.assert_moved(&world.target, &world.source);
                assert_eq!(pending.len(), 1, "the records follow");
            }
            other => panic!("crash point {n}: {other:?}"),
        }
        // Recovering again changes nothing.
        journal.recover(&world.trash).unwrap();
        assert_eq!(journal.operation(&op.id).unwrap().state, op.state);
    }
    assert!(points >= 12, "only {points} crash points");
}

/// A crash at every point of an undo: before its copies back are all in
/// place the move stays done; after, the undo finishes.
#[test]
fn a_crash_at_any_step_of_an_undo_loses_nothing() {
    let mut points = 0;
    for n in 0.. {
        let world = World::new();
        let op = world
            .journal()
            .execute("move", "Move", world.steps(), &world.trash)
            .unwrap();
        let trashed_by_move = world.trash.items().len();
        crash::arm(n);
        let run = catch_unwind(AssertUnwindSafe(|| {
            world.journal().undo(&op.id, &world.trash)
        }));
        if crash::disarm() {
            run.expect("no crash").unwrap();
            break;
        }
        assert!(run.is_err(), "crash point {n}");
        points += 1;
        world.assert_nothing_lost();
        let journal = world.journal();
        journal.recover(&world.trash).unwrap();
        let now = journal.operation(&op.id).unwrap();
        match now.state {
            State::Done => {
                world.assert_at(&world.target, &world.source);
                assert_eq!(world.trash.items().len(), trashed_by_move);
                // And the undo works after all.
                journal.undo(&op.id, &world.trash).unwrap();
                world.assert_at(&world.source, &world.target);
            }
            State::Undone => {
                world.assert_moved(&world.source, &world.target);
                assert_eq!(journal.last_redoable().unwrap().unwrap().id, op.id);
                // Redo works, also over copies the undo kept.
                journal.redo(&op.id, &world.trash).unwrap();
                world.assert_at(&world.target, &world.source);
            }
            other => panic!("crash point {n}: {other:?}"),
        }
    }
    assert!(points >= 10, "only {points} crash points");
}

/// A crash at every point of a redo: undone again before the sources go,
/// done after.
#[test]
fn a_crash_at_any_step_of_a_redo_loses_nothing() {
    let mut points = 0;
    for n in 0.. {
        let world = World::new();
        if world.publishes_in_place() {
            return;
        }
        let journal = world.journal();
        let op = journal
            .execute("move", "Move", world.steps(), &world.trash)
            .unwrap();
        journal.undo(&op.id, &world.trash).unwrap();
        journal.mark_synced(&op.id).unwrap();
        drop(journal);
        crash::arm(n);
        let run = catch_unwind(AssertUnwindSafe(|| {
            world.journal().redo(&op.id, &world.trash)
        }));
        if crash::disarm() {
            run.expect("no crash").unwrap();
            break;
        }
        assert!(run.is_err(), "crash point {n}");
        points += 1;
        world.assert_nothing_lost();
        let journal = world.journal();
        let pending = journal.recover(&world.trash).unwrap();
        match journal.operation(&op.id).unwrap().state {
            State::Undone => {
                world.assert_at(&world.source, &world.target);
                assert!(pending.is_empty(), "records already follow undone");
                assert_eq!(journal.last_redoable().unwrap().unwrap().id, op.id);
            }
            State::Done => {
                world.assert_moved(&world.target, &world.source);
                assert!(journal.last_redoable().unwrap().is_none());
                assert_eq!(pending.len(), 1);
            }
            other => panic!("crash point {n}: {other:?}"),
        }
    }
    assert!(points >= 12, "only {points} crash points");
}

#[test]
fn stop_while_copying_rolls_back() {
    struct StopAfterFirstBlock(Cell<bool>);
    impl CopyObserver for StopAfterFirstBlock {
        fn copied(&self, _: u64, _: u64) {
            self.0.set(true);
        }
        fn cancelled(&self) -> bool {
            self.0.get()
        }
    }
    let world = World::new();
    let journal = world.journal();
    let error = journal
        .execute_with(
            "move",
            "Move",
            world.steps(),
            &world.trash,
            &StopAfterFirstBlock(Cell::new(false)),
        )
        .unwrap_err();
    assert!(format!("{error:#}").contains("Stopped"), "{error:#}");
    world.remove_kept_in_place(&format!("{error:#}"));
    world.assert_at(&world.source, &world.target);
    assert_eq!(journal.history(1).unwrap()[0].state, State::RolledBack);
}

#[test]
fn a_source_changed_while_copying_stops_the_move() {
    struct Edit<'a>(&'a Path, Cell<bool>);
    impl CopyObserver for Edit<'_> {
        fn copied(&self, _: u64, _: u64) {
            if !self.1.replace(true) {
                let mut bytes = fs::read(self.0).unwrap();
                bytes[0] ^= 1;
                fs::write(self.0, bytes).unwrap();
            }
        }
    }
    let world = World::new();
    let raw = world.source.join("A.RAF");
    let error = world
        .journal()
        .execute_with(
            "move",
            "Move",
            world.steps(),
            &world.trash,
            &Edit(&raw, Cell::new(false)),
        )
        .unwrap_err();
    let text = format!("{error:#}");
    assert!(
        text.contains("differs") || text.contains("changed"),
        "{text}"
    );
    world.remove_kept_in_place(&text);
    assert!(World::names(&world.target).is_empty());
    assert!(exists(&raw));
}

/// An original that changes after its copy was verified, or that cannot
/// go to the Trash, stays where it is and the note says so; undo then
/// only trashes the copy, and only while both are identical.
#[test]
fn an_original_that_changed_or_cannot_be_trashed_is_kept() {
    let world = World::new();
    let xmp = world.source.join("A.xmp");
    let edited = xmp.clone();
    *world.trash.on_trash.borrow_mut() = Some(Box::new(move |path: &Path| {
        if path.ends_with("A.RAF") {
            fs::write(&edited, b"written by another app").unwrap();
        }
    }));
    let journal = world.journal();
    let op = journal
        .execute("move", "Move", world.steps(), &world.trash)
        .unwrap();
    assert_eq!(op.state, State::Done);
    let note = op.note.clone().unwrap();
    assert!(note.contains("A.xmp changed while it was moved"), "{note}");
    assert_eq!(fs::read(&xmp).unwrap(), b"written by another app");
    assert_eq!(
        fs::read(world.target.join("A.xmp")).unwrap(),
        content("A.xmp", FILES[2].1)
    );
    *world.trash.on_trash.borrow_mut() = None;
    // The kept one differs from its copy: undo refuses.
    let error = journal.undo(&op.id, &world.trash).unwrap_err();
    assert!(format!("{error:#}").contains("differ now"), "{error:#}");

    // A volume without a Trash keeps the originals.
    let world = World::new();
    world.trash.refuse.set(true);
    let journal = world.journal();
    let op = journal
        .execute("move", "Move", world.steps(), &world.trash)
        .unwrap();
    assert!(
        op.note
            .as_deref()
            .unwrap()
            .contains("cannot go to the Trash")
    );
    for (name, len) in FILES {
        assert_eq!(
            fs::read(world.source.join(name)).unwrap(),
            content(name, len)
        );
        assert_eq!(
            fs::read(world.target.join(name)).unwrap(),
            content(name, len)
        );
    }
    // Undo trashes only the copies (the Trash of the target volume works).
    world.trash.refuse.set(false);
    journal.undo(&op.id, &world.trash).unwrap();
    world.assert_at(&world.source, &world.target);
}

#[test]
fn a_name_taken_while_copying_is_never_replaced() {
    struct Squatter<'a>(&'a Path, Cell<bool>);
    impl CopyObserver for Squatter<'_> {
        fn copied(&self, _: u64, _: u64) {
            if !self.1.replace(true) {
                fs::write(self.0, b"someone else's").unwrap();
            }
        }
    }
    let world = World::new();
    let taken = world.target.join("A.xmp");
    let error = world
        .journal()
        .execute_with(
            "move",
            "Move",
            world.steps(),
            &world.trash,
            &Squatter(&taken, Cell::new(false)),
        )
        .unwrap_err();
    assert!(format!("{error:#}").contains("A.xmp"), "{error:#}");
    assert_eq!(fs::read(&taken).unwrap(), b"someone else's");
    world.remove_kept_in_place(&format!("{error:#}"));
    assert_eq!(World::names(&world.target), ["A.xmp"]);
    for (name, len) in FILES {
        assert_eq!(
            fs::read(world.source.join(name)).unwrap(),
            content(name, len)
        );
    }
}

#[test]
fn links_existing_targets_and_full_volumes_are_refused_before_copying() {
    let world = World::new();
    let journal = world.journal();
    let refused = |steps: Vec<Step>, expected: &str| {
        let error = journal
            .execute("move", "Move", steps, &world.trash)
            .unwrap_err();
        assert!(format!("{error:#}").contains(expected), "{error:#}");
        assert!(World::names(&world.target).iter().all(|n| n == "B.RAF"));
    };
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(world.source.join("A.RAF"), world.source.join("L.RAF")).unwrap();
        refused(
            vec![Step::other_volume(
                world.source.join("L.RAF"),
                world.target.join("L.RAF"),
            )],
            "link",
        );
    }
    fs::write(world.target.join("B.RAF"), b"there").unwrap();
    refused(
        vec![Step::other_volume(
            world.source.join("A.RAF"),
            world.target.join("B.RAF"),
        )],
        "already exists",
    );
    // A sparse file larger than any free space here, as large as the file
    // system allows (ext4 caps a file at 16 TiB, btrfs/APFS take 1 PiB).
    let huge = world.source.join("HUGE.RAF");
    let file = fs::File::create(&huge).unwrap();
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn DeviceIoControl(
                device: *mut std::ffi::c_void,
                code: u32,
                input: *const std::ffi::c_void,
                input_size: u32,
                output: *mut std::ffi::c_void,
                output_size: u32,
                returned: *mut u32,
                overlapped: *mut std::ffi::c_void,
            ) -> i32;
        }
        // Windows does not infer a sparse file from set_len. Mark only this
        // fresh synthetic file sparse before attempting any enormous length.
        let mut returned = 0;
        // SAFETY: writable live file handle, FSCTL_SET_SPARSE, no buffers.
        let result = unsafe {
            DeviceIoControl(
                file.as_raw_handle(),
                0x0009_00c4,
                std::ptr::null(),
                0,
                std::ptr::null_mut(),
                0,
                &mut returned,
                std::ptr::null_mut(),
            )
        };
        assert_ne!(result, 0, "{}", io::Error::last_os_error());
    }
    assert!(
        [50, 46, 43, 40]
            .into_iter()
            .any(|shift| file.set_len(1 << shift).is_ok()),
        "no sparse size was accepted"
    );
    drop(file);
    refused(
        vec![Step::other_volume(&huge, world.target.join("HUGE.RAF"))],
        "do not fit",
    );
    assert_eq!(fs::read(world.target.join("B.RAF")).unwrap(), b"there");
}

/// A damaged journal naming paths outside a staging folder deletes nothing.
#[test]
fn staging_cleanup_never_removes_anything_outside_its_folder() {
    let world = World::new();
    let precious = world.target.join("A.RAF");
    fs::write(&precious, b"original").unwrap();
    let mut step = Step::other_volume(world.source.join("A.RAF"), &precious);
    if let Target::OtherVolume { copy, .. } = &mut step.to {
        copy.staged = Some(precious.clone());
    }
    let payload = Payload {
        steps: vec![step],
        staging_dirs: vec![
            world.target.clone(),
            world.target.join(format!("{MOVE_STAGING_PREFIX}x")),
        ],
        ..Payload::default()
    };
    let _ = remove_staging(&payload);
    assert_eq!(fs::read(&precious).unwrap(), b"original");
}

/// A real exFAT volume, when the environment names a folder on one:
/// `RAWTONIC_TEST_EXFAT_DIR`. A move and its undo go through: by exclusive
/// rename where it has one (the Linux exfat driver), else in place (macOS
/// answers ENOTSUP), and a folder is refused there before anything is
/// copied, leaving nothing behind.
#[test]
fn a_move_to_an_exfat_volume_when_one_is_given() {
    let Some(dir) = std::env::var_os("RAWTONIC_TEST_EXFAT_DIR") else {
        eprintln!("SKIP: RAWTONIC_TEST_EXFAT_DIR not set");
        return;
    };
    let target = tempfile::tempdir_in(dir).unwrap();
    let info = volume_info(target.path()).unwrap();
    assert_eq!(info.file_system, "exfat");
    let world = World::new();
    let to = target.path().join("A.RAF");
    let result = world.journal().execute(
        "move",
        "Move",
        vec![Step::moving(world.source.join("A.RAF"), &to).unwrap()],
        &world.trash,
    );
    let probe = target.path().join("probe");
    fs::create_dir(&probe).unwrap();
    let mode = publish_mode(&probe).unwrap();
    eprintln!("exFAT publishes by {mode:?}");
    assert!(World::names(&probe).is_empty());
    let op = result.unwrap();
    if mode == Publish::InPlace {
        let folder = world.source.join("Folder");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("B.RAF"), b"b").unwrap();
        let error = world
            .journal()
            .execute(
                "move",
                "Move folder",
                vec![Step::moving(&folder, target.path().join("Folder")).unwrap()],
                &world.trash,
            )
            .unwrap_err();
        assert!(format!("{error:#}").contains("as a whole"), "{error:#}");
        assert_eq!(World::names(target.path()), ["A.RAF", "probe"]);
    }
    assert_eq!(op.state, State::Done);
    assert_eq!(fs::read(&to).unwrap(), content("A.RAF", FILES[0].1));
    assert!(!exists(&world.source.join("A.RAF")));
    world.journal().undo(&op.id, &world.trash).unwrap();
    assert_eq!(
        fs::read(world.source.join("A.RAF")).unwrap(),
        content("A.RAF", FILES[0].1)
    );
    assert!(!exists(&to));
}

/// Throughput of a move to another volume, for the measurement in G40:
/// `RAWTONIC_MOVE_BENCH_FROM` and `RAWTONIC_MOVE_BENCH_TO` name two
/// folders on different volumes (it works in new folders inside them),
/// `RAWTONIC_MOVE_BENCH_MB` the size of each of 20 files (default 50).
/// Moves them, undoes the move, prints both.
#[test]
#[ignore = "measurement; needs two volumes named by the environment"]
fn copy_move_timing() {
    let (Some(from), Some(to)) = (
        std::env::var_os("RAWTONIC_MOVE_BENCH_FROM"),
        std::env::var_os("RAWTONIC_MOVE_BENCH_TO"),
    ) else {
        panic!("set RAWTONIC_MOVE_BENCH_FROM and RAWTONIC_MOVE_BENCH_TO");
    };
    let mb: usize = std::env::var("RAWTONIC_MOVE_BENCH_MB")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(50);
    // Folders of its own, files created new: nothing there is replaced.
    let run = format!("rawtonic-move-bench-{}", uuid::Uuid::new_v4());
    let (from, to) = (PathBuf::from(from).join(&run), PathBuf::from(to).join(&run));
    fs::create_dir(&from).unwrap();
    fs::create_dir(&to).unwrap();
    assert!(
        !same_volume(&from, &to.join("x")).unwrap(),
        "two volumes needed"
    );
    let journal_dir = tempfile::tempdir().unwrap();
    let journal = Journal::open(&journal_dir.path().join("journal.sqlite")).unwrap();
    let trash = FakeTrash::new();
    let source = from.join("Capture");
    fs::create_dir(&source).unwrap();
    let mut steps = Vec::new();
    for i in 0..20 {
        let name = format!("IMG_{i:04}.RAF");
        use std::io::Write;
        fs::File::create_new(source.join(&name))
            .unwrap()
            .write_all(&content(&name, mb << 20))
            .unwrap();
        steps.push(Step::moving(source.join(&name), to.join(&name)).unwrap());
    }
    assert!(
        steps
            .iter()
            .all(|s| matches!(s.to, Target::OtherVolume { .. }))
    );
    let total = 20.0 * mb as f64 * 1.048576;
    let start = std::time::Instant::now();
    let op = journal.execute("move", "Move", steps, &trash).unwrap();
    let moved = start.elapsed().as_secs_f64();
    let start = std::time::Instant::now();
    journal.undo(&op.id, &trash).unwrap();
    let undone = start.elapsed().as_secs_f64();
    eprintln!(
        "move {total:.0} MB: {moved:.2} s ({:.0} MB/s); undo {undone:.2} s ({:.0} MB/s)",
        total / moved,
        total / undone
    );
}

/// A crash after the copies were published: the copies are the photos;
/// recovery trashes nothing more, keeps the sources still there and says
/// so, whatever happened to the target drive meanwhile.
#[test]
fn recovery_of_an_interrupted_finish_keeps_the_remaining_originals() {
    let world = World::new();
    crash::arm_at("trash recorded");
    let run = catch_unwind(AssertUnwindSafe(|| {
        world
            .journal()
            .execute("move", "Move", world.steps(), &world.trash)
    }));
    assert!(!crash::disarm() && run.is_err());
    assert!(!exists(&world.source.join("A.RAF")), "the RAW was trashed");
    fs::remove_file(world.target.join("A.RAF.rrdata")).unwrap();
    let journal = world.journal();
    let pending = journal.recover(&world.trash).unwrap();
    let op = journal.history(1).unwrap().remove(0);
    assert_eq!(op.state, State::Done);
    assert_eq!(pending.len(), 1, "the records follow the copies");
    let note = op.note.unwrap();
    assert!(note.contains("A.RAF.rrdata was kept"), "{note}");
    assert!(note.contains("A.xmp was kept"), "{note}");
    for name in ["A.RAF.rrdata", "A.xmp"] {
        assert!(exists(&world.source.join(name)), "{name} kept");
    }
    assert_eq!(world.trash.items().len(), 1);
    assert!(
        World::names(&world.target)
            .iter()
            .all(|n| !n.starts_with('.'))
    );
    // Undo takes the kept ones as they are: only their copies go.
    fs::write(
        world.target.join("A.RAF.rrdata"),
        content("A.RAF.rrdata", FILES[1].1),
    )
    .unwrap();
    journal.undo(&op.id, &world.trash).unwrap();
    world.assert_at(&world.source, &world.target);
}

/// A copy that disappears while the originals go to the Trash: its
/// original is checked just before and kept.
#[test]
fn an_original_whose_copy_disappears_while_trashing_is_kept() {
    let world = World::new();
    let copy = world.target.join("A.RAF.rrdata");
    let gone = copy.clone();
    *world.trash.on_trash.borrow_mut() = Some(Box::new(move |path: &Path| {
        if path.ends_with("A.RAF") {
            let _ = fs::remove_file(&gone);
        }
    }));
    let op = world
        .journal()
        .execute("move", "Move", world.steps(), &world.trash)
        .unwrap();
    assert_eq!(op.state, State::Done);
    assert!(op.note.unwrap().contains("A.RAF.rrdata was kept"));
    assert_eq!(
        fs::read(world.source.join("A.RAF.rrdata")).unwrap(),
        content("A.RAF.rrdata", FILES[1].1)
    );
    assert!(!exists(&copy));
}

/// A staging folder replaced by a link (after a crash) is not cleaned
/// through the link.
#[cfg(unix)]
#[test]
fn staging_cleanup_never_follows_a_link_in_place_of_its_folder() {
    let world = World::new();
    let elsewhere = world.target.join("Elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    fs::write(elsewhere.join("0"), b"not ours").unwrap();
    let staging = world.target.join(format!("{MOVE_STAGING_PREFIX}x"));
    if !symlink_or_skip(&elsewhere, &staging) {
        return;
    }
    let mut step = Step::other_volume(world.source.join("A.RAF"), world.target.join("A.RAF"));
    if let Target::OtherVolume { copy, .. } = &mut step.to {
        copy.staged = Some(staging.join("0"));
    }
    let payload = Payload {
        steps: vec![step],
        staging_dirs: vec![staging],
        ..Payload::default()
    };
    assert!(remove_staging(&payload).is_err());
    assert_eq!(fs::read(elsewhere.join("0")).unwrap(), b"not ours");
}

/// Stop pressed while the copies are being published stops the move.
#[test]
fn stop_while_publishing_rolls_back() {
    struct StopOncePublished(PathBuf);
    impl CopyObserver for StopOncePublished {
        fn cancelled(&self) -> bool {
            exists(&self.0)
        }
    }
    let world = World::new();
    let journal = world.journal();
    let error = journal
        .execute_with(
            "move",
            "Move",
            world.steps(),
            &world.trash,
            &StopOncePublished(world.target.join("A.RAF")),
        )
        .unwrap_err();
    assert!(format!("{error:#}").contains("Stopped"), "{error:#}");
    world.remove_kept_in_place(&format!("{error:#}"));
    world.assert_at(&world.source, &world.target);
    assert_eq!(journal.history(1).unwrap()[0].state, State::RolledBack);
}

/// A file name at the file system's limit moves (its staging name is short).
#[test]
fn a_name_at_the_length_limit_moves() {
    let world = World::new();
    let name = format!("{}.RAF", "L".repeat(251));
    assert_eq!(name.len(), 255);
    fs::write(world.source.join(&name), b"long").unwrap();
    let op = world
        .journal()
        .execute(
            "move",
            "Move",
            vec![Step::other_volume(
                world.source.join(&name),
                world.target.join(&name),
            )],
            &world.trash,
        )
        .unwrap();
    assert_eq!(op.state, State::Done);
    assert_eq!(fs::read(world.target.join(&name)).unwrap(), b"long");
}

/// A publish whose rename worked but whose folder could not be synced (a
/// folder that can be written but not read) is rolled back with the rest.
#[cfg(unix)]
#[test]
fn a_publish_that_fails_after_its_rename_is_rolled_back() {
    use std::os::unix::fs::PermissionsExt;
    let world = World::new();
    fs::set_permissions(&world.target, fs::Permissions::from_mode(0o300)).unwrap();
    if fs::File::open(&world.target).is_ok() {
        fs::set_permissions(&world.target, fs::Permissions::from_mode(0o755)).unwrap();
        eprintln!("SKIP: permissions do not apply (running as root)");
        return;
    }
    let journal = world.journal();
    let result = journal.execute("move", "Move", world.steps(), &world.trash);
    fs::set_permissions(&world.target, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(result.is_err());
    assert_eq!(journal.history(1).unwrap()[0].state, State::RolledBack);
    world.assert_at(&world.source, &world.target);
}

/// Stop pressed while the last copy is being verified still stops the move.
#[test]
fn stop_during_the_last_verification_rolls_back() {
    /// Stop arrives after the copy loop's last look (the one that finds
    /// the end of the last file), i.e. while verifying.
    struct StopWhenCopied(Cell<bool>, Cell<u32>);
    impl CopyObserver for StopWhenCopied {
        fn copied(&self, done: u64, total: u64) {
            self.0.set(done == total);
        }
        fn cancelled(&self) -> bool {
            if self.0.get() {
                self.1.set(self.1.get() + 1);
            }
            self.1.get() >= 2
        }
    }
    let world = World::new();
    let journal = world.journal();
    let error = journal
        .execute_with(
            "move",
            "Move",
            world.steps(),
            &world.trash,
            &StopWhenCopied(Cell::new(false), Cell::new(0)),
        )
        .unwrap_err();
    assert!(format!("{error:#}").contains("Stopped"), "{error:#}");
    world.remove_kept_in_place(&format!("{error:#}"));
    world.assert_at(&world.source, &world.target);
}

/// An undo whose copies could not go to the Trash keeps them; a redo takes
/// them as the copies again (nothing copied) and trashes the originals.
#[test]
fn redo_takes_back_copies_an_undo_kept() {
    let world = World::new();
    let journal = world.journal();
    let op = journal
        .execute("move", "Move", world.steps(), &world.trash)
        .unwrap();
    world.trash.refuse.set(true);
    let undone = journal.undo(&op.id, &world.trash).unwrap();
    assert!(undone.note.unwrap().contains("cannot go to the Trash"));
    world.trash.refuse.set(false);
    let redone = journal.redo(&op.id, &world.trash).unwrap();
    assert_eq!(redone.state, State::Done);
    assert_eq!(redone.note, None);
    world.assert_at(&world.target, &world.source);
    // A kept copy that differs from the original is not taken over.
    let world = World::new();
    let journal = world.journal();
    let op = journal
        .execute("move", "Move", world.steps(), &world.trash)
        .unwrap();
    world.trash.refuse.set(true);
    journal.undo(&op.id, &world.trash).unwrap();
    world.trash.refuse.set(false);
    fs::write(world.target.join("A.xmp"), b"edited there").unwrap();
    let error = journal.redo(&op.id, &world.trash).unwrap_err();
    assert!(format!("{error:#}").contains("already exists"), "{error:#}");
    assert_eq!(
        fs::read(world.target.join("A.xmp")).unwrap(),
        b"edited there"
    );
}

/// Redo takes over only a copy its undo kept, never another file that
/// happens to hold the same bytes (here a link to the original).
#[cfg(unix)]
#[test]
fn redo_never_takes_a_link_or_another_file_for_a_copy() {
    let world = World::new();
    let journal = world.journal();
    let op = journal
        .execute("move", "Move", world.steps(), &world.trash)
        .unwrap();
    journal.undo(&op.id, &world.trash).unwrap();
    if !symlink_or_skip(&world.source.join("A.RAF"), &world.target.join("A.RAF")) {
        return;
    }
    let error = journal.redo(&op.id, &world.trash).unwrap_err();
    assert!(format!("{error:#}").contains("already exists"), "{error:#}");
    assert!(
        fs::symlink_metadata(world.target.join("A.RAF"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
    for (name, len) in FILES {
        assert_eq!(
            fs::read(world.source.join(name)).unwrap(),
            content(name, len)
        );
    }
}

/// A Trash that takes the file and then fails to say where: the original
/// is not reported as kept, and undo copies the photo back.
#[test]
fn a_trash_that_loses_its_item_still_allows_undo() {
    let world = World::new();
    world.trash.lose_item.set(true);
    let journal = world.journal();
    let op = journal
        .execute("move", "Move", world.steps(), &world.trash)
        .unwrap();
    assert!(op.note.unwrap().contains("did not say where"));
    world.trash.lose_item.set(false);
    journal.undo(&op.id, &world.trash).unwrap();
    world.assert_at(&world.source, &world.target);
}

/// A redo over copies its undo kept that is interrupted (here a crash at
/// each point) can be redone again afterwards.
#[test]
fn an_interrupted_redo_over_kept_copies_can_be_redone() {
    for n in 0.. {
        let world = World::new();
        let journal = world.journal();
        let op = journal
            .execute("move", "Move", world.steps(), &world.trash)
            .unwrap();
        world.trash.refuse.set(true);
        journal.undo(&op.id, &world.trash).unwrap();
        world.trash.refuse.set(false);
        drop(journal);
        crash::arm(n);
        let run = catch_unwind(AssertUnwindSafe(|| {
            world.journal().redo(&op.id, &world.trash)
        }));
        if crash::disarm() {
            run.expect("no crash").unwrap();
            break;
        }
        let journal = world.journal();
        journal.recover(&world.trash).unwrap();
        if journal.operation(&op.id).unwrap().state == State::Undone {
            journal.redo(&op.id, &world.trash).unwrap();
        }
        assert_eq!(
            journal.operation(&op.id).unwrap().state,
            State::Done,
            "crash point {n}"
        );
        world.assert_moved(&world.target, &world.source);
    }
}

/// Stop pressed during the last publish of a one-file move stops it.
#[test]
fn stop_during_the_last_publish_rolls_back() {
    struct StopOncePublished(PathBuf);
    impl CopyObserver for StopOncePublished {
        fn cancelled(&self) -> bool {
            exists(&self.0)
        }
    }
    let world = World::new();
    let journal = world.journal();
    let error = journal
        .execute_with(
            "move",
            "Move",
            vec![Step::other_volume(
                world.source.join("A.xmp"),
                world.target.join("A.xmp"),
            )],
            &world.trash,
            &StopOncePublished(world.target.join("A.xmp")),
        )
        .unwrap_err();
    assert!(format!("{error:#}").contains("Stopped"), "{error:#}");
    world.remove_kept_in_place(&format!("{error:#}"));
    assert!(exists(&world.source.join("A.xmp")));
    assert!(World::names(&world.target).is_empty());
}

/// After a crash before the originals went, a source replaced by a link to
/// its published copy never lets recovery remove that copy (the only one).
#[cfg(unix)]
#[test]
fn recovery_never_takes_back_a_copy_whose_source_is_a_link_to_it() {
    let world = World::new();
    crash::arm_at("applied");
    let run = catch_unwind(AssertUnwindSafe(|| {
        world
            .journal()
            .execute("move", "Move", world.steps(), &world.trash)
    }));
    assert!(!crash::disarm() && run.is_err());
    let (source, copy) = (world.source.join("A.RAF"), world.target.join("A.RAF"));
    assert!(exists(&copy), "published before the crash");
    fs::remove_file(&source).unwrap();
    std::os::unix::fs::symlink(&copy, &source).unwrap();
    let journal = world.journal();
    journal.recover(&world.trash).unwrap();
    let op = journal.history(1).unwrap().remove(0);
    assert_eq!(op.state, State::RolledBack);
    // A copy made in place is never taken back at all.
    let note = op.note.unwrap();
    assert!(
        note.contains("not a file of its own")
            || (world.target_publishes_in_place()
                && note.contains(&format!("stays at {}", copy.display()))),
        "{note}"
    );
    assert_eq!(fs::read(&copy).unwrap(), content("A.RAF", FILES[0].1));
}

/// A FAT-like target can synthesize execute bits and lose each file's
/// original mode. Undo and redo retain the per-file journal modes while
/// respecting any tighter live modes on a POSIX source.
#[cfg(unix)]
#[test]
fn a_round_trip_retains_recorded_permissions_without_widening_live_modes() {
    use std::os::unix::fs::PermissionsExt;
    let world = World::new();
    let modes = [0o640, 0o600, 0o6751];
    let synthesized = volume::unix_mode(&world.target).unwrap().is_none();
    for ((name, _), mode) in FILES.iter().zip(modes) {
        fs::set_permissions(world.source.join(name), fs::Permissions::from_mode(mode)).unwrap();
    }
    let journal = world.journal();
    let op = journal
        .execute("move", "Move", world.steps(), &world.trash)
        .unwrap();
    for _ in 0..2 {
        for (name, _) in FILES {
            // On FAT this is already 0700; on a POSIX test volume this
            // simulates the same loss without needing a mounted image.
            fs::set_permissions(world.target.join(name), fs::Permissions::from_mode(0o700))
                .unwrap();
        }
        // Reopen the journal: no in-memory mode cache may be needed.
        let journal = world.journal();
        journal.undo(&op.id, &world.trash).unwrap();
        world.assert_at(&world.source, &world.target);
        for ((name, _), mode) in FILES.iter().zip(modes) {
            assert_eq!(
                fs::metadata(world.source.join(name))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o7777,
                if synthesized {
                    mode & 0o666
                } else {
                    mode & 0o600
                },
                "{name}"
            );
        }
        let redone = journal.redo(&op.id, &world.trash).unwrap();
        for (((name, _), mode), step) in FILES.iter().zip(modes).zip(redone.steps) {
            let Target::OtherVolume { copy, .. } = step.to else {
                unreachable!()
            };
            assert_eq!(copy.original_mode, Some(mode));
            if !synthesized {
                assert_eq!(
                    fs::metadata(world.target.join(name))
                        .unwrap()
                        .permissions()
                        .mode()
                        & 0o7777,
                    mode & 0o600
                );
            }
        }
    }
}

/// Old journals have no mode to restore: the OS applies the current umask
/// to 0644 (also bounded by any live POSIX mode), rather than copying
/// synthesized execute bits.
#[cfg(unix)]
#[test]
fn an_unrecorded_mode_uses_default_permissions_and_umask() {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    const CHILD: &str = "RAWTONIC_TEST_MODE_UMASK_CHILD";
    if std::env::var_os(CHILD).is_none() {
        use std::os::unix::process::CommandExt;
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child
            .args([
                "--exact",
                "copy_move_tests::an_unrecorded_mode_uses_default_permissions_and_umask",
            ])
            .env(CHILD, "1");
        // Only the freshly spawned child changes its process-wide umask.
        unsafe {
            child.pre_exec(|| {
                libc::umask(0o077);
                Ok(())
            });
        }
        let output = child.output().unwrap();
        let report = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.status.success(), "the umask child failed: {report}");
        // A renamed test or module would match no test at all: the child
        // then exits 0 with "0 passed", which must not pass as "the umask
        // cannot widen the mode".
        assert!(
            report.contains("test result: ok. 1 passed"),
            "the umask child ran no test (renamed filter?): {report}"
        );
    }
    let world = World::new();
    let journal = world.journal();
    let op = journal
        .execute("move", "Move", world.steps(), &world.trash)
        .unwrap();
    // Remove the field from serialized JSON, as a pre-fix journal has it.
    let mut payload = serde_json::to_value(journal.payload(&op.id).unwrap()).unwrap();
    for step in payload["steps"].as_array_mut().unwrap() {
        step["to"]["copy"]
            .as_object_mut()
            .unwrap()
            .remove("originalMode");
    }
    journal
        .conn
        .execute(
            "UPDATE operations SET payload=? WHERE id=?",
            params![serde_json::to_string(&payload).unwrap(), op.id],
        )
        .unwrap();
    let reference = world.source.join("default-mode");
    let file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o644)
        .open(&reference)
        .unwrap();
    let expected = file.metadata().unwrap().permissions().mode() & 0o7777;
    if std::env::var_os(CHILD).is_some() {
        assert_eq!(expected, 0o600);
    }
    for (name, _) in FILES {
        fs::set_permissions(world.target.join(name), fs::Permissions::from_mode(0o700)).unwrap();
    }
    journal.undo(&op.id, &world.trash).unwrap();
    for (name, _) in FILES {
        assert_eq!(
            fs::metadata(world.source.join(name))
                .unwrap()
                .permissions()
                .mode()
                & 0o7777,
            if volume::unix_mode(&world.target).unwrap().is_none() {
                expected
            } else {
                expected & 0o600
            },
            "{name}"
        );
    }
}

/// A separate move from FAT has no trustworthy original mode. It gets
/// the default on POSIX rather than the FAT mount's permission bits.
#[cfg(unix)]
#[test]
fn a_move_from_fat_uses_default_permissions() {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let world = World::new();
    if volume::unix_mode(&world.target).unwrap().is_some() {
        eprintln!("SKIP: requires RAWTONIC_TEST_OTHER_VOLUME on FAT");
        return;
    }
    let journal = world.journal();
    journal
        .execute("move", "Move", world.steps(), &world.trash)
        .unwrap();
    let reference = world.source.join("default-mode");
    let file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o644)
        .open(&reference)
        .unwrap();
    let expected = file.metadata().unwrap().permissions().mode() & 0o7777;
    let back = FILES
        .iter()
        .map(|(name, _)| Step::other_volume(world.target.join(name), world.source.join(name)))
        .collect();
    let op = journal
        .execute("move", "Move back", back, &world.trash)
        .unwrap();
    world.assert_at(&world.source, &world.target);
    for ((name, _), step) in FILES.iter().zip(op.steps) {
        let Target::OtherVolume { copy, .. } = step.to else {
            unreachable!()
        };
        assert_eq!(copy.original_mode, None);
        assert_eq!(
            fs::metadata(world.source.join(name))
                .unwrap()
                .permissions()
                .mode()
                & 0o7777,
            expected
        );
    }
}

#[cfg(unix)]
#[test]
fn an_old_journal_never_widens_a_private_posix_source() {
    use std::os::unix::fs::PermissionsExt;
    let world = World::new();
    if volume::unix_mode(&world.target).unwrap().is_none() {
        eprintln!("SKIP: the target volume has no Unix modes");
        return;
    }
    let journal = world.journal();
    let op = journal
        .execute("move", "Move", world.steps(), &world.trash)
        .unwrap();
    let mut payload = serde_json::to_value(journal.payload(&op.id).unwrap()).unwrap();
    for step in payload["steps"].as_array_mut().unwrap() {
        step["to"]["copy"]
            .as_object_mut()
            .unwrap()
            .remove("originalMode");
    }
    journal
        .conn
        .execute(
            "UPDATE operations SET payload=? WHERE id=?",
            params![serde_json::to_string(&payload).unwrap(), op.id],
        )
        .unwrap();
    for (name, _) in FILES {
        fs::set_permissions(world.target.join(name), fs::Permissions::from_mode(0o600)).unwrap();
    }
    journal.undo(&op.id, &world.trash).unwrap();
    for (name, _) in FILES {
        assert_eq!(
            fs::metadata(world.source.join(name))
                .unwrap()
                .permissions()
                .mode()
                & 0o7777,
            0o600
        );
    }
}

#[cfg(unix)]
#[test]
fn redo_never_widens_a_source_tightened_since_undo() {
    use std::os::unix::fs::PermissionsExt;
    let world = World::new();
    if volume::unix_mode(&world.target).unwrap().is_none() {
        eprintln!("SKIP: the target volume has no Unix modes");
        return;
    }
    for (name, _) in FILES {
        fs::set_permissions(world.source.join(name), fs::Permissions::from_mode(0o644)).unwrap();
    }
    let journal = world.journal();
    let op = journal
        .execute("move", "Move", world.steps(), &world.trash)
        .unwrap();
    journal.undo(&op.id, &world.trash).unwrap();
    for (name, _) in FILES {
        fs::set_permissions(world.source.join(name), fs::Permissions::from_mode(0o600)).unwrap();
    }
    journal.redo(&op.id, &world.trash).unwrap();
    for (name, _) in FILES {
        assert_eq!(
            fs::metadata(world.target.join(name))
                .unwrap()
                .permissions()
                .mode()
                & 0o7777,
            0o600
        );
    }
}
