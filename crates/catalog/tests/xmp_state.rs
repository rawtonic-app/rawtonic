#![cfg(feature = "test-support")] // Library::fail_when_marking

//! Which photographs count as "XMP not saved" in the session bar, and
//! writing them again (O-03/C17 of the 2026-10-28 UI review).

use rawtonic_catalog::{CaptureFacts, Library, Mode, SidecarStamps, XmpProblem};
use std::fs;
use std::path::{Path, PathBuf};

fn session(dir: &Path, names: &[&str]) -> (Library, Vec<String>, Vec<PathBuf>) {
    let lib = Library::create(&dir.join("Job"), "Job", Mode::Session).unwrap();
    let paths: Vec<PathBuf> = names
        .iter()
        .map(|name| {
            let path = lib.directory.join("Capture").join(name);
            fs::write(&path, format!("raw {name}")).unwrap();
            path
        })
        .collect();
    let ids = paths
        .iter()
        .map(|path| lib.add_asset(path).unwrap().id)
        .collect();
    (lib, ids, paths)
}

#[test]
fn untouched_photographs_have_no_xmp_to_write() {
    let d = tempfile::tempdir().unwrap();
    let (lib, ids, paths) = session(d.path(), &["A.ARW", "B.NEF"]);
    lib.add_files(&[paths[1].clone()]).unwrap();
    // The camera's own rating comes from the file: nothing for the XMP either.
    let facts = CaptureFacts {
        camera_rating: Some(3),
        ..CaptureFacts::default()
    };
    lib.record_facts(&ids[1], &facts).unwrap();
    assert_eq!(lib.asset(&ids[1]).unwrap().rating, 3);
    assert_eq!(lib.summary().unwrap().xmp_pending, 0);
    assert!(lib.pending_xmp_paths().unwrap().is_empty());
    for path in &paths {
        assert!(!path.with_extension("xmp").exists());
    }
}

#[test]
fn a_saved_recipe_is_pending_until_written() {
    let d = tempfile::tempdir().unwrap();
    let (lib, ids, paths) = session(d.path(), &["A.ARW"]);
    let version = lib.primary_version(&ids[0]).unwrap();
    lib.save_recipe(
        &version,
        &serde_json::json!({"schema_version": 1, "adjustments": {"exposure": 1.0}, "layers": []}),
        None,
    )
    .unwrap();
    assert_eq!(lib.pending_xmp_paths().unwrap(), [paths[0].clone()]);
    assert_eq!(lib.write_pending_xmp().unwrap().written, 1);
    assert_eq!(lib.summary().unwrap().xmp_pending, 0);
}

#[test]
fn writing_pending_xmp_in_parts_writes_only_the_part_asked_for() {
    let d = tempfile::tempdir().unwrap();
    let (lib, ids, paths) = session(d.path(), &["A.ARW", "B.ARW", "C.ARW"]);
    for id in &ids {
        let mut meta = lib.metadata(id).unwrap();
        meta.rating = 2;
        lib.set_metadata(id, &meta).unwrap();
    }
    assert_eq!(lib.summary().unwrap().xmp_pending, 3);
    // A path not pending (or not in the library) is skipped, not an error.
    let part = [paths[1].clone(), d.path().join("elsewhere.ARW")];
    let retry = lib.write_pending_xmp_of(Some(&part)).unwrap();
    assert_eq!((retry.written, retry.unsaved.len()), (1, 0));
    assert!(paths[1].with_extension("xmp").is_file());
    assert!(!paths[0].with_extension("xmp").exists());
    assert_eq!(
        lib.pending_xmp_paths().unwrap(),
        [paths[0].clone(), paths[2].clone()]
    );
    assert_eq!(lib.write_pending_xmp_of(None).unwrap().written, 2);
    assert_eq!(lib.summary().unwrap().xmp_pending, 0);
}

