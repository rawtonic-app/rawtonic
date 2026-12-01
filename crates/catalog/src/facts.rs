//! Capture facts of each photograph (camera, lens, exposure, capture time)
//! as the library's search finds them. The catalog reads no files' EXIF
//! itself: whoever adds a photograph passes what it read
//! (`PlannedAsset::with_facts`; verified ingest does), and a background
//! pass (`fill_facts`) reads the photographs added without them, each file
//! once, with a reader the caller brings (`rawtonic_ingest::capture_facts`
//! in the app and the CLI).
use crate::CatalogError;
use crate::Library;
use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

/// What a photograph's EXIF says about its capture. Empty fields: the file
/// does not say.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureFacts {
    /// Local time as the camera recorded it, `YYYY-MM-DD HH:MM:SS`.
    pub captured: Option<String>,
    /// The fraction of a second beside it (EXIF SubSecTimeOriginal),
    /// digits only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub captured_subsec: Option<String>,
    /// The UTC offset beside it (EXIF OffsetTimeOriginal), `±HH:MM`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub captured_offset: Option<String>,
    pub make: Option<String>,
    /// Camera model.
    pub model: Option<String>,
    pub lens: Option<String>,
    /// Millimetres.
    pub focal_length: Option<f64>,
    /// F-number.
    pub aperture: Option<f64>,
    pub iso: Option<u32>,
    /// Seconds.
    pub exposure: Option<f64>,
    /// The IPTC Digital Source Type the file's own XMP states (a generator
    /// or another editor marked it), as its IPTC code
    /// (`rawtonic_metadata::provenance::source_type_code`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_type: Option<String>,
    /// The rating the camera wrote into the file (1–5): the photograph's
    /// rating while nobody has set its metadata (`write_facts`). Not kept
    /// with the facts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera_rating: Option<u8>,
    /// EXIF ExposureMode: 0 auto, 1 manual, 2 auto bracket (Auto-Stack's
    /// bracket rule, `stacks::auto_groups`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exposure_mode: Option<u8>,
    /// EXIF ExposureBiasValue (EV).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exposure_bias: Option<f64>,
    /// The maker's frame number within a continuous-drive burst (1 for its
    /// first frame), where the reader knows the maker's field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sequence: Option<u32>,
}

impl CaptureFacts {
    /// Values a damaged or odd file gives that no search could mean
    /// (negative or non-finite numbers, overlong text) are dropped.
    fn sanitized(&self) -> Self {
        let text = |v: &Option<String>| {
            v.as_ref()
                .map(|t| {
                    t.trim()
                        .chars()
                        .filter(|c| !c.is_control())
                        .take(255)
                        .collect::<String>()
                })
                .filter(|t| !t.is_empty())
        };
        let positive = |v: Option<f64>| v.filter(|n| n.is_finite() && *n > 0.0);
        let names = camera_names(text(&self.make), text(&self.model));
        Self {
            captured: self
                .captured
                .as_ref()
                .filter(|t| jiff::civil::DateTime::strptime("%Y-%m-%d %H:%M:%S", t).is_ok())
                .cloned(),
            // Beside a time only, in the forms XMP can state them.
            captured_subsec: self
                .captured_subsec
                .as_deref()
                .map(str::trim)
                .filter(|f| (1..=9).contains(&f.len()) && f.bytes().all(|b| b.is_ascii_digit()))
                .filter(|_| self.captured.is_some())
                .map(str::to_string),
            captured_offset: self
                .captured_offset
                .as_deref()
                .map(|o| o.trim().trim_end_matches('\0').trim())
                .filter(|o| {
                    rawtonic_metadata::XmpDateTime::parse(&format!("2000-01-01T00:00:00{o}"))
                        .is_some_and(|t| t.offset.as_deref() == Some(*o) && *o != "Z")
                })
                .filter(|_| self.captured.is_some())
                .map(str::to_string),
            make: names.0,
            model: names.1,
            lens: text(&self.lens),
            focal_length: positive(self.focal_length),
            aperture: positive(self.aperture),
            iso: self.iso.filter(|n| *n > 0),
            exposure: positive(self.exposure),
            source_type: text(
                &self
                    .source_type
                    .as_deref()
                    .map(rawtonic_metadata::provenance::source_type_code),
            ),
            camera_rating: self.camera_rating.filter(|r| (1..=5).contains(r)),
            exposure_mode: self.exposure_mode.filter(|m| *m <= 2),
            exposure_bias: self
                .exposure_bias
                .filter(|v| v.is_finite() && v.abs() <= 64.0),
            sequence: self.sequence.filter(|n| (1..=1_000_000).contains(n)),
        }
    }
}

