use rawtonic_catalog::{Library, Mode};
use serde_json::json;
use std::sync::{Arc, Barrier, mpsc};
use std::time::{Duration, Instant};

#[test]
fn opening_an_existing_library_enables_wal_without_losing_its_photographs() {
    let temp = tempfile::tempdir().unwrap();
    let photo = temp.path().join("Capture/frame.jpg");
    let id = {
        let lib = Library::create(temp.path(), "Existing", Mode::Session).unwrap();
        std::fs::write(&photo, b"synthetic source").unwrap();
        lib.add_asset(&photo).unwrap().id
    };
    let db = temp.path().join("session.sqlite");
    {
        let conn = rusqlite::Connection::open(&db).unwrap();
        let mode: String = conn
            .query_row("PRAGMA journal_mode=DELETE", [], |row| row.get(0))
            .unwrap();
        assert_eq!(mode, "delete");
    }
    let lib = Library::open(temp.path()).unwrap();
    assert_eq!(lib.asset_at(&photo).unwrap().unwrap().id, id);
    let conn = rusqlite::Connection::open(&db).unwrap();
    let mode: String = conn
        .query_row("PRAGMA journal_mode", [], |row| row.get(0))
        .unwrap();
    assert_eq!(mode, "wal");
}

/// The editor opens a short-lived connection per sidecar read, from the main
/// thread and from every thumbnail worker at once. SQLite 3.51.1 could
/// deadlock when one thread closed the last connection of a WAL database
/// (unixLock took the inode mutex, then the global VFS mutex) while another
/// closed its handle (global mutex, then inode mutex); the app hung at
/// startup. Many threads opening, reading and closing must keep finishing.
#[test]
fn concurrent_short_lived_connections_never_deadlock() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("Capture/frame.jpg");
    {
        let lib = Library::create(temp.path(), "Concurrency", Mode::Session).unwrap();
        std::fs::write(&source, b"synthetic source").unwrap();
        let asset = lib.add_asset(&source).unwrap();
        lib.save_editor_state(&asset.id, &json!({"rating": 2, "adjustments": {}}))
            .unwrap();
    }
    // Threads close their connections together, so that the last close of
    // the WAL database races with the others.
    const THREADS: usize = 4;
    const ROUNDS: u32 = 1500;
    // A deadlock stalls every thread for good, so it is detected by lack of
    // progress, not by total wall-clock time: each thread reports every
    // round, and the test fails only when no round finishes for this long.
    // A busy laptop or a competing cargo build stretches the run but keeps
    // rounds coming; the WAL-mode regression this guards (close racing with
    // the last close) hangs within a handful of rounds, well inside the
    // window. 10x the ~1.5 s of quiet rounds absorbs heavy load.
    const STALL: Duration = Duration::from_secs(15);
    // Backstop for a run that never stops completely but crawls (e.g. every
    // round blocked for seconds on a lock): progress alone then never fails.
    // Kept far above a loaded run (about 5 s with 12 busy cores).
    const CEILING: Duration = Duration::from_secs(600);
    let (done, progress) = mpsc::channel();
    let barrier = Arc::new(Barrier::new(THREADS));
    for _ in 0..THREADS {
        let directory = temp.path().to_path_buf();
        let source = source.clone();
        let done = done.clone();
        let barrier = barrier.clone();
        std::thread::spawn(move || {
            for _ in 0..ROUNDS {
                let lib = Library::open(&directory).unwrap();
                let asset = lib.asset_at(&source).unwrap().unwrap();
                assert!(lib.editor_state(&asset.id).unwrap().is_some());
                barrier.wait();
                drop(lib);
                done.send(1).unwrap();
            }
        });
    }
    drop(done);
    let rounds = THREADS as u32 * ROUNDS;
    let started = Instant::now();
    for done_rounds in 0..rounds {
        let remaining = CEILING.saturating_sub(started.elapsed());
        assert!(
            !remaining.is_zero(),
            "only {done_rounds} of {rounds} rounds finished after {:?}: \
             connections crawl, not just under load",
            started.elapsed()
        );
        if progress.recv_timeout(STALL.min(remaining)).is_err() {
            panic!(
                "no connection finished for {STALL:?} ({done_rounds} of {rounds} \
                 rounds done): a connection thread hangs (SQLite VFS deadlock)"
            );
        }
    }
}