#[test]
fn a_rating_not_written_to_its_xmp_yet_is_pending_until_written_again() {
    let d = tempfile::tempdir().unwrap();
    let (lib, ids, paths) = session(d.path(), &["A.ARW", "B.ARW"]);
    let original = fs::read(&paths[0]).unwrap();
    let mut meta = lib.metadata(&ids[0]).unwrap();
    meta.rating = 4;
    lib.set_metadata(&ids[0], &meta).unwrap();
    assert_eq!(lib.pending_xmp_paths().unwrap(), [paths[0].clone()]);
    let retry = lib.write_pending_xmp().unwrap();
    assert_eq!((retry.written, retry.unsaved.len()), (1, 0));
    assert_eq!(lib.summary().unwrap().xmp_pending, 0);
    let xmp = fs::read_to_string(paths[0].with_extension("xmp")).unwrap();
    assert_eq!(rawtonic_metadata::read_xmp(&xmp).unwrap().0.rating, 4);
    assert_eq!(fs::read(&paths[0]).unwrap(), original);
    assert!(!paths[1].with_extension("xmp").exists());
}

#[test]
fn a_sidecar_changed_elsewhere_is_reported_and_left_alone_while_a_pair_writes_its_own() {
    let d = tempfile::tempdir().unwrap();
    let (lib, ids, paths) = session(d.path(), &["A.ARW", "B.ARW", "B.JPG"]);
    lib.sync_xmp(&ids[0]).unwrap();
    let sidecar = paths[0].with_extension("xmp");
    fs::write(&sidecar, b"another program").unwrap();
    for id in &ids {
        let mut meta = lib.metadata(id).unwrap();
        meta.rating = 2;
        lib.set_metadata(id, &meta).unwrap();
    }
    let retry = lib.write_pending_xmp().unwrap();
    // A RAW and its JPEG of one name have a sidecar each.
    assert_eq!(retry.written, 2);
    let problems: Vec<_> = retry
        .unsaved
        .iter()
        .map(|u| (u.path.clone(), u.problem.clone()))
        .collect();
    assert_eq!(problems, [(paths[0].clone(), XmpProblem::ChangedElsewhere)]);
    assert_eq!(fs::read(&sidecar).unwrap(), b"another program");
    assert!(paths[1].with_extension("xmp").is_file());
    assert!(d.path().join("Job/Capture/B.JPG.xmp").is_file());
    assert_eq!(lib.summary().unwrap().xmp_pending, 1);
}

/// Libraries made before schema 18 counted every untouched photograph as
/// pending; opening them clears exactly those.
#[test]
fn opening_an_older_library_clears_only_the_false_pending_states() {
    let d = tempfile::tempdir().unwrap();
    let (lib, ids, _) = session(d.path(), &["A.ARW", "B.ARW", "C.ARW", "D.ARW"]);
    let mut meta = lib.metadata(&ids[1]).unwrap();
    meta.rating = 5;
    lib.set_metadata(&ids[1], &meta).unwrap();
    lib.save_editor_state(
        &ids[2],
        &serde_json::json!({"adjustments": {"exposure": 1.0}}),
    )
    .unwrap();
    // A recipe saved without an editor state is an edit all the same.
    let version = lib.primary_version(&ids[3]).unwrap();
    lib.save_recipe(
        &version,
        &serde_json::json!({"schema_version": 1, "adjustments": {"exposure": 1.0}, "layers": []}),
        None,
    )
    .unwrap();
    drop(lib);
    let db = rusqlite::Connection::open(d.path().join("Job/session.sqlite")).unwrap();
    db.execute_batch(include_str!("undo_0018.sql")).unwrap();
    // As schema 17 registered them.
    for id in [&ids[0], &ids[3]] {
        db.execute(
            "UPDATE metadata SET xmp_status='pending' WHERE asset_id=?",
            [id],
        )
        .unwrap();
    }
    drop(db);
    let lib = Library::open(&d.path().join("Job")).unwrap();
    let mut pending: Vec<_> = lib
        .pending_xmp_paths()
        .unwrap()
        .iter()
        .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    pending.sort();
    assert_eq!(pending, ["B.ARW", "C.ARW", "D.ARW"]);
    assert_eq!(lib.summary().unwrap().xmp_pending, 3);
}

