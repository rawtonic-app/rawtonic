//! Remove from Library (RFL1, G40): photographs leave the library while
//! their files stay where they are, as Lightroom Classic's Remove from
//! Catalog and Capture One's Remove from Catalog do. Nothing on disk is
//! touched: not the file, its companion JPEG, its `.rrdata` or XMP sidecars.
//!
//! A removed photograph keeps its record (`assets.removed` = 1, schema 43):
//! its edits, versions, virtual copies, albums and keywords stay, hidden
//! from every view of the library (`VISIBLE_ASSETS`, folder listings,
//! counts), so Undo puts it back exactly as it was (`set_removed`). An
//! explicit import of its file (Synchronize Folder offers it as new again,
//! Import or Add Folder) brings it back the same way (`mark_added`); the
//! implicit registration of an edit (`add_asset`) does not.
use crate::CatalogError;
use crate::{Library, resolve_moved};
use rusqlite::{TransactionBehavior, params};
use serde::Serialize;
use std::path::{Path, PathBuf};

/// What [`Library::remove_photos`] did.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
pub struct Removal {
    /// The photographs it removed (asset ids), for Undo.
    pub removed: Vec<String>,
    /// Paths the library cannot hold (outside a session's folder, gone and
    /// never registered, not a photograph): left as they were.
    pub not_in_library: Vec<PathBuf>,
}

impl Library {
    /// Removes the photographs at `paths` from the library, their files
    /// kept. A file the library lists but never registered is registered
    /// first, so it leaves the views too. Already removed photographs are
    /// not counted again. One transaction for all of them.
    pub fn remove_photos(&self, paths: &[PathBuf]) -> Result<Removal, CatalogError> {
        let mut ids = Vec::new();
        let mut not_in_library = Vec::new();
        for path in paths {
            let asset = match self.asset_at(path)? {
                Some(asset) => Some(asset),
                None if path.is_file() => self.add_asset(path).ok(),
                None => None,
            };
            match asset {
                Some(asset) if !ids.contains(&asset.id) => ids.push(asset.id),
                Some(_) => {}
                None => not_in_library.push(path.clone()),
            }
        }
        Ok(Removal {
            removed: self.set_removed(&ids, true)?,
            not_in_library,
        })
    }

    /// Removes (`removed`) or puts back the photographs `ids`: Undo and
    /// Redo of [`Library::remove_photos`]. Returns those that changed, in
    /// the given order; unknown ids are skipped.
    pub fn set_removed(&self, ids: &[String], removed: bool) -> Result<Vec<String>, CatalogError> {
        let tx = rusqlite::Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let mut changed = Vec::new();
        {
            let mut update =
                tx.prepare_cached("UPDATE assets SET removed=?1 WHERE id=?2 AND removed!=?1")?;
            for id in ids {
                if update.execute(params![removed, id])? > 0 {
                    changed.push(id.clone());
                }
            }
        }
        tx.commit()?;
        Ok(changed)
    }

    /// The removed photographs at or below `folder`, as paths relative to
    /// it, so a folder listing leaves their files out. Reads only.
    pub fn removed_below(&self, folder: &Path) -> Result<Vec<PathBuf>, CatalogError> {
        let folder = resolve_moved(folder);
        let mut query = self.conn.prepare(
            "SELECT a.rel_path,r.path,r.external,a.raw_jpeg_pair FROM assets a
             JOIN roots r ON r.id=a.root_id WHERE a.removed=1",
        )?;
        let rows = query.query_map([], |r| {
            Ok((
                self.join_root(r.get(1)?, r.get(2)?, r.get(0)?),
                r.get::<_, Option<String>>(3)?,
            ))
        })?;
        let mut below = Vec::new();
        for row in rows {
            let (path, companion) = row?;
            // Its companion JPEG is part of it (counts leave it out too).
            let companion = companion.and_then(|name| Some(path.parent()?.join(name)));
            for path in std::iter::once(path).chain(companion) {
                if let Ok(relative) = path.strip_prefix(&folder) {
                    below.push(relative.to_path_buf());
                }
            }
        }
        Ok(below)
    }
}