/// The camera's one make and model for every file of it
/// (`rawtonic_raw_format::camera_names::canonical_names`): a body's RAW,
/// whose decoder gives the catalogue's clean names, and its JPEG or HEIF,
/// whose EXIF states the names the camera writes (`NIKON CORPORATION` /
/// `NIKON D750` → `Nikon` / `D750`), are one camera in the library's
/// lists, searches and smart albums.
fn camera_names(make: Option<String>, model: Option<String>) -> (Option<String>, Option<String>) {
    let (Some(make), Some(model)) = (&make, &model) else {
        return (make, model);
    };
    let (make, model) = rawtonic_raw_format::camera_names::canonical_names(make, model);
    let some = |t: String| (!t.is_empty()).then_some(t);
    (some(make), some(model))
}

/// Gives the photographs' stored make and model the camera naming of the
/// decoder catalogue in use (`camera_names`) when they were named by
/// another one, or before one name per camera (schema 34): the names a
/// camera's files state map to the same one name, so this is the names
/// the files would be given now, without reading them. Once per catalogue.
pub(crate) fn one_camera_names(conn: &Connection) -> Result<()> {
    let now = rawtonic_raw_format::camera_names::naming_fingerprint();
    let stored: Option<String> = conn
        .query_row(
            "SELECT fingerprint FROM camera_naming WHERE id=1",
            [],
            |r| r.get(0),
        )
        .optional()?;
    if stored.as_deref() == Some(now) {
        return Ok(());
    }
    let tx = rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)?;
    let pairs: Vec<(String, String)> = tx
        .prepare("SELECT DISTINCT make, camera FROM assets WHERE make!='' AND camera!=''")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let renames: Vec<_> = pairs
        .into_iter()
        .filter_map(|(make, model)| {
            let (Some(one_make), Some(one_model)) =
                camera_names(Some(make.clone()), Some(model.clone()))
            else {
                return None;
            };
            (one_make != make || one_model != model).then_some((make, model, one_make, one_model))
        })
        .collect();
    if !renames.is_empty() {
        // The text index's update trigger finds a photograph's entry by a
        // full scan; for a whole archive of renamed photographs it is
        // dropped for this step and the renamed entries are written anew
        // in one pass, with the trigger's text (migration 0011).
        let trigger: Option<String> = tx
            .query_row(
                "SELECT sql FROM sqlite_schema WHERE type='trigger' AND name='assets_au'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        tx.execute_batch(
            "CREATE TEMP TABLE renamed_cameras(id TEXT PRIMARY KEY); DROP TRIGGER IF EXISTS assets_au;",
        )?;
        for (make, model, one_make, one_model) in &renames {
            tx.execute(
                "INSERT OR IGNORE INTO temp.renamed_cameras(id) SELECT id FROM assets WHERE make=? AND camera=?",
                params![make, model],
            )?;
            tx.execute(
                "UPDATE assets SET make=?,camera=? WHERE make=? AND camera=?",
                params![one_make, one_model, make, model],
            )?;
        }
        tx.execute_batch(
            "DELETE FROM asset_search WHERE asset_id IN (SELECT id FROM temp.renamed_cameras);
             INSERT INTO asset_search(asset_id, content)
              SELECT id, rawtonic_fold(rel_path || ' ' || search_text || ' ' || make || ' ' || camera || ' ' || lens)
              FROM assets WHERE id IN (SELECT id FROM temp.renamed_cameras);
             DROP TABLE temp.renamed_cameras;",
        )?;
        if let Some(trigger) = trigger {
            tx.execute_batch(&trigger)?;
        }
    }
    tx.execute(
        "INSERT INTO camera_naming(id,fingerprint) VALUES(1,?) \
         ON CONFLICT(id) DO UPDATE SET fingerprint=excluded.fingerprint",
        [now],
    )?;
    tx.commit()?;
    Ok(())
}