#[test]
fn an_offline_photograph_is_not_tried() {
    let d = tempfile::tempdir().unwrap();
    let (lib, ids, paths) = session(d.path(), &["A.ARW"]);
    let mut meta = lib.metadata(&ids[0]).unwrap();
    meta.rating = 1;
    lib.set_metadata(&ids[0], &meta).unwrap();
    fs::remove_file(&paths[0]).unwrap();
    lib.check_files().unwrap();
    let retry = lib.write_pending_xmp().unwrap();
    assert_eq!(retry.unsaved[0].problem, XmpProblem::Offline);
    assert!(!paths[0].with_extension("xmp").exists());
}

#[test]
fn a_folder_with_the_sidecar_s_name_is_reported_until_it_is_gone() {
    let d = tempfile::tempdir().unwrap();
    let (lib, ids, paths) = session(d.path(), &["A.ARW"]);
    let sidecar = paths[0].with_extension("xmp");
    fs::create_dir(&sidecar).unwrap();
    let mut meta = lib.metadata(&ids[0]).unwrap();
    meta.rating = 2;
    lib.set_metadata(&ids[0], &meta).unwrap();
    let retry = lib.write_pending_xmp().unwrap();
    assert_eq!(retry.unsaved[0].problem, XmpProblem::ChangedElsewhere);
    assert!(sidecar.is_dir());
    fs::remove_dir(&sidecar).unwrap();
    assert_eq!(lib.write_pending_xmp().unwrap().written, 1);
    assert_eq!(lib.summary().unwrap().xmp_pending, 0);
}

#[test]
fn a_photograph_moved_away_since_the_last_check_gets_no_sidecar() {
    let d = tempfile::tempdir().unwrap();
    let (lib, ids, paths) = session(d.path(), &["A.ARW"]);
    let mut meta = lib.metadata(&ids[0]).unwrap();
    meta.rating = 1;
    lib.set_metadata(&ids[0], &meta).unwrap();
    fs::rename(&paths[0], d.path().join("A.ARW")).unwrap();
    let retry = lib.write_pending_xmp().unwrap();
    assert_eq!(retry.unsaved[0].problem, XmpProblem::Offline);
    assert!(!paths[0].with_extension("xmp").exists());
    assert_eq!(lib.summary().unwrap().xmp_pending, 1);
}

#[test]
fn a_photograph_back_since_the_last_check_gets_its_sidecar() {
    let d = tempfile::tempdir().unwrap();
    let (lib, ids, paths) = session(d.path(), &["A.ARW"]);
    let mut meta = lib.metadata(&ids[0]).unwrap();
    meta.rating = 1;
    lib.set_metadata(&ids[0], &meta).unwrap();
    let away = d.path().join("A.ARW");
    fs::rename(&paths[0], &away).unwrap();
    lib.check_files().unwrap();
    assert!(lib.asset(&ids[0]).unwrap().missing);
    fs::rename(&away, &paths[0]).unwrap();
    assert_eq!(lib.write_pending_xmp().unwrap().written, 1);
    assert!(paths[0].with_extension("xmp").is_file());
}

/// Rates the photographs and writes their sidecars: in sync, as after an edit.
fn rated_and_written(lib: &Library, ids: &[String]) {
    for id in ids {
        let mut meta = lib.metadata(id).unwrap();
        meta.rating = 3;
        lib.set_metadata(id, &meta).unwrap();
    }
    assert_eq!(lib.write_pending_xmp().unwrap().written, ids.len());
    assert_eq!(lib.summary().unwrap().xmp_pending, 0);
}

fn problems(lib: &Library) -> Vec<(PathBuf, Option<XmpProblem>)> {
    lib.xmp_unsynced()
        .unwrap()
        .into_iter()
        .map(|entry| (entry.path, entry.problem))
        .collect()
}