/// Exercise the Windows VFS with literal path components and a path longer
/// than MAX_PATH. These names must not be rewritten to avoid WAL contention.
#[cfg(windows)]
#[test]
fn concurrent_wal_reads_preserve_long_verbatim_and_literal_paths() {
    let temp = tempfile::tempdir().unwrap();
    // Verbatim on purpose: only a `\\?\` path can hold "literal. ".
    #[allow(clippy::disallowed_methods)]
    let mut directory = std::fs::canonicalize(temp.path()).unwrap();
    for _ in 0..5 {
        directory.push("a_long_directory_component_for_the_wal_path_regression");
    }
    std::fs::create_dir_all(&directory).unwrap();
    let ordinary = directory.join("literal");
    let literal = directory.join("literal. ");
    std::fs::create_dir(&ordinary).unwrap();
    std::fs::create_dir(&literal).unwrap();
    let db = literal.join("database.sqlite");
    {
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE t(x); INSERT INTO t VALUES(42);")
            .unwrap();
    }
    let (done, finished) = mpsc::channel();
    let barrier = Arc::new(Barrier::new(4));
    for _ in 0..4 {
        let db = db.clone();
        let done = done.clone();
        let barrier = barrier.clone();
        std::thread::spawn(move || {
            for _ in 0..1500 {
                let conn = rusqlite::Connection::open(&db).unwrap();
                conn.busy_timeout(Duration::from_secs(5)).unwrap();
                let value: i64 = conn
                    .query_row("SELECT x FROM t", [], |row| row.get(0))
                    .unwrap();
                assert_eq!(value, 42);
                barrier.wait();
                drop(conn);
            }
            done.send(()).unwrap();
        });
    }
    drop(done);
    for _ in 0..4 {
        finished.recv_timeout(Duration::from_secs(30)).unwrap();
    }
    assert!(!ordinary.join("database.sqlite").exists());
    let conn = rusqlite::Connection::open(&db).unwrap();
    let integrity: String = conn
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .unwrap();
    assert_eq!(integrity, "ok");
}

/// The capture-facts pass beside another writer (an XMP check, a rating
/// batch): it waits for the write lock rather than failing at once. A
/// deferred transaction that read first could not become a write once the
/// other writer committed (SQLITE_BUSY_SNAPSHOT, "database is locked"),
/// and the pass stopped (XMPQ1).
#[test]
fn the_facts_pass_waits_for_another_writer_instead_of_failing() {
    use rawtonic_catalog::CaptureFacts;
    use std::sync::atomic::AtomicBool;
    let temp = tempfile::tempdir().unwrap();
    let capture = temp.path().join("Capture");
    let lib = Library::create(temp.path(), "Busy", Mode::Session).unwrap();
    for name in ["A.ARW", "B.ARW"] {
        std::fs::write(capture.join(name), name).unwrap();
        lib.add_asset(&capture.join(name)).unwrap();
    }
    assert_eq!(lib.facts_backlog().unwrap(), 2);
    let db = temp.path().join("session.sqlite");
    let (locked, wait) = mpsc::channel();
    let writer = std::thread::spawn(move || {
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute_batch("BEGIN IMMEDIATE; UPDATE assets SET missing=missing;")
            .unwrap();
        locked.send(()).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        conn.execute_batch("COMMIT").unwrap();
    });
    wait.recv().unwrap();
    // The other writer holds the lock while this pass reads its first file.
    let started = Instant::now();
    let (looked, recorded, _) = lib
        .fill_facts(
            &mut 0,
            256,
            Duration::ZERO,
            &AtomicBool::new(false),
            &|_| {
                Some(CaptureFacts {
                    iso: Some(400),
                    ..Default::default()
                })
            },
            &|| (),
        )
        .expect("the pass waits for the other writer");
    writer.join().unwrap();
    assert_eq!((looked, recorded), (2, 2));
    assert!(started.elapsed() >= Duration::from_millis(250));
    assert_eq!(lib.facts_backlog().unwrap(), 0);
}