/// Stores `facts` as asset `id`'s and marks its file read. The camera's
/// rating becomes the photograph's only while its metadata was never set
/// (no sidecar adopted, nobody rated, tagged or edited it): a rating anyone
/// gave is never replaced. Marked as the camera's (`from_camera`), the
/// photograph still counts as untouched, so a sidecar found later is
/// adopted over it. Returns whether the asset exists and the camera's
/// rating if it was taken.
pub(crate) fn write_facts(
    conn: &Connection,
    id: &str,
    facts: &CaptureFacts,
) -> Result<(bool, Option<u8>)> {
    let facts = facts.sanitized();
    let written = conn.execute(
        "UPDATE assets SET capture_time=?,capture_subsec=?,capture_offset=?,make=?,camera=?,lens=?,
                focal_length=?,aperture=?,iso=?,exposure=?,
                source_type=CASE WHEN generated_provenance=1 THEN source_type ELSE ?11 END,
                exposure_mode=?,exposure_bias=?,sequence=?,facts_read=1
         WHERE id=?",
        params![
            facts.captured,
            facts.captured_subsec,
            facts.captured_offset,
            facts.make.unwrap_or_default(),
            facts.model.unwrap_or_default(),
            facts.lens.unwrap_or_default(),
            facts.focal_length,
            facts.aperture,
            facts.iso,
            facts.exposure,
            facts.source_type.unwrap_or_default(),
            facts.exposure_mode,
            facts.exposure_bias,
            facts.sequence,
            id
        ],
    )? == 1;
    if written
        && let Some(rating) = facts.camera_rating
        && crate::add::untouched(conn, id)?
    {
        let metadata = rawtonic_metadata::Metadata {
            rating,
            ..Default::default()
        };
        // The rating is the file's own: the XMP has nothing to catch up
        // on, so its state stays as it was.
        let status: String = conn.query_row(
            "SELECT xmp_status FROM metadata WHERE asset_id=?",
            [id],
            |r| r.get(0),
        )?;
        crate::write_metadata(conn, id, &metadata)?;
        conn.execute(
            "UPDATE metadata SET from_camera=1,xmp_status=? WHERE asset_id=?",
            params![status, id],
        )?;
        return Ok((true, Some(rating)));
    }
    Ok((written, None))
}

/// Photographs that took their camera's rating, with it (`fill_facts`).
pub type Rated = Vec<(PathBuf, u8)>;

impl Library {
    /// Records what asset `id`'s file says about its capture. Returns
    /// whether the asset exists.
    pub fn record_facts(&self, id: &str, facts: &CaptureFacts) -> Result<bool, CatalogError> {
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let written = self.write_facts_in(&tx, id, facts)?;
        if written {
            crate::capture_time::apply_imported_capture_time(&tx, id)?;
        }
        tx.commit()?;
        Ok(written)
    }

    /// `record_facts` inside the caller's transaction, without comparing an
    /// imported capture time yet (the caller does, once its own import is
    /// waiting too). Returns whether the asset exists.
    pub(crate) fn write_facts_in(
        &self,
        conn: &Connection,
        id: &str,
        facts: &CaptureFacts,
    ) -> Result<bool> {
        let unread: bool = conn
            .query_row("SELECT facts_read=0 FROM assets WHERE id=?", [id], |r| {
                r.get(0)
            })
            .optional()?
            .unwrap_or(false);
        let written = write_facts(conn, id, facts)?.0;
        // The file's time is known now: the adopted sidecar's capture time
        // can be compared with it (`capture_time::adopt_sidecar`).
        if written && unread {
            self.adopt_sidecar_on_disk(conn, id, &self.asset(id)?.path)?;
        }
        Ok(written)
    }