#[test]
fn a_sidecar_changed_elsewhere_is_found_without_any_write() {
    let d = tempfile::tempdir().unwrap();
    let (lib, ids, paths) = session(d.path(), &["A.ARW", "B.ARW", "C.ARW", "D.ARW"]);
    rated_and_written(&lib, &ids[..3]);
    let originals: Vec<_> = paths.iter().map(|p| fs::read(p).unwrap()).collect();
    // Another program rewrites A's sidecar, deletes B's and writes one
    // beside D, which the library never had one for; C is left alone.
    let other = "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"><rdf:Description rdf:about=\"\" xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\" xmp:Rating=\"5\"/></rdf:RDF></x:xmpmeta>";
    fs::write(paths[0].with_extension("xmp"), other).unwrap();
    fs::remove_file(paths[1].with_extension("xmp")).unwrap();
    fs::write(paths[3].with_extension("xmp"), other).unwrap();
    let kept_c = fs::read(paths[2].with_extension("xmp")).unwrap();

    let mut seen = SidecarStamps::default();
    let check = lib.check_xmp_sidecars(None, &mut seen).unwrap();
    assert_eq!(
        check.changed,
        [ids[0].clone(), ids[1].clone(), ids[3].clone()]
    );
    assert_eq!(lib.mark_changed_elsewhere(&check.changed).unwrap(), 3);

    assert_eq!(lib.summary().unwrap().xmp_pending, 3);
    assert_eq!(
        problems(&lib),
        [
            (paths[0].clone(), Some(XmpProblem::ChangedElsewhere)),
            (paths[1].clone(), Some(XmpProblem::ChangedElsewhere)),
            (paths[3].clone(), Some(XmpProblem::ChangedElsewhere)),
        ]
    );
    // Found, not written: the sidecars are as the other program left them.
    assert_eq!(
        fs::read_to_string(paths[0].with_extension("xmp")).unwrap(),
        other
    );
    assert!(!paths[1].with_extension("xmp").exists());
    assert_eq!(fs::read(paths[2].with_extension("xmp")).unwrap(), kept_c);
    for (path, bytes) in paths.iter().zip(&originals) {
        assert_eq!(&fs::read(path).unwrap(), bytes);
    }
    // Marked once: a second check finds nothing new.
    let again = lib.check_xmp_sidecars(None, &mut seen).unwrap();
    assert!(again.changed.is_empty());
    assert_eq!(lib.mark_changed_elsewhere(&check.changed).unwrap(), 0);
}

#[test]
fn an_oversized_external_sidecar_is_reported_as_changed() {
    let dir = tempfile::tempdir().unwrap();
    let (lib, ids, paths) = session(dir.path(), &["A.ARW"]);
    rated_and_written(&lib, &ids);
    let sidecar = paths[0].with_extension("xmp");
    let size = 16 * 1024 * 1024 + 1;
    rawtonic_fs::atomic_write(&sidecar, vec![b' '; size]).unwrap();

    let check = lib
        .check_xmp_sidecars(None, &mut SidecarStamps::default())
        .unwrap();
    assert_eq!(check.changed, ids);
    assert_eq!(lib.mark_changed_elsewhere(&check.changed).unwrap(), 1);
    assert_eq!(
        problems(&lib),
        [(paths[0].clone(), Some(XmpProblem::ChangedElsewhere))]
    );
    assert_eq!(fs::metadata(&sidecar).unwrap().len(), size as u64);
}

#[test]
fn an_unchanged_sidecar_is_read_once_and_then_only_looked_at() {
    let d = tempfile::tempdir().unwrap();
    let (lib, ids, paths) = session(d.path(), &["A.ARW", "B.ARW"]);
    rated_and_written(&lib, &ids);
    let mut seen = SidecarStamps::default();
    let first = lib.check_xmp_sidecars(None, &mut seen).unwrap();
    assert_eq!((first.checked, first.read, first.changed.len()), (2, 2, 0));
    let second = lib.check_xmp_sidecars(None, &mut seen).unwrap();
    assert_eq!(
        (second.checked, second.read, second.changed.len()),
        (2, 0, 0)
    );
    // Rewritten by another program: read again and found.
    let sidecar = paths[1].with_extension("xmp");
    let mut text = fs::read_to_string(&sidecar).unwrap();
    text.push_str("\n<!-- touched -->");
    fs::write(&sidecar, text).unwrap();
    let third = lib.check_xmp_sidecars(None, &mut seen).unwrap();
    assert_eq!((third.read, &third.changed), (1, &vec![ids[1].clone()]));
    // The library writing it again (Keep library) is in sync again.
    lib.mark_changed_elsewhere(&third.changed).unwrap();
    lib.keep_library_xmp(&ids[1]).unwrap();
    let fourth = lib.check_xmp_sidecars(None, &mut seen).unwrap();
    assert_eq!((fourth.read, fourth.changed.len()), (1, 0));
}

