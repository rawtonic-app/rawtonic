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
