//! Adding photographs to a library in three steps: the caller finds the
//! files (a folder walk, an ingest's copies, an explicit list), everything
//! each new photograph brings from its own files is read and validated
//! (`plan_add`), then all of them are inserted with it in one transaction
//! (`insert_planned`). A failure keeps none of them, so a retry adds them
//! complete; nothing is ever written to or beside the files.
use crate::CatalogError;
use crate::error::ensure;
use crate::{
    Asset, Library, Mode, fingerprint, insert_root, search_text, write_metadata, write_recipe,
};
use anyhow::{Context, Result};
use rawtonic_fs::Canonical;
use rawtonic_metadata::Metadata;
use rawtonic_metadata::photo_ref::PhotoRef;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};
use uuid::Uuid;

/// What brought a batch of photographs into the library.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ImportKind {
    /// Copied in (verified ingest).
    Ingest,
    /// Registered where they are: an import's "Add where they are", a
    /// folder the library added or opened, another program's catalog.
    Add,
    /// New files a Synchronize Folder found.
    Sync,
    /// Captures a session's hot folder brought in, one after another: they
    /// keep joining the batch while it is the newest, so Previous Import
    /// shows the latest captures; after another import they start a new one.
    HotFolder,
    /// Captures from a tethered camera; joined like hot folder captures.
    Tether,
}

impl ImportKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Ingest => "ingest",
            Self::Add => "add",
            Self::Sync => "sync",
            Self::HotFolder => "hotfolder",
            Self::Tether => "tether",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "ingest" => Self::Ingest,
            "add" => Self::Add,
            "sync" => Self::Sync,
            "hotfolder" => Self::HotFolder,
            "tether" => Self::Tether,
            _ => return None,
        })
    }
}

/// The newest import batch (Lightroom's Previous Import).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ImportBatchInfo {
    pub id: i64,
    pub kind: ImportKind,
    /// When it started (UTC, `YYYY-MM-DD HH:MM:SS`).
    pub created_at: String,
    /// Its photographs still in the library.
    pub count: usize,
}

/// What a photograph brings from its own files besides itself: the editor
/// state a `.rrdata` sidecar holds, metadata (from its XMP sidecar or
/// another program's catalog), and the digest of the XMP the metadata was
/// read from.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Contents {
    pub editor_state: Option<Value>,
    /// Takes precedence over the rating, keywords and label the editor
    /// state carries.
    pub metadata: Option<Metadata>,
    /// The XMP sidecar `metadata` was read from, by digest: the library
    /// then knows it holds exactly that sidecar's metadata.
    pub xmp_digest: Option<String>,
    /// The capture time that XMP sidecar states (`exif:DateTimeOriginal`):
    /// another editor's corrected time becomes the library's correction
    /// once the file's own time is known (`capture_time::adopt_sidecar`).
    pub capture: Option<rawtonic_metadata::XmpDateTime>,
}

impl Contents {
    /// Reads `photo`'s sidecars: the editor sidecar (`<name>.rrdata`) when
    /// there is one, else its XMP sidecar (`<stem>.xmp`), whose rating,
    /// label and keywords also seed an editor state. Reads only; an
    /// unreadable sidecar is an error, so the photograph is not added
    /// without what it holds. An empty XMP file holds nothing (a crash can
    /// leave one, `rawtonic_fs::no_clobber`) and counts as none. A JPEG
    /// beside its RAW never takes the RAW's stem sidecar
    /// (`rawtonic_metadata::sidecars`).
    pub fn read_sidecars(photo: &Path) -> Result<Self, CatalogError> {
        Self::read_sidecars_with(photo, &rawtonic_metadata::sidecars::Sidecars::new())
    }

    /// `read_sidecars`, listing each folder once for a batch of photos.
    pub fn read_sidecars_with(
        photo: &Path,
        sidecars: &rawtonic_metadata::sidecars::Sidecars,
    ) -> Result<Self, CatalogError> {
        let editor = PhotoRef::of_path(photo, None).sidecar_path();
        if editor.is_file() {
            let bytes =
                fs::read(&editor).with_context(|| format!("Cannot read {}", editor.display()))?;
            let state: Value = serde_json::from_slice(&bytes)
                .with_context(|| format!("{} is not a valid editor sidecar", editor.display()))?;
            return Ok(Self {
                editor_state: Some(state),
                ..Self::default()
            });
        }
        if let Some(xmp) = sidecars
            .existing(photo)
            .filter(|xmp| fs::metadata(xmp).is_ok_and(|meta| meta.is_file() && meta.len() > 0))
        {
            let text = rawtonic_metadata::read_xmp_text(&xmp)
                .with_context(|| format!("Cannot read {}", xmp.display()))?;
            let (metadata, _) = rawtonic_metadata::read_xmp(&text)
                .with_context(|| format!("{} is not a readable XMP sidecar", xmp.display()))?;
            let mut tags = metadata.keywords.clone();
            if !metadata.label.is_empty() {
                tags.push(rawtonic_metadata::labels::editor_tag(&metadata.label));
            }
            return Ok(Self {
                editor_state: Some(
                    json!({"version":1,"rating":metadata.rating,"tags":tags,"adjustments":{}}),
                ),
                xmp_digest: Some(rawtonic_fs::sha256_hex(text.as_bytes())),
                metadata: Some(metadata),
                capture: rawtonic_metadata::read_capture_time(&text).unwrap_or_default(),
            });
        }
        Ok(Self::default())
    }

    fn is_empty(&self) -> bool {
        self.editor_state.is_none() && self.metadata.is_none()
    }

    /// The snapshots the editor state carries (`snapshots::in_state`).
    fn snapshots(&self) -> Vec<crate::Snapshot> {
        self.editor_state
            .as_ref()
            .map(crate::snapshots::in_state)
            .unwrap_or_default()
    }
}

pub(crate) fn untouched(conn: &rusqlite::Connection, id: &str) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT (m.data='{}' OR m.from_camera=1) AND (p.payload IS NULL OR json_type(p.payload,'$.editor_state') IS NULL)
         FROM metadata m JOIN versions v ON v.asset_id=m.asset_id AND v.is_primary=1
         LEFT JOIN recipes p ON p.id=v.head WHERE m.asset_id=?",
        [id],
        |r| r.get(0),
    )?)
}