#[test]
fn a_folder_check_looks_only_at_that_folder() {
    let d = tempfile::tempdir().unwrap();
    let (lib, ids, paths) = session(d.path(), &["A.ARW"]);
    let selects = lib.directory.join("Selects");
    fs::create_dir_all(&selects).unwrap();
    let b = selects.join("B.ARW");
    fs::write(&b, "raw B").unwrap();
    let ids = [ids[0].clone(), lib.add_asset(&b).unwrap().id];
    rated_and_written(&lib, &ids);
    fs::write(paths[0].with_extension("xmp"), "another program").unwrap();
    fs::write(b.with_extension("xmp"), "another program").unwrap();
    let mut seen = SidecarStamps::default();
    let check = lib.check_xmp_sidecars(Some(&selects), &mut seen).unwrap();
    assert_eq!((check.checked, check.changed), (1, vec![ids[1].clone()]));
}

/// G60 (Codex on #451): the photographs one check found are marked in one
/// transaction: either every one of them is marked or none is, so the
/// session bar never shows half of what one check found.
#[test]
fn one_check_marks_its_photographs_in_one_transaction() {
    let d = tempfile::tempdir().unwrap();
    let (lib, ids, paths) = session(d.path(), &["A.ARW", "B.ARW", "C.ARW", "D.ARW"]);
    rated_and_written(&lib, &ids);
    for path in &paths {
        fs::write(path.with_extension("xmp"), "another program").unwrap();
    }
    let mut seen = SidecarStamps::default();
    let check = lib.check_xmp_sidecars(None, &mut seen).unwrap();
    assert_eq!(check.changed, ids);
    let conflicting = |lib: &Library| {
        lib.xmp_unsynced()
            .unwrap()
            .into_iter()
            .filter(|e| e.problem == Some(XmpProblem::ChangedElsewhere))
            .count()
    };
    assert_eq!(conflicting(&lib), 0, "in sync until marked");

    // The second of four marks fails, as a full disk would fail it: the
    // first is made, the three after it are never reached. With a commit per
    // photograph the first would be marked.
    let marks = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = marks.clone();
    lib.fail_when_marking(Box::new(move || {
        if count.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 1 {
            anyhow::bail!("injected write failure")
        }
        Ok(())
    }));
    assert!(lib.mark_changed_elsewhere(&check.changed).is_err());
    assert_eq!(conflicting(&lib), 0, "none marked: the check rolled back");
    assert_eq!(lib.summary().unwrap().xmp_pending, 0);

    // Without the failure the same check marks all four.
    let lib = Library::open(&lib.directory).unwrap();
    assert_eq!(lib.mark_changed_elsewhere(&check.changed).unwrap(), 4);
    assert_eq!(conflicting(&lib), 4);
    assert_eq!(lib.summary().unwrap().xmp_pending, 4);
    // The photographs themselves are never written.
    for (path, name) in paths.iter().zip(["A.ARW", "B.ARW", "C.ARW", "D.ARW"]) {
        assert_eq!(fs::read(path).unwrap(), format!("raw {name}").into_bytes());
    }
}

#[test]
fn only_what_is_still_changed_elsewhere_is_marked() {
    let d = tempfile::tempdir().unwrap();
    let (lib, ids, paths) = session(d.path(), &["A.ARW", "B.ARW", "C.ARW", "C.JPG"]);
    rated_and_written(&lib, &ids[..2]);
    let a = paths[0].with_extension("xmp");
    let written = fs::read(&a).unwrap();
    fs::write(&a, "another program").unwrap();
    fs::write(paths[1].with_extension("xmp"), "another program").unwrap();
    fs::write(paths[2].with_extension("xmp"), "another program").unwrap();
    let mut seen = SidecarStamps::default();
    let check = lib.check_xmp_sidecars(None, &mut seen).unwrap();
    // C.xmp is the RAW's (its JPEG has its own): one written there by
    // another program is a change to review for C.ARW.
    assert_eq!(
        check.changed,
        [ids[0].clone(), ids[1].clone(), ids[2].clone()]
    );
    // Meanwhile A's sidecar is put back and B's photograph goes offline:
    // neither is a sidecar to review now.
    fs::write(&a, written).unwrap();
    fs::remove_file(&paths[1]).unwrap();
    assert_eq!(lib.mark_changed_elsewhere(&check.changed).unwrap(), 1);
    assert_eq!(lib.summary().unwrap().xmp_pending, 1);
}

