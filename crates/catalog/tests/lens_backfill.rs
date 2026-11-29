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
    db.execute_batch(include_str!("undo_0040.sql")).unwrap();
    drop(db);

    let lib = Library::open(&job).unwrap();
    let read = |i: usize| lib.facts(&ids[i]).unwrap().unwrap().1;
    assert!(!read(0), "blank lens: read again");
    assert!(read(1), "named lens: left alone");
    assert!(read(2), "imported lens: left alone");
    assert!(!read(3), "never read: still waiting");
    assert!(!read(4), "empty imported lens is none: read again");

    // The pass fills the blank one from the file and never replaces a lens
    // another photograph already has; the backlog is then empty.
    let filled = |path: &Path| {
        let file = path.file_name().unwrap().to_string_lossy().to_string();
        Some(lens(Some(&format!("Lens of {file}"))))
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
    assert_eq!(lib.facts_backlog().unwrap(), 0);

    // Once: a photograph still blank after the pass is not read again by
    // reopening the library.
    drop(lib);
    let lib = Library::open(&job).unwrap();
    assert_eq!(lib.facts_backlog().unwrap(), 0);
}