/// A batch that met a busy library after recording some photographs
/// returns those (announced, with their camera ratings) and leaves the
/// cursor before the one it could not record, which the next batch records
/// (XMPQ1, review r1).
#[test]
fn a_facts_batch_cut_short_by_a_busy_library_returns_what_it_recorded() {
    use rawtonic_catalog::CaptureFacts;
    use std::cell::RefCell;
    use std::sync::atomic::AtomicBool;
    let temp = tempfile::tempdir().unwrap();
    let capture = temp.path().join("Capture");
    let lib = Library::create(temp.path(), "Busy later", Mode::Session).unwrap();
    for name in ["A.ARW", "B.ARW", "C.ARW"] {
        std::fs::write(capture.join(name), name).unwrap();
        lib.add_asset(&capture.join(name)).unwrap();
    }
    let db = temp.path().join("session.sqlite");
    // Another writer takes the library while B is read and keeps it
    // beyond the batch's busy timeout.
    let held: RefCell<Option<rusqlite::Connection>> = RefCell::new(None);
    let taken = std::cell::Cell::new(false);
    let read = |path: &std::path::Path| {
        if path.ends_with("B.ARW") && !taken.replace(true) {
            let conn = rusqlite::Connection::open(&db).unwrap();
            conn.execute_batch("BEGIN IMMEDIATE").unwrap();
            *held.borrow_mut() = Some(conn);
        }
        Some(CaptureFacts {
            camera_rating: Some(3),
            ..Default::default()
        })
    };
    let mut cursor = 0;
    let (looked, recorded, rated) = lib
        .fill_facts(
            &mut cursor,
            256,
            Duration::ZERO,
            &AtomicBool::new(false),
            &read,
            &|| (),
        )
        .expect("what A recorded is returned");
    assert_eq!((looked, recorded), (2, 1));
    assert_eq!(rated.len(), 1);
    assert!(rated[0].0.ends_with("A.ARW"));
    assert_eq!(lib.facts_backlog().unwrap(), 2);
    // Nothing recorded in a batch: the busy library is the error.
    let error = lib
        .fill_facts(
            &mut cursor,
            256,
            Duration::ZERO,
            &AtomicBool::new(false),
            &read,
            &|| (),
        )
        .unwrap_err();
    assert!(error.is_busy());
    held.borrow_mut().take();
    let (_, recorded, rated) = lib
        .fill_facts(
            &mut cursor,
            256,
            Duration::ZERO,
            &AtomicBool::new(false),
            &read,
            &|| (),
        )
        .unwrap();
    assert_eq!((recorded, rated.len()), (2, 2));
    assert_eq!(lib.facts_backlog().unwrap(), 0);
}