/// Synthetic catalog timing only: 5,000 invented photos and changed sidecars,
/// with a warm file cache. Setup and the sidecar scan are outside the timer.
/// Run explicitly with --ignored --nocapture; no speed gate or UI claim.
#[test]
#[ignore = "synthetic 5,000-photo marking timing"]
fn time_marking_five_thousand_changed_sidecars() {
    let temp = tempfile::tempdir().unwrap();
    let names: Vec<_> = (0..5000).map(|i| format!("{i:04}.ARW")).collect();
    let names: Vec<_> = names.iter().map(String::as_str).collect();
    let (lib, ids, paths) = session(temp.path(), &names);
    for id in &ids {
        lib.sync_xmp(id).unwrap();
    }
    for path in &paths {
        fs::write(path.with_extension("xmp"), "another program").unwrap();
    }
    let check = lib
        .check_xmp_sidecars(None, &mut SidecarStamps::default())
        .unwrap();
    assert_eq!(check.changed.len(), 5000);
    let conn = rusqlite::Connection::open(lib.directory.join("session.sqlite")).unwrap();
    for run in 1..=3 {
        conn.execute("UPDATE metadata SET xmp_status='synced'", [])
            .unwrap();
        let start = std::time::Instant::now();
        let marked = lib.mark_changed_elsewhere(&check.changed).unwrap();
        let elapsed = start.elapsed();
        assert_eq!(marked, 5000);
        eprintln!(
            "synthetic catalog marking: run={run} photos={marked} elapsed_ms={:.3}",
            elapsed.as_secs_f64() * 1000.0
        );
    }
}

/// Rates a photograph 4 and has its sidecar write stop between the publish
/// and the commit of its digest, as a kill there would; the library is
/// opened again as after the relaunch.
fn killed_after_publish(dir: &Path, rated_before: bool) -> (Library, String, PathBuf) {
    let (lib, ids, paths) = session(dir, &["A.ARW"]);
    if rated_before {
        rated_and_written(&lib, &ids);
    }
    let mut meta = lib.metadata(&ids[0]).unwrap();
    meta.rating = 4;
    lib.set_metadata(&ids[0], &meta).unwrap();
    lib.crash_after_next_xmp_publish();
    assert!(lib.sync_xmp(&ids[0]).is_err());
    let sidecar = paths[0].with_extension("xmp");
    let xmp = fs::read_to_string(&sidecar).unwrap();
    assert_eq!(rawtonic_metadata::read_xmp(&xmp).unwrap().0.rating, 4);
    let directory = lib.directory.clone();
    drop(lib);
    (Library::open(&directory).unwrap(), ids[0].clone(), sidecar)
}

/// G66 "XMP digest window" (KT kill runs: 4/20 flagged): the sidecar the
/// library published just before a kill is its own, not another program's.
#[test]
fn a_sidecar_published_just_before_a_kill_is_the_library_s_own() {
    for rated_before in [false, true] {
        let d = tempfile::tempdir().unwrap();
        let (lib, id, sidecar) = killed_after_publish(d.path(), rated_before);
        assert_eq!(problems(&lib), [(sidecar.with_extension("ARW"), None)]);
        let retry = lib.write_pending_xmp().unwrap();
        assert_eq!(
            (retry.written, retry.unsaved),
            (1, vec![]),
            "{rated_before}"
        );
        assert_eq!(lib.summary().unwrap().xmp_pending, 0);
        let check = lib
            .check_xmp_sidecars(None, &mut SidecarStamps::default())
            .unwrap();
        assert!(check.changed.is_empty());
        let xmp = fs::read_to_string(&sidecar).unwrap();
        assert_eq!(rawtonic_metadata::read_xmp(&xmp).unwrap().0.rating, 4);
        assert_eq!(lib.metadata(&id).unwrap().rating, 4);
    }
}

