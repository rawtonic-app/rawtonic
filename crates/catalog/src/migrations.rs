//! The library database's schema: every migration in one table and the one
//! runner that applies them. A new library is migrated from schema 0, an
//! older one from its `user_version`, both by the same steps, so a new and
//! an upgraded library cannot drift apart (`tests/migration_fixtures.rs`).
//!
//! Adding a schema: write `migrations/NNNN.sql` (ending with
//! `PRAGMA user_version=NNNN;`) and add one `Migration` line to `MIGRATIONS`.
use crate::error::ensure;
use anyhow::Result;
use rusqlite::{Connection, TransactionBehavior};

/// One schema step: from `version - 1` to `version`.
pub(crate) struct Migration {
    pub version: u32,
    /// Columns added before the script, each only where it is missing, so
    /// the step can run again on a library a test took back to an older
    /// schema (`tests/undo_*.sql`).
    pub columns: Option<(&'static str, &'static [(&'static str, &'static str)])>,
    pub script: &'static str,
}

impl Migration {
    const fn sql(version: u32, script: &'static str) -> Self {
        Self {
            version,
            columns: None,
            script,
        }
    }

    const fn with_columns(
        version: u32,
        table: &'static str,
        columns: &'static [(&'static str, &'static str)],
        script: &'static str,
    ) -> Self {
        Self {
            version,
            columns: Some((table, columns)),
            script,
        }
    }
}

pub(crate) const MIGRATIONS: &[Migration] = &[
    Migration::sql(1, include_str!("../migrations/0001.sql")),
    Migration::sql(2, include_str!("../migrations/0002.sql")),
    Migration::sql(3, include_str!("../migrations/0003.sql")),
    Migration::sql(4, include_str!("../migrations/0004.sql")),
    Migration::sql(5, include_str!("../migrations/0005.sql")),
    Migration::sql(6, include_str!("../migrations/0006.sql")),
    Migration::sql(7, include_str!("../migrations/0007.sql")),
    Migration::sql(8, include_str!("../migrations/0008.sql")),
    Migration::sql(9, include_str!("../migrations/0009.sql")),
    Migration::sql(10, include_str!("../migrations/0010.sql")),
    Migration::sql(11, include_str!("../migrations/0011.sql")),
    Migration::sql(12, include_str!("../migrations/0012.sql")),
    Migration::sql(13, include_str!("../migrations/0013.sql")),
    Migration::sql(14, include_str!("../migrations/0014.sql")),
    Migration::sql(15, include_str!("../migrations/0015.sql")),
    Migration::sql(16, include_str!("../migrations/0016.sql")),
    Migration::sql(17, include_str!("../migrations/0017.sql")),
    Migration::sql(18, include_str!("../migrations/0018.sql")),
    Migration::sql(19, include_str!("../migrations/0019.sql")),
    Migration::sql(20, include_str!("../migrations/0020.sql")),
    Migration::sql(21, include_str!("../migrations/0021.sql")),
    // Burst and bracket facts of `assets`.
    Migration::with_columns(
        22,
        "assets",
        &[
            ("exposure_mode", "INTEGER"),
            ("exposure_bias", "REAL"),
            ("sequence", "INTEGER"),
        ],
        include_str!("../migrations/0022.sql"),
    ),
    // The digest of the XMP sidecar being published, in `metadata`.
    Migration::with_columns(
        23,
        "metadata",
        &[("xmp_publishing", "TEXT")],
        include_str!("../migrations/0023.sql"),
    ),
    Migration::sql(24, include_str!("../migrations/0024.sql")),
    Migration::sql(25, include_str!("../migrations/0025.sql")),
    // The older-AI-Denoise-version fact of recipes saved before version 4.
    Migration::sql(26, include_str!("../migrations/0026.sql")),
    // The corrected capture time the XMP sidecar holds, in `metadata`.
    Migration::with_columns(
        27,
        "metadata",
        &[("xmp_capture", "TEXT")],
        include_str!("../migrations/0027.sql"),
    ),
    // The capture time's fraction and offset in the facts of `assets`.
    Migration::with_columns(
        28,
        "assets",
        &[("capture_subsec", "TEXT"), ("capture_offset", "TEXT")],
        include_str!("../migrations/0028.sql"),
    ),
    // Keywords without photographs, kept until deleted.
    Migration::sql(29, include_str!("../migrations/0029.sql")),
    // Assisted culling's scores and the photographer's dismissals.
    Migration::sql(30, include_str!("../migrations/0030.sql")),
    // What an import from another editor last wrote to each version.
    Migration::sql(31, include_str!("../migrations/0031.sql")),
    // The lens name an import from another editor gave each photograph.
    Migration::with_columns(
        32,
        "assets",
        &[("lens_import", "TEXT")],
        include_str!("../migrations/0032.sql"),
    ),
    Migration::sql(33, include_str!("../migrations/0033.sql")),
    // The camera naming the photographs' make and model follow.
    Migration::sql(34, include_str!("../migrations/0034.sql")),
    // A virtual copy's own flag.
    Migration::with_columns(
        35,
        "versions",
        &[(
            "flag",
            "INTEGER NOT NULL DEFAULT 0 CHECK(flag BETWEEN -1 AND 1)",
        )],
        include_str!("../migrations/0035.sql"),
    ),
    // Virtual copies as album members of their own.
    Migration::with_columns(
        36,
        "collection_assets",
        &[("copy", "TEXT NOT NULL DEFAULT ''")],
        include_str!("../migrations/0036.sql"),
    ),
    // Renders Rawtonic made with generated areas (Edit With), marked for good.
    Migration::with_columns(
        37,
        "assets",
        &[("generated_provenance", "INTEGER NOT NULL DEFAULT 0")],
        include_str!("../migrations/0037.sql"),
    ),
    // The verified sensor layout of each RAW, for Develop while it is offline.
    Migration::sql(38, include_str!("../migrations/0038.sql")),
    // Virtual copies found by an index (the value lists' copy scans).
    Migration::sql(39, include_str!("../migrations/0039.sql")),
    // Photographs without a lens name are read again once (maker-note lens IDs).
    Migration::sql(40, include_str!("../migrations/0040.sql")),
    // The text index's entries changed by key, not by a scan (FTSR1).
    Migration::sql(41, include_str!("../migrations/0041.sql")),
];