    /// Marks asset `id` as a file Rawtonic rendered with areas a generative
    /// model made (an Edit With render of such a photo), for good: exports
    /// of it are marked as containing generated content, and its source
    /// type stays the marking `source_type` states even when its file, saved
    /// by another program since, states none. Returns whether it exists.
    pub fn mark_generated_provenance(
        &self,
        id: &str,
        source_type: &str,
    ) -> Result<bool, CatalogError> {
        let code = rawtonic_metadata::provenance::source_type_code(source_type);
        Ok(self.conn.execute(
            "UPDATE assets SET generated_provenance=1,source_type=? WHERE id=?",
            params![code, id],
        )? == 1)
    }

    /// Whether asset `id` was marked by [`Library::mark_generated_provenance`].
    pub fn has_generated_provenance(&self, id: &str) -> Result<bool, CatalogError> {
        Ok(self
            .conn
            .query_row(
                "SELECT generated_provenance=1 FROM assets WHERE id=?",
                [id],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(false))
    }

    /// Asset `id`'s capture facts, and whether its file was read for them.
    pub fn facts(&self, id: &str) -> Result<Option<(CaptureFacts, bool)>, CatalogError> {
        Ok(self
            .conn
            .query_row(
                "SELECT capture_time,make,camera,lens,focal_length,aperture,iso,exposure,facts_read,
                        source_type,exposure_mode,exposure_bias,sequence,capture_subsec,capture_offset
                 FROM assets WHERE id=?",
                [id],
                |r| {
                    let text = |i: usize| -> rusqlite::Result<Option<String>> {
                        Ok(r.get::<_, Option<String>>(i)?.filter(|t| !t.is_empty()))
                    };
                    Ok((
                        CaptureFacts {
                            captured: text(0)?,
                            captured_subsec: text(13)?,
                            captured_offset: text(14)?,
                            make: text(1)?,
                            model: text(2)?,
                            lens: text(3)?,
                            focal_length: r.get(4)?,
                            aperture: r.get(5)?,
                            iso: r.get(6)?,
                            exposure: r.get(7)?,
                            source_type: text(9)?,
                            camera_rating: None,
                            exposure_mode: r.get(10)?,
                            exposure_bias: r.get(11)?,
                            sequence: r.get(12)?,
                        },
                        r.get(8)?,
                    ))
                },
            )
            .optional()?)
    }

    /// How many present photographs were not read for their facts yet.
    pub fn facts_backlog(&self) -> Result<usize, CatalogError> {
        Ok(self.conn.query_row(
            "SELECT count(*) FROM assets WHERE facts_read IN (0,2) AND missing=0",
            [],
            |r| r.get::<_, i64>(0),
        )? as usize)
    }

    /// Reads up to `limit` present photographs not read yet that come after
    /// `cursor` (registration order; the cursor moves past every one looked
    /// at, so a file `read` cannot read is not tried again in this pass),
    /// with `pause` between files, until `cancel` is set. `read` returns
    /// `None` when the file cannot be read (it is tried again by a later
    /// pass) and the facts otherwise (empty for a file without EXIF).
    /// Facts with a camera rating are recorded while holding what `turn`
    /// returns: the caller's turn among metadata writers that read a
    /// photograph's metadata, change it and write it back, so none of them
    /// writes back what it read before the camera's rating was taken.
    /// Returns how many were looked at and how many recorded, and the
    /// photographs that took their camera's rating (`write_facts`) with it.
    pub fn fill_facts<T>(
        &self,
        cursor: &mut i64,
        limit: usize,
        pause: Duration,
        cancel: &AtomicBool,
        read: &dyn Fn(&Path) -> Option<CaptureFacts>,
        turn: &dyn Fn() -> T,
    ) -> Result<(usize, usize, Rated), CatalogError> {
        let rows: Vec<(i64, String, String, String, bool, bool)> = self
            .conn
            .prepare(
                "SELECT a.rowid,a.id,a.rel_path,r.path,r.external,a.facts_read=2 FROM assets a JOIN roots r ON r.id=a.root_id
                 WHERE a.facts_read IN (0,2) AND a.missing=0 AND a.rowid>? ORDER BY a.rowid LIMIT ?",
            )?
            .query_map(params![*cursor, i64::try_from(limit)?], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            })?
            .collect::<rusqlite::Result<_>>()?;
        let (mut looked, mut recorded, mut rated) = (0, 0, Vec::new());
        for (rowid, id, relative, root, external, lens_only) in rows {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            let before = *cursor;
            *cursor = rowid;
            looked += 1;
            let path: PathBuf = self.join_root(root, external, relative);
            let Some(facts) = read(&path) else {
                continue;
            };
            if lens_only {
                // Read before, only its lens is missing (schema 40): nothing
                // else the library holds about it changes.
                let lens = facts.sanitized().lens.unwrap_or_default();
                if let Err(e) = self.record_read_lens(&id, &lens) {
                    *cursor = before;
                    if recorded > 0 {
                        break;
                    }
                    return Err(e);
                }
                recorded += 1;
                if !pause.is_zero() {
                    std::thread::sleep(pause);
                }
                continue;
            }
            let _turn = facts.camera_rating.is_some().then(turn);
            // A write that failed (the library busy beyond `busy_timeout`)
            // leaves the cursor before this photograph, so the pass tries it
            // again when it goes on. What the batch recorded before it is
            // returned first (announced, with its camera ratings); the next
            // batch meets the error again if it lasts.
            let (written, rating) = match self.record_read_facts(&id, &path, &facts) {
                Ok(outcome) => outcome,
                Err(e) => {
                    *cursor = before;
                    if recorded > 0 {
                        break;
                    }
                    return Err(e);
                }
            };
            recorded += usize::from(written);
            if let Some(rating) = rating {
                rated.push((path, rating));
            }
            if !pause.is_zero() {
                std::thread::sleep(pause);
            }
        }
        Ok((looked, recorded, rated))
    }