/// The same kill, then another program edits the sidecar before the
/// relaunch: matching neither digest, it stays a change elsewhere and is
/// never replaced.
#[test]
fn a_sidecar_edited_elsewhere_after_that_kill_stays_flagged() {
    for rated_before in [false, true] {
        let d = tempfile::tempdir().unwrap();
        let (lib, id, sidecar) = killed_after_publish(d.path(), rated_before);
        let other = fs::read_to_string(&sidecar)
            .unwrap()
            .replace("xmp:Rating=\"4\"", "xmp:Rating=\"1\"");
        assert!(other.contains("xmp:Rating=\"1\""), "{other}");
        fs::write(&sidecar, &other).unwrap();
        let retry = lib.write_pending_xmp().unwrap();
        assert_eq!(retry.written, 0);
        assert_eq!(retry.unsaved.len(), 1);
        assert_eq!(retry.unsaved[0].problem, XmpProblem::ChangedElsewhere);
        assert!(lib.sync_xmp(&id).is_err());
        assert_eq!(fs::read_to_string(&sidecar).unwrap(), other);
        assert_eq!(lib.summary().unwrap().xmp_pending, 1);
    }
}

/// The background check looks at photographs in sync. One whose sidecar
/// another connection is writing at that moment (published, digest not yet
/// committed; here a cut-off publish with the row put back in sync) is not
/// taken for a change elsewhere; a real change still is.
#[test]
fn the_background_check_accepts_a_sidecar_being_published() {
    let d = tempfile::tempdir().unwrap();
    let (lib, id, sidecar) = killed_after_publish(d.path(), true);
    let db = rusqlite::Connection::open(lib.directory.join("session.sqlite")).unwrap();
    db.execute(
        "UPDATE metadata SET xmp_status='synced' WHERE asset_id=?",
        [&id],
    )
    .unwrap();
    let mut seen = SidecarStamps::default();
    assert!(
        lib.check_xmp_sidecars(None, &mut seen)
            .unwrap()
            .changed
            .is_empty()
    );
    let mut text = fs::read_to_string(&sidecar).unwrap();
    text.push(' ');
    fs::write(&sidecar, text).unwrap();
    assert_eq!(
        lib.check_xmp_sidecars(None, &mut seen).unwrap().changed,
        [id]
    );
}

/// Schema 23 adds the publishing digest to a library made before it.
#[test]
fn a_library_of_schema_22_takes_the_publishing_digest() {
    let d = tempfile::tempdir().unwrap();
    let (lib, ids, _) = session(d.path(), &["A.ARW"]);
    let directory = lib.directory.clone();
    drop(lib);
    let db = rusqlite::Connection::open(directory.join("session.sqlite")).unwrap();
    db.execute_batch(include_str!("undo_0023.sql")).unwrap();
    drop(db);
    let lib = Library::open(&directory).unwrap();
    rated_and_written(&lib, &ids);
    let mut meta = lib.metadata(&ids[0]).unwrap();
    meta.rating = 5;
    lib.set_metadata(&ids[0], &meta).unwrap();
    lib.crash_after_next_xmp_publish();
    assert!(lib.sync_xmp(&ids[0]).is_err());
    let sidecar = lib.asset(&ids[0]).unwrap().path.with_extension("xmp");
    let retry = lib.write_pending_xmp().unwrap();
    assert_eq!((retry.written, retry.unsaved), (1, vec![]));
    let xmp = fs::read_to_string(&sidecar).unwrap();
    assert_eq!(rawtonic_metadata::read_xmp(&xmp).unwrap().0.rating, 5);
}

#[cfg(target_os = "macos")]
const ENOTSUP: i32 = 45;
#[cfg(all(unix, not(target_os = "macos")))]
const ENOTSUP: i32 = 95;

/// A volume without an exclusive rename and hard links (exFAT on macOS),
/// for the next sidecar published.
#[cfg(unix)]
fn on_exfat() {
    rawtonic_fs::test_hooks::RENAME.set(Some(ENOTSUP));
    rawtonic_fs::test_hooks::LINK.set(Some(ENOTSUP));
}

#[cfg(unix)]
fn rated(dir: &Path) -> (Library, String, PathBuf) {
    let (lib, ids, paths) = session(dir, &["A.ARW"]);
    let mut meta = lib.metadata(&ids[0]).unwrap();
    meta.rating = 4;
    lib.set_metadata(&ids[0], &meta).unwrap();
    (lib, ids[0].clone(), paths[0].with_extension("xmp"))
}