/// The content-hash pass beside a writer that keeps the library beyond the
/// busy timeout: the hash recorded before is counted, the next batch
/// begins at the photograph whose write timed out (XMPQ1, review r3).
#[test]
fn a_checksum_batch_cut_short_by_a_busy_library_counts_what_it_recorded() {
    use std::sync::atomic::AtomicBool;
    let temp = tempfile::tempdir().unwrap();
    let capture = temp.path().join("Capture");
    let lib = Library::create(temp.path(), "Hashes", Mode::Session).unwrap();
    for name in ["A.ARW", "B.ARW", "C.ARW"] {
        std::fs::write(capture.join(name), name).unwrap();
        lib.add_asset(&capture.join(name)).unwrap();
    }
    let db = temp.path().join("session.sqlite");
    let ids: Vec<String> = ["A.ARW", "B.ARW", "C.ARW"]
        .iter()
        .map(|name| lib.asset_at(&capture.join(name)).unwrap().unwrap().id)
        .collect();
    let hashed = |lib: &Library| {
        ids.iter()
            .filter(|id| lib.checksum(id).unwrap().is_some())
            .count()
    };
    // A writer takes the library once A is hashed (between two photos the
    // pass sleeps `pause`) and holds it past B's write.
    let (locked, wait) = mpsc::channel();
    let (release, released) = mpsc::channel::<()>();
    let writer = std::thread::spawn(move || {
        let conn = rusqlite::Connection::open(&db).unwrap();
        loop {
            let done: i64 = conn
                .query_row(
                    "SELECT count(*) FROM assets WHERE sha256 IS NOT NULL",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            if done >= 1 {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        conn.execute_batch("BEGIN IMMEDIATE").unwrap();
        locked.send(()).unwrap();
        released.recv().unwrap();
        conn.execute_batch("COMMIT").unwrap();
    });
    let mut cursor = 0;
    let (looked, recorded) = lib
        .fill_checksums(
            &mut cursor,
            64,
            Duration::from_millis(300),
            &AtomicBool::new(false),
        )
        .expect("the hash recorded before is counted");
    wait.recv().unwrap();
    assert_eq!((looked, recorded), (2, 1));
    assert_eq!(hashed(&lib), 1);
    release.send(()).unwrap();
    writer.join().unwrap();
    let (_, recorded) = lib
        .fill_checksums(&mut cursor, 64, Duration::ZERO, &AtomicBool::new(false))
        .unwrap();
    assert_eq!(recorded, 2);
    assert_eq!(hashed(&lib), 3);
}

/// A library of one photograph with a virtual copy, an album holding it, an
/// empty album and a group: what the writes below change.
struct Culled {
    temp: tempfile::TempDir,
    lib: Library,
    id: String,
    album: String,
    empty: String,
    group: String,
}

const COPY: &str = "a1b2c3";

fn culled() -> Culled {
    let temp = tempfile::tempdir().unwrap();
    let photo = temp.path().join("Capture/A.ARW");
    let lib = Library::create(temp.path(), "Culling", Mode::Session).unwrap();
    std::fs::write(&photo, "A").unwrap();
    let id = lib.add_asset(&photo).unwrap().id;
    lib.save_copy_state(&id, COPY, &json!({"adjustments": {}}))
        .unwrap();
    let album = lib.create_collection("Album", None).unwrap().id;
    lib.add_to_collection(&album, std::slice::from_ref(&id))
        .unwrap();
    let empty = lib.create_collection("Empty", None).unwrap().id;
    let group = lib
        .create_collection_of_kind("Group", None, "group")
        .unwrap()
        .id;
    Culled {
        temp,
        lib,
        id,
        album,
        empty,
        group,
    }
}

type Write = fn(&Culled) -> Result<(), rawtonic_catalog::CatalogError>;
type Stored = fn(&Culled) -> bool;

/// The photographer's decisions, each with whether it is stored.
const DECISIONS: &[(&str, Write, Stored)] = &[
    (
        "flag of a photograph",
        |c| {
            c.lib
                .set_item_flags(&[(c.id.clone(), None, 1)])
                .map(|before| assert_eq!(before, [(c.id.clone(), None, 0)]))
        },
        |c| c.lib.metadata(&c.id).unwrap().flag == 1,
    ),
    (
        "flag of a virtual copy",
        |c| {
            c.lib
                .set_item_flags(&[(c.id.clone(), Some(COPY.into()), -1)])
                .map(|_| ())
        },
        |c| c.lib.copy_flag(&c.id, COPY).unwrap() == -1,
    ),
    (
        "flags of a selection",
        |c| c.lib.set_flags(std::slice::from_ref(&c.id), -1),
        |c| c.lib.metadata(&c.id).unwrap().flag == -1,
    ),
    (
        "text",
        |c| {
            let mut metadata = c.lib.metadata(&c.id)?;
            metadata.title = "Finish line".into();
            c.lib.set_metadata(&c.id, &metadata)
        },
        |c| c.lib.metadata(&c.id).unwrap().title == "Finish line",
    ),
    (
        "keywords",
        |c| {
            let mut metadata = c.lib.metadata(&c.id)?;
            metadata.keywords = vec!["sport".into()];
            c.lib.set_metadata(&c.id, &metadata)
        },
        |c| c.lib.metadata(&c.id).unwrap().keywords == ["sport"],
    ),
    (
        "adding to an album",
        |c| {
            c.lib
                .add_to_collection(&c.empty, std::slice::from_ref(&c.id))
        },
        |c| c.lib.collection_assets(&c.empty).unwrap().len() == 1,
    ),
    (
        "removing from an album",
        |c| {
            c.lib
                .remove_from_collection(&c.album, std::slice::from_ref(&c.id))
        },
        |c| c.lib.collection_assets(&c.album).unwrap().is_empty(),
    ),
    (
        "moving an album into a group",
        |c| c.lib.move_collection(&c.album, Some(&c.group), 0),
        |c| {
            let albums = c.lib.collections().unwrap();
            let album = albums.iter().find(|a| a.id == c.album).unwrap();
            album.parent.as_ref() == Some(&c.group)
        },
    ),
    (
        "deleting an album",
        |c| c.lib.delete_collection(&c.album),
        |c| c.lib.collections().unwrap().iter().all(|a| a.id != c.album),
    ),
];

/// A decision taken while another part of the app writes waits for it and
/// is stored. In a deferred transaction that read first, SQLite refused the
/// write at once ("database is locked", the busy timeout does not apply)
/// and flags pressed right after an import were lost (FLAGBUSY1).
#[test]
fn a_decision_waits_for_another_writer_instead_of_being_refused() {
    let mut refused = Vec::new();
    for (name, write, stored) in DECISIONS {
        let culled = culled();
        let db = culled.temp.path().join("session.sqlite");
        let (locked, wait) = mpsc::channel();
        let writer = std::thread::spawn(move || {
            let conn = rusqlite::Connection::open(&db).unwrap();
            conn.execute_batch("BEGIN IMMEDIATE; UPDATE assets SET size=size+1;")
                .unwrap();
            locked.send(()).unwrap();
            std::thread::sleep(Duration::from_millis(300));
            conn.execute_batch("COMMIT").unwrap();
        });
        wait.recv().unwrap();
        let result = write(&culled);
        writer.join().unwrap();
        match result {
            Ok(()) => assert!(stored(&culled), "{name}: not stored"),
            Err(error) => refused.push(format!("{name}: {error}")),
        }
    }
    assert!(refused.is_empty(), "refused: {refused:#?}");
}

/// The same without a lock held at the moment of the write: the background
/// passes commit photo by photo, also between a decision's read and its
/// write, which made the read snapshot stale (SQLITE_BUSY_SNAPSHOT, never
/// waited for).
#[test]
fn a_decision_beside_short_commits_is_never_refused() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    let culled = culled();
    let db = culled.temp.path().join("session.sqlite");
    let stop = Arc::new(AtomicBool::new(false));
    let commits = Arc::new(AtomicUsize::new(0));
    let (started, wait) = mpsc::channel();
    let writer = {
        let (stop, commits) = (stop.clone(), commits.clone());
        std::thread::spawn(move || {
            let conn = rusqlite::Connection::open(&db).unwrap();
            conn.busy_timeout(Duration::from_secs(5)).unwrap();
            while !stop.load(Ordering::Relaxed) {
                // SQLite's lock has no queue: whoever waits looks again every
                // 100 ms at the latest. So this writer leaves the library
                // free for as long as it held it; with a short fixed pause a
                // press on a slow disk found it taken for its whole timeout.
                let mut pause = Duration::from_micros(200);
                match conn.execute_batch("BEGIN IMMEDIATE") {
                    Ok(()) => {
                        let held = std::time::Instant::now();
                        // A changed value: SQLite may skip writing an
                        // identical one.
                        conn.execute_batch("UPDATE assets SET size=size+1; COMMIT")
                            .unwrap();
                        pause = pause.max(held.elapsed());
                        if commits.fetch_add(1, Ordering::Relaxed) == 0 {
                            started.send(()).unwrap();
                        }
                    }
                    // The presses below, one right after the other, can keep
                    // this writer out too. Only they must not be refused.
                    Err(error)
                        if error.sqlite_error_code() == Some(rusqlite::ErrorCode::DatabaseBusy) => {
                    }
                    Err(error) => panic!("{error}"),
                }
                std::thread::sleep(pause);
            }
        })
    };
    wait.recv().unwrap();
    const PRESSED: usize = 300;
    let mut refused = Vec::new();
    for n in 0..PRESSED {
        if n == PRESSED / 2 {
            // A pause as between two real presses: the writer gets in here
            // even where it was kept out so far.
            let before = commits.load(Ordering::Relaxed);
            while commits.load(Ordering::Relaxed) == before && !writer.is_finished() {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        let flag = if n % 2 == 0 { 1 } else { -1 };
        match culled
            .lib
            .set_item_flags(&[(culled.id.clone(), None, flag)])
        {
            Ok(_) => assert_eq!(culled.lib.metadata(&culled.id).unwrap().flag, flag),
            Err(error) => refused.push(error.to_string()),
        }
    }
    stop.store(true, Ordering::Relaxed);
    writer.join().unwrap();
    let commits = commits.load(Ordering::Relaxed);
    assert!(commits > 1, "the other writer never got in between");
    assert!(
        refused.is_empty(),
        "{} of {PRESSED} flags refused beside {commits} commits: {}",
        refused.len(),
        refused[0]
    );
}

/// Reading takes no write lock: a listing beside a writer that holds the
/// library neither waits nor fails (its snapshot stays deferred).
#[test]
fn reading_snapshots_do_not_wait_for_a_writer() {
    let culled = culled();
    let photo = culled.lib.asset(&culled.id).unwrap().path;
    let conn = rusqlite::Connection::open(culled.temp.path().join("session.sqlite")).unwrap();
    conn.execute_batch("BEGIN IMMEDIATE; UPDATE assets SET size=size+1;")
        .unwrap();
    // Asking for the lock would fail after the 5 s busy timeout.
    assert!(
        culled
            .lib
            .removed_in_listing(std::iter::once(photo.as_path()))
            .unwrap()
            .is_empty()
    );
    let mut seen = 0;
    culled
        .lib
        .visit_editor_states(&std::iter::once(photo).collect(), |_, _| seen += 1)
        .unwrap();
    assert_eq!(seen, 1);
    conn.execute_batch("ROLLBACK").unwrap();
}