    /// Records the `lens` read for asset `id`, read before but for its lens
    /// (as `record_read_facts`, the write lock first).
    fn record_read_lens(&self, id: &str, lens: &str) -> Result<(), CatalogError> {
        let tx = rusqlite::Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let marked = tx.execute(
            "UPDATE assets SET lens=CASE WHEN lens='' THEN ?1 ELSE lens END,facts_read=1
             WHERE id=?2 AND facts_read=2",
            params![lens, id],
        )?;
        if marked == 1 {
            // An imported capture time still waiting for the stored
            // one is compared with it as in the full path.
            crate::capture_time::apply_imported_capture_time(&tx, id)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Records `facts` read from the file of asset `id` at `path` while it
    /// is still unread: whether they were written, and the camera's rating
    /// it took.
    fn record_read_facts(
        &self,
        id: &str,
        path: &Path,
        facts: &CaptureFacts,
    ) -> Result<(bool, Option<u8>), CatalogError> {
        // Only while it is still unread: a newer record (an ingest's)
        // is never replaced by the pass. The write lock is taken first
        // (IMMEDIATE), so beside another writer it waits its turn
        // (`busy_timeout`) rather than failing at once when a read
        // snapshot cannot become a write (SQLITE_BUSY_SNAPSHOT).
        let tx = rusqlite::Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let unread: bool = tx
            .query_row("SELECT facts_read=0 FROM assets WHERE id=?", [id], |r| {
                r.get(0)
            })
            .optional()?
            .unwrap_or(false);
        let mut outcome = (false, None);
        if unread {
            let (written, rating) = write_facts(&tx, id, facts)?;
            if written {
                self.adopt_sidecar_on_disk(&tx, id, path)?;
                crate::capture_time::apply_imported_capture_time(&tx, id)?;
            }
            outcome = (written, rating);
        }
        tx.commit()?;
        Ok(outcome)
    }

    /// Reads every present photograph not read yet, at once (tests, the
    /// CLI: no other metadata writer runs). Returns how many were recorded.
    pub fn fill_all_facts(
        &self,
        cancel: &AtomicBool,
        read: &dyn Fn(&Path) -> Option<CaptureFacts>,
    ) -> Result<usize, CatalogError> {
        let mut cursor = 0;
        let mut recorded = 0;
        loop {
            let (looked, done, _) =
                self.fill_facts(&mut cursor, 256, Duration::ZERO, cancel, read, &|| ())?;
            recorded += done;
            if looked == 0 || cancel.load(Ordering::Relaxed) {
                return Ok(recorded);
            }
        }
    }
}
