//! Consistent database snapshots and remapping for complete library copies.
//! File copying/verification is owned by ingest; these methods affect only
//! the destination database, never the live source.
use crate::CatalogError;
use crate::error::ensure;
use crate::{
    Library, Manifest, SCHEMA_VERSION, layout::database_name, layout::manifest_name,
    portable_relative,
};
use anyhow::Result;
use rawtonic_metadata::photo_ref::PhotoRef;
use rusqlite::params;
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
};

/// Where a resource reference that `Library::rewrite_resources` passes on is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResourceUse<'a> {
    /// The photograph whose edit holds it (recipes, versions, masks).
    pub owner: Option<&'a Path>,
    /// Used by what a photograph shows now: a version's current recipe (its
    /// head), a version's state or a mask. Not: undo history, presets,
    /// styles, export recipes.
    pub current: bool,
}

impl Library {
    pub fn snapshot_from(source: &Path, folder: &Path) -> Result<Library, CatalogError> {
        let manifest_path = crate::layout::LibraryLayout::at(source)
            .map(|layout| layout.manifest())
            .unwrap_or_else(|| source.join(crate::layout::CATALOG_MANIFEST));
        let manifest: Manifest = serde_json::from_slice(&fs::read(manifest_path)?)?;
        ensure!(
            manifest.schema_version == SCHEMA_VERSION,
            "Unsupported manifest version"
        );
        crate::session_folders::validate_manifest(&manifest)?;
        let source_db = source.join(database_name(manifest.mode));
        ensure!(
            !fs::symlink_metadata(&source_db)?.file_type().is_symlink(),
            "Library database cannot be a symlink"
        );
        // Do not migrate, configure or checkpoint the source database.
        let conn = rusqlite::Connection::open_with_flags(
            source_db,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        let database = folder.join(database_name(manifest.mode));
        ensure!(!database.exists(), "Snapshot destination already exists");
        // VACUUM INTO takes a consistent SQLite read snapshot, including WAL.
        conn.execute("VACUUM INTO ?", [database.to_string_lossy().as_ref()])?;
        fs::write(
            folder.join(manifest_name(manifest.mode)),
            serde_json::to_vec_pretty(&manifest)?,
        )?;
        Library::open(folder)
    }

    pub fn check_integrity(&self) -> Result<(), CatalogError> {
        let result: String = self
            .conn
            .query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
        ensure!(result == "ok", "Library integrity check failed: {result}");
        let mut statement = self.conn.prepare("PRAGMA foreign_key_check")?;
        ensure!(
            statement.query([])?.next()?.is_none(),
            "Library contains broken database references"
        );
        Ok(())
    }

    /// All recipe versions, including undo history, virtual copies and presets.
    pub fn rewrite_resources(
        &self,
        mut rewrite: impl FnMut(&str, ResourceUse<'_>) -> Result<String>,
    ) -> Result<(), CatalogError> {
        let tx = self.conn.unchecked_transaction()?;
        for (table, key, column, current) in [
            (
                "recipes",
                "id",
                "payload",
                "EXISTS(SELECT 1 FROM versions v WHERE v.head=recipes.id)",
            ),
            ("versions", "id", "legacy_state", "1"),
            ("presets", "id", "recipe_json", "0"),
            ("styles", "id", "recipe_json", "0"),
            ("export_recipes", "id", "recipe_json", "0"),
            ("masks", "id", "vector_json", "1"),
            ("snapshots", "key", "adjustments", "0"),
        ] {
            let values: Vec<(String, String, bool)> = tx
                .prepare(&format!(
                    "SELECT CAST({key} AS TEXT), {column}, {current} FROM {table}
                     WHERE {column} IS NOT NULL"
                ))?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<rusqlite::Result<_>>()?;
            for (id, text, current) in values {
                let owner_query = match table {
                    "recipes" => Some(
                        "SELECT v.asset_id FROM recipes r JOIN versions v ON r.version_id=v.id WHERE r.id=?",
                    ),
                    "versions" => Some("SELECT asset_id FROM versions WHERE id=?"),
                    "snapshots" => Some(
                        "SELECT v.asset_id FROM snapshots s JOIN versions v ON s.version_id=v.id WHERE s.key=?",
                    ),
                    "masks" => Some(
                        "SELECT v.asset_id FROM masks m JOIN versions v ON m.version_id=v.id WHERE m.id=?",
                    ),
                    _ => None,
                };
                let owner = owner_query
                    .map(|sql| -> Result<PathBuf> {
                        let asset: String = tx.query_row(sql, [&id], |r| r.get(0))?;
                        Ok(self.asset(&asset)?.path)
                    })
                    .transpose()?;
                let mut value: Value = serde_json::from_str(&text)?;
                let mut error = None;
                rawtonic_metadata::resources::visit(&mut value, &mut |path| {
                    if path.is_empty() || error.is_some() {
                        return;
                    }
                    let used = ResourceUse {
                        owner: owner.as_deref(),
                        current,
                    };
                    match rewrite(path, used) {
                        Ok(next) => *path = next,
                        Err(e) => error = Some(e),
                    }
                });
                if let Some(e) = error {
                    return Err(e.into());
                }
                tx.execute(
                    &format!("UPDATE {table} SET {column}=? WHERE {key}=?"),
                    params![serde_json::to_string(&value)?, id],
                )?;
            }
        }
        let rasters: Vec<(String, String)> = tx
            .prepare("SELECT id,raster_path FROM masks WHERE raster_path IS NOT NULL")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        for (id, path) in rasters {
            tx.execute(
                "UPDATE masks SET raster_path=? WHERE id=?",
                params![
                    rewrite(
                        &path,
                        ResourceUse {
                            owner: None,
                            current: true
                        }
                    )?,
                    id
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn internalize_assets(&self, paths: &[(String, PathBuf)]) -> Result<(), CatalogError> {
        let tx = self.conn.unchecked_transaction()?;
        for (id, relative) in paths {
            // `relative` is a native path (the copied file's place below the
            // library folder): it becomes the stored form once, here, and
            // that form is what the row holds.
            let stored = portable_relative(relative)?;
            ensure!(
                self.directory.join(relative).is_file(),
                "Copied original missing: {}",
                relative.display()
            );
            tx.execute(
                "UPDATE assets SET root_id='session',rel_path=?,missing=0 WHERE id=?",
                params![stored, id],
            )?;
        }
        // External folders nothing is in any more (all of them for a
        // complete copy; an exported catalog keeps those it refers to).
        tx.execute(
            "DELETE FROM roots WHERE external=1 AND id NOT IN (SELECT root_id FROM assets)",
            [],
        )?;
        // These are queued jobs/undoable filesystem operations of the source,
        // not edit history. Replaying them on another computer is invalid.
        tx.execute("DELETE FROM tasks", [])?;
        tx.execute("DELETE FROM file_ops_log", [])?;
        // A copy does not watch the source's hot folder: two libraries
        // would take the same captures.
        tx.execute("DELETE FROM hot_folder", [])?;
        tx.execute("DELETE FROM hot_folder_files", [])?;
        tx.commit()?;
        Ok(())
    }

    /// Emit the snapshot's authoritative states, including offline copies,
    /// beside the photographs inside the library folder.
    pub fn write_portable_sidecars(&self) -> Result<(), CatalogError> {
        for asset in self.assets(None)? {
            // Photographs referenced outside the library (a catalog exported
            // by reference) keep the sidecars beside their files untouched.
            // Nor do photographs without their file here (edits only).
            if !asset.path.starts_with(&self.directory) || !asset.path.is_file() {
                continue;
            }
            let photo = PhotoRef::of_path(&asset.path, None);
            // A photograph never edited whose metadata is only the file's
            // own (its camera's rating) has nothing of the library's to
            // carry: a sidecar would be adopted on opening as the library's
            // metadata, and its XMP marked as not updated (notes: G39).
            let carries = !self.is_untouched(&asset.id)?
                || !self
                    .snapshots(&self.primary_version(&asset.id)?)?
                    .is_empty();
            if carries && let Some(state) = self.editor_state(&asset.id)? {
                write_portable_sidecar(&photo.sidecar_path(), state, &self.directory)?;
            }
            for copy in self.copies(&asset.id)? {
                if let Some(state) = self.copy_state(&asset.id, &copy)? {
                    write_portable_sidecar(
                        &photo.with_copy(Some(&copy)).sidecar_path(),
                        state,
                        &self.directory,
                    )?;
                }
            }
        }
        Ok(())
    }
}

fn write_portable_sidecar(
    path: &Path,
    mut state: Value,
    directory: &Path,
) -> Result<(), CatalogError> {
    let current = rawtonic_fs::read_optional(path)?;
    if let Some(previous) = current
        .as_deref()
        .and_then(|bytes| serde_json::from_slice(bytes).ok())
    {
        rawtonic_metadata::sidecars::keep_editor_extensions(&previous, &mut state);
    }
    rawtonic_metadata::resources::visit_sidecar_recipes(&mut state, |recipe| {
        rawtonic_metadata::resources::localize(recipe, directory);
    });
    ensure!(
        rawtonic_fs::write_if_unchanged(path, current.as_deref(), &serde_json::to_vec(&state)?)?,
        "Editor sidecar changed while publishing the copy"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn portable_sidecar_keeps_extensions_in_the_copied_file() {
        let dir = tempfile::tempdir().unwrap();
        let sidecar = dir.path().join("photo.jpg.rrdata");
        let foreign = json!({"lutPath": "rawtonic-resource:resources/foreign.cube"});
        let previous = json!({"adjustments": {"exposure": 1}, "otherEditor": foreign});
        rawtonic_fs::atomic_write(&sidecar, serde_json::to_vec(&previous).unwrap()).unwrap();

        let state = json!({"version": 1, "rating": 0, "adjustments": {"exposure": 2}});
        write_portable_sidecar(&sidecar, state, dir.path()).unwrap();

        let written: Value = serde_json::from_slice(&fs::read(&sidecar).unwrap()).unwrap();
        assert_eq!(written["otherEditor"], foreign);
        assert_eq!(written["adjustments"]["exposure"], 2);
    }
}