/// Whether the photograph's primary version holds an editor state.
fn has_editor_state(conn: &rusqlite::Connection, id: &str) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT p.payload IS NOT NULL AND json_type(p.payload,'$.editor_state') IS NOT NULL
         FROM versions v LEFT JOIN recipes p ON p.id=v.head
         WHERE v.asset_id=? AND v.is_primary=1",
        [id],
        |r| r.get(0),
    )?)
}

/// A new photograph read and validated, ready for `insert_planned`.
#[derive(Debug, Clone)]
pub struct PlannedAsset {
    /// Canonical path of the file.
    pub path: PathBuf,
    pub(crate) root: String,
    pub(crate) rel: String,
    root_path: String,
    pub size: u64,
    pub mtime: i64,
    pub fingerprint: String,
    kind: String,
    recipe: Option<String>,
    metadata: Option<Metadata>,
    xmp_digest: Option<String>,
    /// The capture time the XMP sidecar states (`Contents::capture`).
    sidecar_capture: Option<rawtonic_metadata::XmpDateTime>,
    metadata_edited: bool,
    /// The snapshots its editor sidecar carries.
    snapshots: Vec<crate::Snapshot>,
    /// The companion file beside it (`Library::companion`).
    companion: Option<(String, crate::companion::Identity)>,
    /// What its EXIF says (`PlannedAsset::with_facts`); none: the
    /// background pass reads it.
    facts: Option<crate::CaptureFacts>,
}

impl PlannedAsset {
    /// Edit initial metadata before registration, in the same transaction
    /// as the asset. Retain the observed XMP digest for later conflict-aware
    /// sync, but leave it pending because the sidecar has not been written.
    pub fn edit_metadata(
        mut self,
        edit: impl FnOnce(&mut Metadata, bool) -> Result<()>,
    ) -> Result<Self, CatalogError> {
        let initialized = self.metadata.is_some();
        let metadata = self.metadata.get_or_insert_default();
        edit(metadata, initialized)?;
        metadata.validate()?;
        self.metadata_edited = true;
        Ok(self)
    }
    /// Registers the photograph with `name`, a file beside it, as its
    /// companion (a RAW's JPEG; its size, fingerprint and SHA-256 read now),
    /// in the same transaction.
    pub fn with_companion(mut self, name: &str) -> Result<Self, CatalogError> {
        crate::companion::validate_name(name)?;
        let identity = crate::companion::Identity::read(&self.path.with_file_name(name))?;
        self.companion = Some((name.to_string(), identity));
        Ok(self)
    }

    /// Records `facts` (read from its file) with the photograph.
    pub fn with_facts(mut self, facts: crate::CaptureFacts) -> Self {
        self.facts = Some(facts);
        self
    }
}

/// What `add_files` did.
#[derive(Debug, Clone, Default, Serialize)]
pub struct AddReport {
    /// Photographs added, with what their sidecars hold.
    pub added: Vec<Asset>,
    /// Files that were registered already (left as they are).
    pub known: Vec<Asset>,
    /// Files not added and why (not a file, outside a session, an
    /// unreadable sidecar): nothing of them is in the library.
    pub failed: Vec<(PathBuf, String)>,
    /// Files an unfinished ingest copied and will record itself (with
    /// their companion), left to it (`Library::planned_ingest_copies`).
    pub importing: Vec<PathBuf>,
}

/// While it lives, photographs the library adds join one import batch
/// (`Library::import_batch`).
pub struct ImportBatch<'a> {
    library: &'a Library,
}

impl Drop for ImportBatch<'_> {
    fn drop(&mut self) {
        self.library.import.set(None);
    }
}

/// The canonical path, root, path in the root and root folder of a file.
struct Place {
    path: PathBuf,
    root: String,
    rel: String,
    root_path: String,
}