#[cfg(unix)]
fn rating_in(xmp: &Path) -> i32 {
    let packet = fs::read_to_string(xmp).unwrap();
    i32::from(rawtonic_metadata::read_xmp(&packet).unwrap().0.rating)
}

/// Versions up to beta.6 could not create an XMP file on exFAT: the
/// photograph stayed pending with its digest announced. The write at the
/// next open gives it one.
#[cfg(unix)]
#[test]
fn a_photograph_an_earlier_version_left_pending_on_exfat_gets_its_xmp() {
    let d = tempfile::tempdir().unwrap();
    let (lib, id, xmp) = rated(d.path());
    on_exfat();
    rawtonic_fs::test_hooks::CLAIM.set(Some(ENOTSUP));
    assert!(lib.sync_xmp(&id).is_err(), "as the earlier version failed");
    assert!(!xmp.exists());
    assert_eq!(lib.summary().unwrap().xmp_pending, 1);
    let lib = Library::open(&lib.directory).unwrap();
    on_exfat();
    assert_eq!(lib.write_pending_xmp().unwrap().written, 1);
    assert_eq!(lib.summary().unwrap().xmp_pending, 0);
    assert_eq!(rating_in(&xmp), 4);
}

/// A write that failed before it created anything (a full drive) leaves the
/// digest announced. An empty XMP file found there afterwards can be another
/// program's, about to be filled: it is left alone until the photographer
/// decides, as is the placeholder a crash of ours left, which looks the same.
#[cfg(unix)]
#[test]
fn an_empty_xmp_found_after_a_failed_first_write_is_not_replaced() {
    let d = tempfile::tempdir().unwrap();
    let (lib, id, xmp) = rated(d.path());
    on_exfat();
    rawtonic_fs::test_hooks::CLAIM.set(Some(28));
    assert!(lib.sync_xmp(&id).is_err());
    assert!(!xmp.exists());
    fs::write(&xmp, "").unwrap();
    let lib = Library::open(&lib.directory).unwrap();
    let retry = lib.write_pending_xmp().unwrap();
    assert_eq!(retry.written, 0);
    assert_eq!(retry.unsaved[0].problem, XmpProblem::ChangedElsewhere);
    assert!(lib.sync_xmp(&id).is_err());
    assert_eq!(fs::read(&xmp).unwrap(), b"");
    // Use XMP takes nothing from it; Keep library writes it.
    assert!(lib.use_xmp(&id).is_err());
    assert_eq!(lib.metadata(&id).unwrap().rating, 4);
    lib.keep_library_xmp(&id).unwrap();
    assert_eq!(rating_in(&xmp), 4);
    assert_eq!(lib.summary().unwrap().xmp_pending, 0);
}

/// An empty XMP file the library never announced is somebody else's (being
/// written, perhaps): left alone until the photographer decides.
#[cfg(unix)]
#[test]
fn an_empty_xmp_of_another_program_is_left_until_the_library_is_kept() {
    let d = tempfile::tempdir().unwrap();
    let (lib, id, xmp) = rated(d.path());
    fs::write(&xmp, "").unwrap();
    let retry = lib.write_pending_xmp().unwrap();
    assert_eq!(retry.unsaved[0].problem, XmpProblem::ChangedElsewhere);
    assert!(lib.sync_xmp(&id).is_err());
    assert_eq!(fs::read(&xmp).unwrap(), b"");
    lib.keep_library_xmp(&id).unwrap();
    assert_eq!(rating_in(&xmp), 4);
}

/// A photograph beside an empty XMP file is added like one without any.
#[test]
fn a_photograph_with_an_empty_xmp_is_added() {
    let d = tempfile::tempdir().unwrap();
    let (lib, _, _) = session(d.path(), &[]);
    let photo = lib.directory.join("Capture/A.ARW");
    fs::write(&photo, "raw A").unwrap();
    fs::write(photo.with_extension("xmp"), "").unwrap();
    assert_eq!(lib.add_files(&[photo]).unwrap().added.len(), 1);
}
