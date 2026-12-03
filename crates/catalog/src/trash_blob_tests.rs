use std::{
    ffi::{CStr, c_int, c_uint, c_void},
    path::{Path, PathBuf},
    ptr,
};

use rusqlite::ffi;
use serde_json::{Value, json};

use crate::{BLOB_MIN_LEN, Library, Mode};

fn add_photo(lib: &Library, relative: &str) -> (PathBuf, String) {
    let path = lib.directory.join(relative);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    rawtonic_fs::atomic_write(&path, relative.as_bytes()).unwrap();
    let asset = lib.add_asset(&path).unwrap();
    (path, lib.primary_version(&asset.id).unwrap())
}

fn recipe(blob: &str) -> Value {
    json!({"schema_version": 1, "blob": blob})
}

#[derive(Default)]
struct Steps {
    blobs: i64,
    total: i64,
}

unsafe extern "C" fn count_steps(
    _: c_uint,
    context: *mut c_void,
    statement: *mut c_void,
    _: *mut c_void,
) -> c_int {
    let statement = statement.cast::<ffi::sqlite3_stmt>();
    // SAFETY: PROFILE supplies a live statement and our exclusive counter.
    let (sql, steps, counts) = unsafe {
        (
            CStr::from_ptr(ffi::sqlite3_sql(statement)).to_bytes(),
            ffi::sqlite3_stmt_status(statement, ffi::SQLITE_STMTSTATUS_VM_STEP, 1),
            &mut *context.cast::<Steps>(),
        )
    };
    counts.total += i64::from(steps);
    if [b"recipe_blob".as_slice(), b"snapshot_blob_refs"]
        .iter()
        .any(|table| sql.windows(table.len()).any(|word| word == *table))
    {
        counts.blobs += i64::from(steps);
    }
    0
}

fn forget_steps(lib: &Library, path: &Path) -> Steps {
    let mut counts = Steps::default();
    // SAFETY: We run on this connection's thread and unregister before the
    // counter goes out of scope or the result is unwrapped.
    let result = unsafe {
        let conn = lib.conn.handle();
        ffi::sqlite3_trace_v2(
            conn,
            ffi::SQLITE_TRACE_PROFILE,
            Some(count_steps),
            ptr::addr_of_mut!(counts).cast(),
        );
        let result = lib.forget_at(path);
        ffi::sqlite3_trace_v2(conn, 0, None, ptr::null_mut());
        result
    };
    assert_eq!(result.unwrap(), 1);
    counts
}

fn steps_for_one_entry(photos: usize) -> Steps {
    let dir = tempfile::tempdir().unwrap();
    let lib = Library::create(&dir.path().join("Job"), "Job", Mode::Session).unwrap();
    for n in 0..photos {
        let folder = if n == photos / 2 { "Trash" } else { "Capture" };
        let (_, version) = add_photo(&lib, &format!("{folder}/{n}.ARW"));
        lib.save_recipe(
            &version,
            &recipe(&format!("{n:04}{}", "x".repeat(BLOB_MIN_LEN))),
            None,
        )
        .unwrap();
    }
    forget_steps(
        &lib,
        &lib.directory.join(format!("Trash/{}.ARW", photos / 2)),
    )
}

#[test]
fn forgetting_one_trash_entry_only_checks_its_blobs() {
    let small = steps_for_one_entry(20);
    let large = steps_for_one_entry(800);
    eprintln!(
        "blob SQL: {} / {} steps; all forget_at SQL: {} / {} steps (20 / 800 photos)",
        small.blobs, large.blobs, small.total, large.total
    );
    assert!(small.blobs > 0);
    assert!(
        large.blobs < small.blobs + 100,
        "blob SQL: {} steps at 20 photos, {} at 800",
        small.blobs,
        large.blobs
    );
}

fn blob_count(lib: &Library) -> i64 {
    lib.conn
        .query_row("SELECT count(*) FROM recipe_blobs", [], |row| row.get(0))
        .unwrap()
}