impl Library {
    /// Photographs added until the returned guard is dropped form one
    /// import batch of `kind`, recorded with the first of them (a batch
    /// that adds nothing leaves no trace). The newest batch is Previous
    /// Import.
    pub fn import_batch(&self, kind: ImportKind) -> ImportBatch<'_> {
        self.import.set(Some((kind, None)));
        ImportBatch { library: self }
    }

    fn place(&self, path: &Path) -> Result<Place> {
        let path = path
            .canonical()
            .with_context(|| format!("Cannot read {}", path.display()))?;
        ensure!(path.is_file(), "{} is not a file", path.display());
        let (root, relative, root_path) = if let Ok(relative) = path.strip_prefix(&self.directory) {
            (
                "session".to_string(),
                relative.to_path_buf(),
                ".".to_string(),
            )
        } else {
            ensure!(
                self.manifest.mode == Mode::Catalog || self.in_outside_folder(&path),
                "Session assets must be inside the session or one of its folders; use verified ingest to copy them"
            );
            let parent = path.parent().context("No parent")?;
            (
                crate::one_root::root_for(&self.conn, parent)?,
                PathBuf::from(path.file_name().context("No filename")?),
                parent.to_string_lossy().into_owned(),
            )
        };
        let rel = crate::portable_relative(&relative)?;
        Ok(Place {
            path,
            root,
            rel,
            root_path,
        })
    }

    /// Reads `path` (size, modification time, content fingerprint) and
    /// validates what it brings (`contents`) as it will be stored. Writes
    /// nothing.
    pub fn plan_add(&self, path: &Path, contents: Contents) -> Result<PlannedAsset, CatalogError> {
        let place = self.place(path)?;
        let meta = fs::metadata(&place.path)?;
        let fingerprint = fingerprint(&place.path)?;
        let mtime = meta
            .modified()?
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;
        let (recipe, metadata) = self.resolve_contents(&contents, Metadata::default())?;
        Ok(PlannedAsset {
            kind: place
                .path
                .extension()
                .unwrap_or_default()
                .to_string_lossy()
                .to_lowercase(),
            path: place.path,
            root: place.root,
            rel: place.rel,
            root_path: place.root_path,
            size: meta.len(),
            mtime,
            fingerprint,
            recipe,
            metadata,
            snapshots: contents.snapshots(),
            xmp_digest: contents.xmp_digest,
            sidecar_capture: contents.capture,
            metadata_edited: false,
            companion: None,
            facts: None,
        })
    }

    /// The recipe payload and metadata `contents` are stored as; `base` is
    /// the metadata the editor state applies to when `contents` has none.
    fn resolve_contents(
        &self,
        contents: &Contents,
        base: Metadata,
    ) -> Result<(Option<String>, Option<Metadata>)> {
        let base = contents.metadata.clone().unwrap_or(base);
        let (recipe, from_state) = match &contents.editor_state {
            Some(state) => {
                let (recipe, metadata) = self.editor_recipe(state, base)?;
                (Some(recipe), Some(metadata))
            }
            None => (None, None),
        };
        let metadata = contents.metadata.clone().or(from_state);
        if let Some(metadata) = &metadata {
            metadata.validate()?;
        }
        Ok((recipe, metadata))
    }

    pub(crate) fn registered_id(&self, root: &str, rel: &str) -> Result<Option<String>> {
        registered_id(&self.conn, root, rel)
    }

    /// Inserts every planned photograph with its recipe and metadata in one
    /// transaction (into the current import batch, if any): all of them or,
    /// on any failure, none. A file registered meanwhile is left as it is.
    /// Returns each one's asset id and whether it was added.
    pub fn insert_planned(
        &self,
        planned: Vec<PlannedAsset>,
    ) -> Result<Vec<(String, bool)>, CatalogError> {
        let mut batch = self.import.get();
        let tx = rusqlite::Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let mut result = Vec::with_capacity(planned.len());
        for asset in planned {
            insert_root(&tx, &asset.root, &asset.root_path)?;
            if let Some(id) = registered_id(&tx, &asset.root, &asset.rel)? {
                if crate::removal::replaced_since_removal(&tx, &id, asset.size, &asset.fingerprint)?
                {
                    // Another file now has the removed photograph's name
                    // (a camera's reused file name): its record describes a
                    // file that is gone, so the new file comes in as a new
                    // photograph rather than inheriting its edit.
                    crate::removal::forget_removed(&tx, &id)?;
                } else {
                    // A photograph removed from the library comes back with
                    // its records, as an import of this batch (Previous Import).
                    let restored = Self::mark_added(&tx, &id)?;
                    if restored {
                        record_import(&tx, &mut batch, &id)?;
                    }
                    result.push((id, restored));
                    continue;
                }
            }
            let id = Uuid::new_v4().to_string();
            tx.execute(
                "INSERT INTO assets(id,root_id,rel_path,size,mtime,fingerprint,kind,search_text,
                                    raw_jpeg_pair,companion_size,companion_fingerprint,companion_sha256)
                 VALUES(?,?,?,?,?,?,?,?,?,?,?,?)",
                params![
                    id,
                    asset.root,
                    asset.rel,
                    i64::try_from(asset.size)?,
                    asset.mtime,
                    asset.fingerprint,
                    asset.kind,
                    asset.metadata.as_ref().map(search_text).unwrap_or_default(),
                    asset.companion.as_ref().map(|(name, _)| name),
                    asset.companion.as_ref().map(|(_, id)| id.size as i64),
                    asset
                        .companion
                        .as_ref()
                        .map(|(_, id)| id.fingerprint.as_str()),
                    asset.companion.as_ref().map(|(_, id)| id.sha256.as_str())
                ],
            )?;
            match &asset.metadata {
                Some(metadata) => tx.execute(
                    "INSERT INTO metadata(asset_id,rating,label,flag,data,xmp_hash,xmp_status)
                     VALUES(?,?,?,?,?,?,?)",
                    params![
                        id,
                        metadata.rating,
                        metadata.label,
                        metadata.flag,
                        serde_json::to_string(metadata)?,
                        asset.xmp_digest,
                        if asset.xmp_digest.is_some() && !asset.metadata_edited {
                            "synced"
                        } else {
                            "pending"
                        }
                    ],
                )?,
                // Nothing the library holds that the file does not: no
                // XMP to write (`Library::summary` counts none pending).
                None => tx.execute(
                    "INSERT INTO metadata(asset_id,xmp_status) VALUES(?,'synced')",
                    [&id],
                )?,
            };
            let version = Uuid::new_v4().to_string();
            tx.execute(
                "INSERT INTO versions(id,asset_id,name,is_primary) VALUES(?,?,'Original',1)",
                params![version, id],
            )?;
            if let Some(recipe) = &asset.recipe {
                write_recipe(&tx, &version, recipe)?;
            }
            crate::snapshots::insert(&tx, &self.directory, &version, &asset.snapshots)?;
            if let Some(facts) = &asset.facts {
                crate::facts::write_facts(&tx, &id, facts)?;
            }
            if asset.xmp_digest.is_some() {
                crate::capture_time::adopt_sidecar(&tx, &id, asset.sidecar_capture.as_ref())?;
            }
            record_import(&tx, &mut batch, &id)?;
            log::info!(
                "Registered photograph {id}: {} in record {}",
                asset.rel,
                asset.root
            );
            result.push((id, true));
        }
        tx.commit()?;
        if self.import.get().is_some() {
            self.import.set(batch);
        }
        Ok(result)
    }

    /// Adds an explicit list of files, each with what its sidecars hold
    /// (`Contents::read_sidecars`): first every file is read, then all new
    /// ones are inserted in one transaction. Files already registered are
    /// left alone, a photograph's companion (`Library::companion`) too (both
    /// reported as `known`, the companion as its photograph); files that
    /// cannot be added are reported, not added.
    pub fn add_files(&self, paths: &[PathBuf]) -> Result<AddReport, CatalogError> {
        Ok(self.add_files_prepared(paths, Ok)?)
    }

    /// Add with a metadata edit in the registration transaction, retaining
    /// the same identity, companion and unfinished-ingest checks as add_files.
    /// Sidecars are read only; edited metadata remains pending XMP sync.
    /// The callback receives whether sidecar/editor metadata was initialized,
    /// so an explicit zero rating is distinguishable from an empty default.
    pub fn add_files_with_metadata_edit(
        &self,
        paths: &[PathBuf],
        mut edit: impl FnMut(&Path, &mut Metadata, bool) -> Result<()>,
    ) -> Result<AddReport, CatalogError> {
        Ok(self.add_files_prepared(paths, |plan| {
            let path = plan.path.clone();
            Ok(plan.edit_metadata(|metadata, initialized| edit(&path, metadata, initialized))?)
        })?)
    }

    fn add_files_prepared(
        &self,
        paths: &[PathBuf],
        mut prepare: impl FnMut(PlannedAsset) -> Result<PlannedAsset>,
    ) -> Result<AddReport> {
        let mut report = AddReport::default();
        let mut planned = Vec::new();
        let mut seen = HashSet::new();
        let companions = self.companions()?;
        let ingesting = self.planned_ingest_copies()?;
        let sidecars = rawtonic_metadata::sidecars::Sidecars::new();
        for path in paths {
            let plan = (|| -> Result<Option<PlannedAsset>> {
                let place = self.place(path)?;
                if !seen.insert(place.path.clone()) {
                    return Ok(None);
                }
                if let Some(id) = self.registered_id(&place.root, &place.rel)? {
                    // A removed photograph goes on to `insert_planned`,
                    // which brings it back and counts it added.
                    if !self.asset(&id)?.removed {
                        Self::mark_present(&self.conn, &id)?;
                        report.known.push(self.asset(&id)?);
                        return Ok(None);
                    }
                }
                // A RAW's companion JPEG is part of that photograph.
                if let Some(owner) = companions.get(&place.path) {
                    report.known.push(self.asset(owner)?);
                    return Ok(None);
                }
                if ingesting.contains(&place.path) {
                    report.importing.push(place.path.clone());
                    return Ok(None);
                }
                let contents = Contents::read_sidecars_with(&place.path, &sidecars)?;
                Ok(Some(prepare(self.plan_add(&place.path, contents)?)?))
            })();
            match plan {
                Ok(Some(plan)) => planned.push(plan),
                Ok(None) => {}
                Err(e) => report.failed.push((path.clone(), format!("{e:#}"))),
            }
        }
        for (id, added) in self.insert_planned(planned)? {
            let asset = self.asset(&id)?;
            if added {
                report.added.push(asset);
            } else {
                report.known.push(asset);
            }
        }
        Ok(report)
    }

    /// Gives a registered photograph that was never edited nor had metadata
    /// adopted (`AssetIndexEntry::needs_metadata_adoption`) what its
    /// sidecars hold, recipe and metadata in one transaction. Checked again
    /// inside it, so an edit made meanwhile is never replaced. Returns
    /// whether anything was adopted.
    pub fn adopt_contents(&self, id: &str, contents: &Contents) -> Result<bool, CatalogError> {
        if contents.is_empty() {
            return Ok(false);
        }
        Ok(self.write_contents(id, contents, true)?)
    }

    /// Before a metadata write (rating, flag, text, Use XMP, Keep library):
    /// a photograph with no edit in the library whose edit is in the editor
    /// sidecar beside it (`<name>.rrdata`) gets that edit first, so the
    /// write never changes its look. Without a recipe the app shows the
    /// sidecar's edit, and a write that left the library holding a rating
    /// or keyword would replace it with an unedited one (and clearing that
    /// again would bring back the sidecar's own rating). Its rating, label
    /// and keywords come too unless the library shows its own (as
    /// `with_library_metadata` does); an XMP conflict stays one. An editor
    /// sidecar that cannot be read is left as it is (the app shows no edit
    /// from it). Returns whether an edit was adopted.
    pub fn adopt_editor_sidecar(&self, id: &str) -> Result<bool, CatalogError> {
        if has_editor_state(&self.conn, id)? {
            return Ok(false);
        }
        let photo = self.asset(id)?.path;
        let sidecar = PhotoRef::of_path(&photo, None).sidecar_path();
        if !sidecar.is_file() {
            return Ok(false);
        }
        // One the editor cannot read shows no edit either (it opens with
        // defaults): there is no look to keep, and the write goes on.
        let Some(state) = fs::read(&sidecar)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .filter(Value::is_object)
        else {
            return Ok(false);
        };
        let version = self.primary_version(id)?;
        let tx = rusqlite::Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        // Edited meanwhile (another connection): that edit is the library's.
        if has_editor_state(&tx, id)? {
            return Ok(false);
        }
        let library = self.metadata(id)?;
        let shows_library =
            library.rating > 0 || !library.label.is_empty() || !library.keywords.is_empty();
        let (recipe, shown) = self.editor_recipe(&state, library)?;
        write_recipe(&tx, &version, &recipe)?;
        if !crate::snapshots::any(&tx, &version)? {
            crate::snapshots::insert(
                &tx,
                &self.directory,
                &version,
                &crate::snapshots::in_state(&state),
            )?;
        }
        if !shows_library {
            let status: String = tx.query_row(
                "SELECT xmp_status FROM metadata WHERE asset_id=?",
                [id],
                |r| r.get(0),
            )?;
            write_metadata(&tx, id, &shown)?;
            if status == "conflict" {
                tx.execute(
                    "UPDATE metadata SET xmp_status='conflict' WHERE asset_id=?",
                    [id],
                )?;
            }
        }
        tx.commit()?;
        Ok(true)
    }

    /// Whether a registered photograph was never edited nor had metadata
    /// adopted: what its sidecars hold is not the library's yet.
    pub fn is_untouched(&self, id: &str) -> Result<bool, CatalogError> {
        Ok(untouched(&self.conn, id)?)
    }

    /// Stores `contents` for a registered photograph (an import from another
    /// program's catalog), recipe and metadata in one transaction.
    pub fn apply_contents(&self, id: &str, contents: &Contents) -> Result<(), CatalogError> {
        Ok(self.write_contents(id, contents, false).map(|_| ())?)
    }

    fn write_contents(&self, id: &str, contents: &Contents, only_new: bool) -> Result<bool> {
        let (recipe, metadata) = self.resolve_contents(contents, self.metadata(id)?)?;
        let version = self.primary_version(id)?;
        let tx = rusqlite::Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        if only_new && !untouched(&tx, id)? {
            return Ok(false);
        }
        if let Some(recipe) = &recipe {
            write_recipe(&tx, &version, recipe)?;
        }
        // Snapshots the library has already are its own; a sidecar's are
        // taken over only by a version without any.
        if !crate::snapshots::any(&tx, &version)? {
            crate::snapshots::insert(&tx, &self.directory, &version, &contents.snapshots())?;
        }
        if let Some(metadata) = &metadata {
            write_metadata(&tx, id, metadata)?;
            if let Some(digest) = &contents.xmp_digest {
                tx.execute(
                    "UPDATE metadata SET xmp_hash=?,xmp_publishing=NULL,xmp_status='synced' WHERE asset_id=?",
                    params![digest, id],
                )?;
                crate::capture_time::adopt_sidecar(&tx, id, contents.capture.as_ref())?;
            }
        }
        tx.commit()?;
        Ok(true)
    }

    /// The newest import batch, if any photographs were ever added in one.
    pub fn previous_import(&self) -> Result<Option<ImportBatchInfo>, CatalogError> {
        let row: Option<(i64, String, String, i64)> = self
            .conn
            .query_row(
                &format!("SELECT b.id,b.kind,b.created_at,
                        (SELECT count(*) FROM asset_imports ai JOIN assets a ON a.id=ai.asset_id WHERE ai.batch_id=b.id AND {})
                 FROM import_batches b ORDER BY b.id DESC LIMIT 1", self.visible_assets()),
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        row.map(|(id, kind, created_at, count)| {
            Ok(ImportBatchInfo {
                id,
                kind: ImportKind::parse(&kind).context("Unknown import kind")?,
                created_at,
                count: count as usize,
            })
        })
        .transpose()
    }

    /// The photographs of the newest import batch still in the library, in
    /// path order.
    pub fn previous_import_assets(&self) -> Result<Vec<Asset>, CatalogError> {
        let ids: Vec<String> = self
            .conn
            .prepare(&format!(
                "SELECT a.id FROM asset_imports ai JOIN assets a ON a.id=ai.asset_id
                 WHERE ai.batch_id=(SELECT max(id) FROM import_batches) AND {} ORDER BY a.rel_path",
                self.visible_assets()
            ))?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        ids.iter().map(|id| self.asset(id)).collect()
    }

    /// Makes every later insert into `table` on this connection fail, as a
    /// full disk or a broken database would (tests of all-or-nothing
    /// writes). `clear_write_failures` ends it.
    #[cfg(any(test, feature = "test-support"))]
    pub fn inject_write_failure(&self, table: &str) -> Result<(), CatalogError> {
        ensure!(
            !table.is_empty()
                && table
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_'),
            "Not a table name"
        );
        self.conn.execute_batch(&format!(
            "CREATE TEMP TRIGGER IF NOT EXISTS rawtonic_fail_{table} BEFORE INSERT ON {table}
             BEGIN SELECT RAISE(ABORT, 'injected write failure'); END;"
        ))?;
        Ok(())
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn clear_write_failures(&self) -> Result<(), CatalogError> {
        let names: Vec<String> = self
            .conn
            .prepare("SELECT name FROM sqlite_temp_master WHERE type='trigger' AND name LIKE 'rawtonic_fail_%'")?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for name in names {
            self.conn
                .execute_batch(&format!("DROP TRIGGER temp.{name}"))?;
        }
        Ok(())
    }
}

/// Records photograph `id` in the running import batch (`Library::import_batch`),
/// starting the batch's row on its first photograph; nothing outside a batch.
fn record_import(
    tx: &rusqlite::Transaction<'_>,
    batch: &mut Option<(ImportKind, Option<i64>)>,
    id: &str,
) -> Result<()> {
    let Some((kind, batch_id)) = batch else {
        return Ok(());
    };
    if matches!(kind, ImportKind::HotFolder | ImportKind::Tether)
        && let Some(current) = *batch_id
    {
        let newest: i64 = tx.query_row("SELECT max(id) FROM import_batches", [], |r| r.get(0))?;
        if newest != current {
            *batch_id = None;
        }
    }
    let batch_id = match batch_id {
        Some(batch_id) => *batch_id,
        None => {
            tx.execute(
                "INSERT INTO import_batches(kind) VALUES(?)",
                [kind.as_str()],
            )?;
            *batch_id.insert(tx.last_insert_rowid())
        }
    };
    tx.execute(
        // A photograph brought back (it was removed) moves to this batch.
        "INSERT INTO asset_imports(asset_id,batch_id) VALUES(?,?)
         ON CONFLICT(asset_id) DO UPDATE SET batch_id=excluded.batch_id",
        params![id, batch_id],
    )?;
    Ok(())
}

fn registered_id(conn: &Connection, root: &str, rel: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT id FROM assets WHERE root_id=? AND rel_path=?",
            params![root, rel],
            |r| r.get::<_, String>(0),
        )
        .optional()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(dir: &Path) -> Library {
        Library::create(&dir.join("Job"), "Job", Mode::Session).unwrap()
    }

    /// Three photographs: one with an editor sidecar, one with an XMP, one bare.
    fn photos(lib: &Library) -> Vec<PathBuf> {
        photos_in(lib, "Capture")
    }

    fn photos_in(lib: &Library, folder: &str) -> Vec<PathBuf> {
        let capture = lib.directory.join(folder);
        fs::create_dir_all(&capture).unwrap();
        let names = ["A.ARW", "B.ARW", "C.ARW"];
        for name in names {
            fs::write(capture.join(name), format!("fixture {name}")).unwrap();
        }
        fs::write(
            capture.join("A.ARW.rrdata"),
            br#"{"version":1,"rating":4,"tags":["user:harbour","color:red"],"adjustments":{"exposure":1.5}}"#,
        )
        .unwrap();
        fs::write(capture.join("B.xmp"), r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmp:Label="Blue" xmp:Rating="2"/></rdf:RDF></x:xmpmeta>"#).unwrap();
        names.iter().map(|n| capture.join(n)).collect()
    }

    fn assert_complete(lib: &Library, paths: &[PathBuf]) {
        let a = lib.asset_at(&paths[0]).unwrap().unwrap();
        assert_eq!((a.rating, a.label.as_str()), (4, "Red"));
        assert_eq!(lib.metadata(&a.id).unwrap().keywords, ["harbour"]);
        assert_eq!(
            lib.editor_state(&a.id).unwrap().unwrap()["adjustments"]["exposure"],
            1.5
        );
        let b = lib.asset_at(&paths[1]).unwrap().unwrap();
        assert_eq!((b.rating, b.label.as_str()), (2, "Blue"));
        assert_eq!(
            lib.editor_state(&b.id).unwrap().unwrap()["tags"],
            json!(["color:blue"])
        );
        let c = lib.asset_at(&paths[2]).unwrap().unwrap();
        assert!(!lib.metadata_initialized(&c.id).unwrap());
        assert_eq!(lib.summary().unwrap().assets, 3);
        // B's XMP is the metadata the library holds and bare C has none:
        // only A's editor sidecar has an XMP to write.
        assert_eq!(lib.summary().unwrap().xmp_pending, 1);
        assert!(lib.assets(Some("harbour")).unwrap().len() == 1);
    }

    #[test]
    fn put_back_and_reimport_restore_visibility_without_losing_memberships() {
        for how in ["check", "add", "add_files", "insert", "relocate", "present"] {
            let d = tempfile::tempdir().unwrap();
            let lib = session(d.path());
            let paths = photos(&lib);
            {
                let _batch = lib.import_batch(ImportKind::Add);
                lib.add_files(&paths).unwrap();
            }
            let original = lib.asset_at(&paths[0]).unwrap().unwrap();
            let album = lib.create_collection("Kept", None).unwrap();
            lib.add_to_collection(&album.id, std::slice::from_ref(&original.id))
                .unwrap();
            let held = lib.directory.join("held.ARW");
            fs::rename(&paths[0], &held).unwrap();
            lib.set_trashed_at(&paths[0], true).unwrap();
            assert!(lib.collection_paths(&album.id).unwrap().is_empty());
            fs::rename(&held, &paths[0]).unwrap();
            match how {
                "check" => {
                    lib.check_files().unwrap();
                }
                "present" => {
                    lib.set_missing_at(&paths[0], false).unwrap();
                }
                "add" => {
                    lib.add_asset(&paths[0]).unwrap();
                }
                "add_files" => {
                    lib.add_files(&paths[..1]).unwrap();
                }
                "insert" => {
                    lib.insert_planned(vec![lib.plan_add(&paths[0], Contents::default()).unwrap()])
                        .unwrap();
                }
                "relocate" => {
                    lib.relocate(&paths[0], &paths[0]).unwrap();
                }
                _ => unreachable!(),
            }
            assert_eq!(
                lib.collection_paths(&album.id).unwrap(),
                paths[..1],
                "{how}"
            );
            assert_eq!(lib.previous_import_assets().unwrap().len(), 3, "{how}");
            let restored = lib.asset_at(&paths[0]).unwrap().unwrap();
            assert_eq!(
                (restored.id, restored.rating),
                (original.id, original.rating)
            );
        }
    }

    #[test]
    fn trash_status_matches_descendants_with_both_stored_separators() {
        let d = tempfile::tempdir().unwrap();
        let lib = session(d.path());
        let paths = photos(&lib);
        lib.add_files(&paths).unwrap();
        lib.conn.execute("UPDATE assets SET rel_path=replace(rel_path,'/',char(92)) WHERE rel_path='Capture/A.ARW'", []).unwrap();
        let folder = lib.directory.join("Capture");
        assert_eq!(lib.set_trashed_at(&folder, true).unwrap(), 3);
        assert_eq!(
            lib.conn
                .query_row("SELECT count(*) FROM assets WHERE trashed=1", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            3
        );
        assert_eq!(lib.set_trashed_at(&folder, false).unwrap(), 3);
    }

    #[test]
    fn registry_reads_include_hidden_records_but_view_summaries_do_not() {
        let d = tempfile::tempdir().unwrap();
        let lib = session(d.path());
        let paths = photos(&lib);
        lib.add_files(&paths).unwrap();
        lib.set_trashed_at(&paths[0], true).unwrap();
        let trash = lib.directory.join("Trash/B.ARW");
        fs::rename(&paths[1], &trash).unwrap();
        lib.relocate(&paths[1], &trash).unwrap();
        assert_eq!(lib.assets(None).unwrap().len(), 3);
        assert_eq!(lib.assets(Some("ARW")).unwrap().len(), 3);
        assert_eq!(lib.summary().unwrap().assets, 1);
        assert_eq!(lib.summary().unwrap().rated, 0);
    }

    #[test]
    fn trashed_photographs_leave_imports_and_albums_until_restored() {
        trashed_photographs_leave_views(Mode::Session);
    }

    /// A catalog moves deleted photos into its own `Trash/` folder as a
    /// session does; they left Previous Import only in sessions (UXR4L-05).
    #[test]
    fn a_catalogs_trashed_photographs_leave_imports_and_albums_until_restored() {
        trashed_photographs_leave_views(Mode::Catalog);
    }

    fn trashed_photographs_leave_views(mode: Mode) {
        let d = tempfile::tempdir().unwrap();
        let lib = Library::create(&d.path().join("Job"), "Job", mode).unwrap();
        let paths = photos_in(&lib, &lib.manifest.capture.clone());
        fs::create_dir_all(lib.directory.join("Trash")).unwrap();
        {
            let _batch = lib.import_batch(ImportKind::Add);
            lib.add_files(&paths).unwrap();
        }
        let ids: Vec<_> = paths
            .iter()
            .map(|p| lib.asset_at(p).unwrap().unwrap().id)
            .collect();
        let album = lib.create_collection("Picks", None).unwrap();
        lib.add_to_collection(&album.id, &ids).unwrap();
        let smart = lib
            .create_smart_collection("All", None, &crate::query::Rule::everything())
            .unwrap();

        let trash = lib.directory.join("Trash/A.ARW");
        fs::rename(&paths[0], &trash).unwrap();
        lib.relocate(&paths[0], &trash).unwrap();
        // A disconnected or externally missing original remains in its albums.
        lib.set_missing_at(&paths[1], true).unwrap();
        assert_eq!(lib.previous_import_assets().unwrap().len(), 2);
        assert_eq!(lib.previous_import().unwrap().unwrap().count, 2);
        assert_eq!(lib.collection_paths(&album.id).unwrap().len(), 2);
        assert_eq!(lib.collection_paths(&smart.id).unwrap().len(), 2);
        let facets = lib
            .facets(
                &crate::query::Rule::everything(),
                &[crate::query::Field::Rating],
            )
            .unwrap();
        assert_eq!(
            facets[&crate::query::Field::Rating]
                .iter()
                .map(|v| v.count)
                .sum::<usize>(),
            2
        );

        assert!(lib.collections().unwrap().iter().all(|a| a.count == 2));
        assert_eq!(
            lib.search_count(&crate::query::Rule::everything()).unwrap(),
            2
        );
        fs::rename(&trash, &paths[0]).unwrap();
        lib.relocate(&trash, &paths[0]).unwrap();
        assert_eq!(lib.previous_import_assets().unwrap().len(), 3);
        assert_eq!(lib.collection_paths(&album.id).unwrap().len(), 3);
        assert!(lib.collections().unwrap().iter().all(|a| a.count == 3));
        lib.set_trashed_at(&paths[0], true).unwrap();
        // An absent file remains hidden until it is restored.
        assert_eq!(lib.previous_import_assets().unwrap().len(), 2);
        assert_eq!(lib.previous_import().unwrap().unwrap().count, 2);
        assert_eq!(lib.collection_paths(&album.id).unwrap().len(), 2);
        assert_eq!(
            lib.search_count(&crate::query::Rule::everything()).unwrap(),
            2
        );
        lib.set_trashed_at(&paths[0], false).unwrap();
        assert_eq!(lib.previous_import_assets().unwrap().len(), 3);
        assert_eq!(lib.collection_paths(&album.id).unwrap().len(), 3);
    }

    #[test]
    fn a_folder_is_added_with_its_sidecars_in_one_transaction() {
        let d = tempfile::tempdir().unwrap();
        let lib = session(d.path());
        let paths = photos(&lib);
        let report = {
            let _batch = lib.import_batch(ImportKind::Add);
            lib.add_files(&paths).unwrap()
        };
        assert_eq!((report.added.len(), report.failed.len()), (3, 0));
        assert_complete(&lib, &paths);
        let batch = lib.previous_import().unwrap().unwrap();
        assert_eq!((batch.kind, batch.count), (ImportKind::Add, 3));
        // Adding again finds them known; no new batch.
        let again = lib.add_files(&paths).unwrap();
        assert_eq!((again.added.len(), again.known.len()), (0, 3));
        assert_eq!(lib.previous_import().unwrap().unwrap().id, batch.id);
        assert_eq!(fs::read(&paths[0]).unwrap(), b"fixture A.ARW");
    }

    #[test]
    fn a_failure_mid_insert_keeps_no_photograph_and_a_retry_adds_them_complete() {
        for table in ["recipes", "versions", "metadata", "asset_imports"] {
            let d = tempfile::tempdir().unwrap();
            let lib = session(d.path());
            let paths = photos(&lib);
            lib.inject_write_failure(table).unwrap();
            {
                let _batch = lib.import_batch(ImportKind::Add);
                let error = lib.add_files(&paths).unwrap_err();
                assert!(
                    format!("{error:#}").contains("injected"),
                    "{table}: {error:#}"
                );
            }
            assert_eq!(
                lib.summary().unwrap().assets,
                0,
                "{table}: nothing half added"
            );
            assert!(lib.assets(None).unwrap().is_empty());
            assert_eq!(lib.previous_import().unwrap(), None, "{table}");
            lib.clear_write_failures().unwrap();
            let _batch = lib.import_batch(ImportKind::Add);
            let report = lib.add_files(&paths).unwrap();
            assert_eq!(report.added.len(), 3, "{table}");
            assert_complete(&lib, &paths);
            assert_eq!(lib.previous_import().unwrap().unwrap().count, 3);
        }
    }

    #[test]
    fn hot_folder_captures_join_one_batch_until_another_import() {
        captures_join_one_batch_until_another_import(ImportKind::HotFolder);
    }

    #[test]
    fn tethered_captures_join_one_batch_until_another_import() {
        captures_join_one_batch_until_another_import(ImportKind::Tether);
    }

    #[test]
    fn a_new_library_takes_tethered_captures_on_its_first_connection() {
        let d = tempfile::tempdir().unwrap();
        // No second connection that would migrate it on opening.
        let lib = session(d.path());
        let paths = photos(&lib);
        let _captures = lib.import_batch(ImportKind::Tether);
        assert_eq!(lib.add_files(&paths[..1]).unwrap().added.len(), 1);
        let batch = lib.previous_import().unwrap().unwrap();
        assert_eq!((batch.kind, batch.count), (ImportKind::Tether, 1));
    }

    fn captures_join_one_batch_until_another_import(kind: ImportKind) {
        let d = tempfile::tempdir().unwrap();
        let lib = session(d.path());
        let paths = photos(&lib);
        let other = Library::open(&lib.directory).unwrap();
        let _captures = lib.import_batch(kind);
        lib.add_files(&paths[..1]).unwrap();
        lib.add_files(&paths[1..2]).unwrap();
        let batch = lib.previous_import().unwrap().unwrap();
        assert_eq!((batch.kind, batch.count), (kind, 2));
        // An Add in another window becomes Previous Import...
        let added = capture_file(&lib, "D.ARW");
        {
            let _add = other.import_batch(ImportKind::Add);
            other.add_files(&[added]).unwrap();
        }
        assert_eq!(
            lib.previous_import().unwrap().unwrap().kind,
            ImportKind::Add
        );
        // ...and the next capture starts a new batch that shows it.
        lib.add_files(&paths[2..]).unwrap();
        let next = lib.previous_import().unwrap().unwrap();
        assert_eq!((next.kind, next.count), (kind, 1));
        assert_ne!(next.id, batch.id);
        assert_eq!(lib.previous_import_assets().unwrap()[0].path, paths[2]);
    }

    fn capture_file(lib: &Library, name: &str) -> PathBuf {
        let path = lib.directory.join("Capture").join(name);
        fs::write(&path, format!("fixture {name}")).unwrap();
        path
    }

    #[test]
    fn schema_5_batches_survive_the_migration_to_hot_folder_batches() {
        let d = tempfile::tempdir().unwrap();
        let lib = session(d.path());
        let paths = photos(&lib);
        {
            let _batch = lib.import_batch(ImportKind::Ingest);
            lib.add_files(&paths).unwrap();
        }
        let before = lib.previous_import().unwrap().unwrap();
        // Back to schema 5: batches limited to ingest, add and sync.
        lib.conn
            .execute_batch(concat!(
                include_str!("../tests/undo_0017.sql"),
                include_str!("../tests/undo_0016.sql"),
                include_str!("../tests/undo_0015.sql"),
                include_str!("../tests/undo_0014.sql"),
                include_str!("../tests/undo_0013.sql"),
                include_str!("../tests/undo_0012.sql"),
                include_str!("../tests/undo_0011.sql")
            ))
            .unwrap();
        lib.conn
            .execute_batch(
                "CREATE TABLE b5(id INTEGER PRIMARY KEY,
                   kind TEXT NOT NULL CHECK(kind IN ('ingest','add','sync')),
                   created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP);
                 INSERT INTO b5 SELECT * FROM import_batches;
                 CREATE TABLE a5(asset_id TEXT PRIMARY KEY REFERENCES assets(id) ON DELETE CASCADE,
                   batch_id INTEGER NOT NULL REFERENCES b5(id) ON DELETE CASCADE);
                 INSERT INTO a5 SELECT * FROM asset_imports;
                 DROP TABLE asset_imports; DROP TABLE import_batches;
                 ALTER TABLE b5 RENAME TO import_batches; ALTER TABLE a5 RENAME TO asset_imports;
                 CREATE INDEX asset_imports_batch ON asset_imports(batch_id);
                 ALTER TABLE assets DROP COLUMN companion_size;
                 ALTER TABLE assets DROP COLUMN companion_fingerprint; ALTER TABLE assets DROP COLUMN companion_sha256; DROP TABLE ingest_items;
                 PRAGMA user_version=5;",
            )
            .unwrap();
        assert!(
            lib.conn
                .execute("INSERT INTO import_batches(kind) VALUES('hotfolder')", [])
                .is_err()
        );
        drop(lib);
        let lib = Library::open(&d.path().join("Job")).unwrap();
        let version: u32 = lib
            .conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, crate::DB_SCHEMA_VERSION);
        assert_eq!(lib.previous_import().unwrap().unwrap(), before);
        assert_eq!(lib.previous_import_assets().unwrap().len(), 3);
        let broken: Vec<String> = lib
            .conn
            .prepare("PRAGMA foreign_key_check")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert!(broken.is_empty(), "{broken:?}");
        // Batches still go with their photographs.
        let a = lib.asset_at(&paths[0]).unwrap().unwrap();
        lib.conn
            .execute("DELETE FROM assets WHERE id=?", [&a.id])
            .unwrap();
        assert_eq!(lib.previous_import().unwrap().unwrap().count, 2);
        let _captures = lib.import_batch(ImportKind::HotFolder);
        lib.add_files(&[capture_file(&lib, "D.ARW")]).unwrap();
        assert_eq!(
            lib.previous_import().unwrap().unwrap().kind,
            ImportKind::HotFolder
        );
    }

    #[test]
    fn an_unreadable_sidecar_keeps_only_its_photograph_out() {
        let d = tempfile::tempdir().unwrap();
        let lib = session(d.path());
        let paths = photos(&lib);
        fs::write(lib.directory.join("Capture/C.ARW.rrdata"), b"{ not json").unwrap();
        let report = lib.add_files(&paths).unwrap();
        assert_eq!(report.added.len(), 2);
        assert_eq!(report.failed.len(), 1);
        assert!(
            report.failed[0].1.contains("C.ARW.rrdata"),
            "{:?}",
            report.failed
        );
        assert!(lib.asset_at(&paths[2]).unwrap().is_none());
        // Outside the session: refused, nothing registered.
        let outside = d.path().join("outside.ARW");
        fs::write(&outside, b"x").unwrap();
        assert_eq!(lib.add_files(&[outside]).unwrap().failed.len(), 1);
    }

    #[test]
    fn adoption_of_a_registered_photograph_is_all_or_nothing_and_never_replaces_an_edit() {
        let d = tempfile::tempdir().unwrap();
        let lib = session(d.path());
        let paths = photos(&lib);
        let a = lib.add_asset(&paths[0]).unwrap();
        let contents = Contents::read_sidecars(&paths[0]).unwrap();
        lib.inject_write_failure("recipes").unwrap();
        assert!(lib.adopt_contents(&a.id, &contents).is_err());
        assert!(
            !lib.metadata_initialized(&a.id).unwrap(),
            "metadata rolled back"
        );
        lib.clear_write_failures().unwrap();
        assert!(lib.adopt_contents(&a.id, &contents).unwrap());
        assert_eq!(lib.asset(&a.id).unwrap().rating, 4);
        lib.save_editor_state(&a.id, &json!({"rating":1,"tags":[],"adjustments":{}}))
            .unwrap();
        assert!(!lib.adopt_contents(&a.id, &contents).unwrap());
        assert_eq!(lib.asset(&a.id).unwrap().rating, 1);
    }
}