/// The newest schema: the last migration's.
pub(crate) const LATEST: u32 = MIGRATIONS[MIGRATIONS.len() - 1].version;

// The table lists schemas 1, 2, … in order, none left out.
const _: () = {
    let mut index = 0;
    while index < MIGRATIONS.len() {
        assert!(MIGRATIONS[index].version as usize == index + 1);
        index += 1;
    }
};

/// Builds the schema of a new library on an empty database.
pub(crate) fn create(conn: &Connection) -> Result<()> {
    let tx = rusqlite::Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
    let version = user_version(&tx)?;
    ensure!(version == 0, "The new library database is not empty");
    apply(&tx, version)?;
    tx.commit()?;
    Ok(())
}

/// Brings an older database up to `LATEST` in one immediate transaction
/// (another connection may be migrating at the same time). Newer databases
/// are refused rather than misread.
pub(crate) fn upgrade(conn: &Connection) -> Result<()> {
    let version = user_version(conn)?;
    ensure!(
        (1..=LATEST).contains(&version),
        "Unsupported database schema {version}; this Rawtonic reads up to {LATEST}"
    );
    if version == LATEST {
        return Ok(());
    }
    let tx = rusqlite::Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
    let version = user_version(&tx)?;
    apply(&tx, version)?;
    tx.commit()?;
    Ok(())
}

fn user_version(conn: &Connection) -> Result<u32> {
    Ok(conn.query_row("PRAGMA user_version", [], |r| r.get(0))?)
}

/// Every migration after schema `from`, in order.
fn apply(conn: &Connection, from: u32) -> Result<()> {
    for migration in MIGRATIONS.iter().filter(|m| m.version > from) {
        if let Some((table, columns)) = migration.columns {
            add_missing_columns(conn, table, columns)?;
        }
        conn.execute_batch(migration.script)?;
    }
    Ok(())
}

/// A migration's new columns, each only where it is missing.
fn add_missing_columns(conn: &Connection, table: &str, add: &[(&str, &str)]) -> Result<()> {
    let columns: Vec<String> = conn
        .prepare(&format!("SELECT name FROM pragma_table_info('{table}')"))?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for (name, kind) in add {
        if !columns.iter().any(|c| c == name) {
            conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {name} {kind}"))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::{Library, Mode};
    use rusqlite::StatementStatus;

    /// Virtual-machine steps (the triggers' included) of changing one
    /// photograph's camera, as the facts pass does, in a library of `count`
    /// photographs, and of removing that photograph.
    fn steps_for_one_photograph(count: usize) -> (i32, i32) {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::create(&dir.path().join("Job"), "Job", Mode::Session).unwrap();
        let capture = lib.directory.join("Capture");
        std::fs::create_dir_all(&capture).unwrap();
        let mut id = String::new();
        for n in 0..count {
            let path = capture.join(format!("DSC{n:05}.ARW"));
            std::fs::write(&path, format!("fixture {n}")).unwrap();
            let asset = lib.add_asset(&path).unwrap();
            if n == count / 2 {
                id = asset.id;
            }
        }
        let mut update = lib
            .conn
            .prepare("UPDATE assets SET make='Maker', camera='Model', lens='Lens' WHERE id=?")
            .unwrap();
        assert_eq!(update.execute([&id]).unwrap(), 1);
        let updated = update.get_status(StatementStatus::VmStep);
        // The removal's triggers alone: the foreign keys' cascades to the
        // photograph's other records are not the index's work.
        lib.conn.execute_batch("PRAGMA foreign_keys=OFF").unwrap();
        let mut delete = lib.conn.prepare("DELETE FROM assets WHERE id=?").unwrap();
        assert_eq!(delete.execute([&id]).unwrap(), 1);
        (updated, delete.get_status(StatementStatus::VmStep))
    }

    /// The text index finds one photograph's entry by key (FTSR1): the work
    /// of changing or removing one photograph does not grow with the
    /// library (it read every entry before schema 41).
    #[test]
    fn one_photographs_index_entry_is_changed_by_key() {
        let (small_update, small_delete) = steps_for_one_photograph(20);
        let (large_update, large_delete) = steps_for_one_photograph(800);
        assert!(
            large_update < small_update + 100,
            "update: {small_update} steps at 20 photographs, {large_update} at 800"
        );
        assert!(
            large_delete < small_delete + 100,
            "delete: {small_delete} steps at 20 photographs, {large_delete} at 800"
        );
    }
}
