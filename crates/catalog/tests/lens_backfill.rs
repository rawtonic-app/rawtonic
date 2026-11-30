//! Photographs indexed before the facts reader named lenses from maker-note
//! lens IDs (LENSID1) keep a blank lens until their facts are read again:
//! schema 40 marks exactly those for the background pass (LENSID2).

use rawtonic_catalog::{CaptureFacts, Library, Mode};
use std::fs;
use std::path::Path;
use std::sync::atomic::AtomicBool;

fn lens(name: Option<&str>) -> CaptureFacts {
    CaptureFacts {
        captured: Some("2026-10-30 10:00:00".into()),
        model: Some("Camera".into()),
        lens: name.map(Into::into),
        ..CaptureFacts::default()
    }
}

#[test]
fn schema_40_reads_photographs_without_a_lens_again_and_only_those() {
    let dir = tempfile::tempdir().unwrap();
    let job = dir.path().join("Job");
    let lib = Library::create(&job, "Job", Mode::Session).unwrap();
    let names = [
        "blank.DNG",
        "named.DNG",
        "imported.DNG",
        "unread.DNG",
        "emptyimport.DNG",
        "nolens.DNG",
        "offline.DNG",
    ];
    let ids: Vec<String> = names
        .iter()
        .map(|name| {
            let path = lib.directory.join("Capture").join(name);
            fs::write(&path, format!("raw {name}")).unwrap();
            lib.add_asset(&path).unwrap().id
        })
        .collect();
    lib.record_facts(&ids[0], &lens(None)).unwrap();
    lib.record_facts(&ids[1], &lens(Some("Own lens"))).unwrap();
    lib.record_facts(&ids[2], &lens(None)).unwrap();
    lib.record_facts(&ids[4], &lens(None)).unwrap();
    lib.record_facts(&ids[5], &lens(None)).unwrap();
    lib.record_facts(&ids[6], &lens(None)).unwrap();
    drop(lib);
    // A library of schema 39, as the earlier build left it; one photograph
    // carries a lens imported from another catalog (`lens_import`).
    let db = rusqlite::Connection::open(job.join("session.sqlite")).unwrap();
    db.execute(
        "UPDATE assets SET lens_import='Imported lens' WHERE id=?",
        [&ids[2]],
    )
    .unwrap();
    // A catalog import that recorded no lens stores an empty name: none.
    db.execute("UPDATE assets SET lens_import='' WHERE id=?", [&ids[4]])
        .unwrap();
    // A photograph on an archive drive that is offline during the upgrade.
    db.execute("UPDATE assets SET missing=1 WHERE id=?", [&ids[6]])
        .unwrap();
    db.execute_batch(include_str!("undo_0040.sql")).unwrap();
    drop(db);

    let lib = Library::open(&job).unwrap();
    let state = |i: usize| -> i64 {
        rusqlite::Connection::open(job.join("session.sqlite"))
            .unwrap()
            .query_row("SELECT facts_read FROM assets WHERE id=?", [&ids[i]], |r| {
                r.get(0)
            })
            .unwrap()
    };
    // 0 unread, 1 read, 2 read, only its lens missing.
    let read = |i: usize| state(i) == 1;
    assert_eq!(state(0), 2, "blank lens: its lens is read again");
    assert!(read(1), "named lens: left alone");
    assert!(read(2), "imported lens: left alone");
    assert_eq!(state(3), 0, "never read: still waiting");
    assert_eq!(state(4), 2, "empty imported lens is none: read again");

    // The pass fills the blank one from the file and never replaces a lens
    // another photograph already has; the backlog is then empty.
    let filled = |path: &Path| {
        let file = path.file_name().unwrap().to_string_lossy().to_string();
        // The file states no lens (nothing a decoder can name).
        Some(lens(
            (file != "nolens.DNG" && file != "offline.DNG")
                .then(|| format!("Lens of {file}"))
                .as_deref(),
        ))
    };
    lib.fill_all_facts(&AtomicBool::new(false), &filled)
        .unwrap();
    let after = |i: usize| lib.facts(&ids[i]).unwrap().unwrap().0.lens;
    assert_eq!(after(0).as_deref(), Some("Lens of blank.DNG"));
    assert_eq!(after(1).as_deref(), Some("Own lens"));
    assert_eq!(after(2).as_deref(), None);
    assert_eq!(after(3).as_deref(), Some("Lens of unread.DNG"));
    assert_eq!(after(4).as_deref(), Some("Lens of emptyimport.DNG"));
    let imported: Option<String> = rusqlite::Connection::open(job.join("session.sqlite"))
        .unwrap()
        .query_row(
            "SELECT lens_import FROM assets WHERE id=?",
            [&ids[2]],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(imported.as_deref(), Some("Imported lens"), "kept");
    assert_eq!(after(5).as_deref(), None);
    assert_eq!(state(6), 2, "offline photograph waits");
    assert_eq!(
        lib.facts_backlog().unwrap(),
        0,
        "offline ones are not pending"
    );

    // Once: a photograph still blank after the pass is read no more, also
    // after reopening the library.
    drop(lib);
    let lib = Library::open(&job).unwrap();
    assert_eq!(lib.facts_backlog().unwrap(), 0);
    assert!(lib.facts(&ids[5]).unwrap().unwrap().1);

    // The offline photograph is read when it is back.
    rusqlite::Connection::open(job.join("session.sqlite"))
        .unwrap()
        .execute("UPDATE assets SET missing=0 WHERE id=?", [&ids[6]])
        .unwrap();
    assert_eq!(lib.facts_backlog().unwrap(), 1);
    lib.fill_all_facts(&AtomicBool::new(false), &|_: &Path| {
        Some(lens(Some("Back")))
    })
    .unwrap();
    assert_eq!(
        lib.facts(&ids[6]).unwrap().unwrap().0.lens.as_deref(),
        Some("Back")
    );
    assert_eq!(lib.facts_backlog().unwrap(), 0);
}

/// The backfill changes the lens and nothing else the library holds: a
/// photograph whose stored capture facts differ from what its file says now
/// (an XMP's sub-second adopted before schema 28, a corrected camera name)
/// keeps every one of them, so no export field moves.
#[test]
fn the_backfill_writes_the_lens_only() {
    let dir = tempfile::tempdir().unwrap();
    let job = dir.path().join("Job");
    let lib = Library::create(&job, "Job", Mode::Session).unwrap();
    let path = lib.directory.join("Capture").join("a.DNG");
    fs::write(&path, "raw").unwrap();
    let id = lib.add_asset(&path).unwrap().id;
    let stored = CaptureFacts {
        captured: Some("2026-10-30 10:00:00".into()),
        captured_subsec: Some("45".into()),
        captured_offset: Some("+02:00".into()),
        make: Some("PENTAX".into()),
        model: Some("K-x".into()),
        iso: Some(200),
        ..CaptureFacts::default()
    };
    lib.record_facts(&id, &stored).unwrap();
    drop(lib);
    let db = rusqlite::Connection::open(job.join("session.sqlite")).unwrap();
    db.execute_batch(include_str!("undo_0040.sql")).unwrap();
    drop(db);

    let lib = Library::open(&job).unwrap();
    let before = lib.facts(&id).unwrap().unwrap().0;
    // The file now says other things everywhere, and names a lens.
    let file = CaptureFacts {
        captured: Some("2026-10-30 10:00:00".into()),
        captured_subsec: Some("12".into()),
        make: Some("Other".into()),
        model: Some("Else".into()),
        iso: Some(6400),
        focal_length: Some(18.0),
        lens: Some("Pentax smc PENTAX-DA L 18-55mm F3.5-5.6".into()),
        ..CaptureFacts::default()
    };
    lib.fill_all_facts(&AtomicBool::new(false), &|_: &Path| Some(file.clone()))
        .unwrap();
    let after = lib.facts(&id).unwrap().unwrap().0;
    assert_eq!(
        after.lens.as_deref(),
        Some("Pentax smc PENTAX-DA L 18-55mm F3.5-5.6")
    );
    let same = CaptureFacts {
        lens: None,
        ..after
    };
    assert_eq!(
        same,
        CaptureFacts {
            lens: None,
            ..before
        }
    );
    assert_eq!(lib.facts_backlog().unwrap(), 0);
}