#[test]
fn forgetting_a_trash_folder_prunes_history_and_copies_but_keeps_shared_blobs() {
    let dir = tempfile::tempdir().unwrap();
    let lib = Library::create(&dir.path().join("Job"), "Job", Mode::Session).unwrap();
    let (first, first_version) = add_photo(&lib, "Trash/Batch/first.ARW");
    let (_, second_version) = add_photo(&lib, "Trash/Batch/second.ARW");
    let (kept, kept_version) = add_photo(&lib, "Capture/kept.ARW");
    let history = recipe(&"h".repeat(BLOB_MIN_LEN));
    let in_recipes = recipe(&"r".repeat(BLOB_MIN_LEN));
    let in_snapshots = recipe(&"s".repeat(BLOB_MIN_LEN));
    let in_folder = recipe(&"f".repeat(BLOB_MIN_LEN));
    let in_copy = recipe(&"c".repeat(BLOB_MIN_LEN));

    for payload in [&history, &in_snapshots, &in_folder] {
        lib.save_recipe(&first_version, payload, None).unwrap();
    }
    lib.add_snapshot(
        &first_version,
        "Shared with kept recipe",
        in_recipes.clone(),
    )
    .unwrap();
    lib.save_recipe(&second_version, &in_folder, None).unwrap();
    let first_id = lib.asset_at(&first).unwrap().unwrap().id;
    lib.save_copy_state(&first_id, "a123bc", &json!({}))
        .unwrap();
    let copy = lib.version_for(&first_id, Some("a123bc")).unwrap().unwrap();
    lib.add_snapshot(&copy, "Copy only", in_copy).unwrap();
    lib.save_recipe(&kept_version, &in_recipes, None).unwrap();
    let snapshot = lib
        .add_snapshot(&kept_version, "Shared with deleted recipe", in_snapshots)
        .unwrap();
    assert_eq!(blob_count(&lib), 5);

    let batch = first.parent().unwrap();
    assert_eq!(lib.forget_at(batch).unwrap(), 2);
    assert_eq!(lib.forget_at(batch).unwrap(), 0);
    assert_eq!(blob_count(&lib), 2);
    assert_eq!(lib.recipe(&kept_version).unwrap(), Some(in_recipes));
    assert_eq!(
        lib.snapshots(&kept_version).unwrap(),
        vec![snapshot.clone()]
    );
    lib.delete_snapshot(&kept_version, &snapshot.id).unwrap();
    assert_eq!(blob_count(&lib), 1);
    assert_eq!(lib.forget_at(&kept).unwrap(), 1);
    assert_eq!(blob_count(&lib), 0);
}

#[test]
fn blob_cleanup_failure_rolls_back_forget_at() {
    let dir = tempfile::tempdir().unwrap();
    let lib = Library::create(&dir.path().join("Job"), "Job", Mode::Session).unwrap();
    let (photo, version) = add_photo(&lib, "Trash/failed.ARW");
    let payload = recipe(&"x".repeat(BLOB_MIN_LEN));
    lib.save_recipe(&version, &payload, None).unwrap();
    lib.conn
        .execute_batch(
            "CREATE TEMP TRIGGER fail_blob_delete BEFORE DELETE ON recipe_blobs
             BEGIN SELECT RAISE(ABORT, 'injected blob deletion failure'); END;",
        )
        .unwrap();

    let err = lib.forget_at(&photo).unwrap_err();
    assert!(format!("{err:#}").contains("injected blob deletion failure"));
    assert!(lib.asset_at(&photo).unwrap().is_some());
    assert_eq!(lib.recipe(&version).unwrap(), Some(payload));
    assert_eq!(blob_count(&lib), 1);
    lib.conn
        .execute_batch("DROP TRIGGER fail_blob_delete")
        .unwrap();
    assert_eq!(lib.forget_at(&photo).unwrap(), 1);
    assert_eq!(blob_count(&lib), 0);
}
