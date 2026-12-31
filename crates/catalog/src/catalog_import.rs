//! Import from Catalog (G39): the work done in another Rawtonic catalog —
//! typically one made by Export as Catalog and edited on another computer —
//! brought into this catalog.
//!
//! The other library is read from a snapshot of its database
//! (`subset::snapshot_database`), never opened for writing. Each of its
//! photographs is matched to one here by its asset id (an exported catalog
//! keeps them), else by the SHA-256 of its original — recorded on both
//! sides, or read from both files when their size and content fingerprint
//! already agree. Never by file name.
//!
//! `review` sorts them into new, changed and unchanged; `apply` brings in
//! the new ones with everything that is theirs and, for changed ones,
//! what the photographer chose, in one transaction. Replacing an edit adds
//! the incoming state as a new step of the photograph's history, so Undo
//! and the History panel return to the state it replaced.
use crate::CatalogError;
use crate::error::ensure;
use crate::stacks::{Member, Stack};
use crate::{
    Library, Metadata, insert_root, portable_relative, prune_blobs, valid_copy_id, write_metadata,
    write_recipe,
};
use anyhow::{Context, Result};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};

/// How an incoming photograph relates to this catalog.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Status {
    New,
    Changed,
    Unchanged,
}

/// What to do with a changed photograph.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Choice {
    /// Its edits and metadata replace this catalog's; the replaced edit
    /// stays in the photograph's history.
    Replace,
    /// Nothing changes here.
    Keep,
    /// Its edit becomes a new virtual copy of the photograph here.
    VirtualCopy,
}

/// Which catalog changed a photograph since they last held the same state
/// (the export, or this catalog's last import of it).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Side {
    /// Only the other catalog: Replace brings its work.
    There,
    /// Only this catalog: Keep current keeps the newer work.
    Here,
    /// Both, or nothing records their common state: the photographer
    /// chooses; Keep current is the default.
    Both,
}

/// The file in an exported catalog's folder that records each photograph's
/// state at the export (`Baseline`), written by Export as Catalog.
pub const EXPORT_BASELINE: &str = "export-baseline.json";
/// This catalog's folder of the states an import left in common with each
/// other catalog (`<its id>.json`).
const IMPORT_BASELINES: &str = "import-baselines";

/// The file of this catalog's record for the other catalog `id`, when the
/// id is a plain name (a catalog id is a UUID; anything else, such as a
/// path, is not used as a file name).
fn import_record(directory: &Path, id: &str) -> Option<PathBuf> {
    (!id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
        .then(|| directory.join(IMPORT_BASELINES).join(format!("{id}.json")))
}

/// What two catalogs last held in common: per photograph (by its id in the
/// other catalog), a digest of each part an import compares.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Baseline {
    /// The catalog the states were in common with (Export as Catalog: the
    /// catalog exported from).
    pub origin: String,
    pub photos: BTreeMap<String, BTreeMap<String, String>>,
    /// The stacks both catalogs held after the last import, as stacks here
    /// (`None`: not recorded, then a stack changed there is not brought over
    /// on its own); in an Export as Catalog's record: the source's stacks
    /// over the exported photographs when it was exported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stacks: Option<Vec<Stack>>,
    /// In an Export as Catalog's record: the states the catalog exported
    /// from held in common with other catalogs (its own export's record and
    /// its imports', carried on), one per other catalog. A catalog exported
    /// from an exported catalog so still tells, back in the first, which
    /// side changed a photograph (A → B → C, C imported into A).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lineage: Vec<Baseline>,
}

/// The key of each photograph's record that says when it was recorded
/// (RFC 3339, UTC): of several records of a common state, the latest is
/// the one compared with. Not a part.
const RECORDED: &str = "@recorded";

fn now() -> String {
    jiff::Timestamp::now()
        .strftime("%Y-%m-%dT%H:%M:%S%.3fZ")
        .to_string()
}

/// Of the records `candidates` of one photograph (in order of preference),
/// the latest recorded; one without a time counts as the oldest.
fn latest<'a>(
    candidates: impl IntoIterator<Item = &'a BTreeMap<String, String>>,
) -> Option<&'a BTreeMap<String, String>> {
    let mut best: Option<&BTreeMap<String, String>> = None;
    for candidate in candidates {
        if best.is_none_or(|best| candidate.get(RECORDED) > best.get(RECORDED)) {
            best = Some(candidate);
        }
    }
    best
}

fn read_baseline(path: &Path) -> Option<Baseline> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// What two catalogs held in common, as a catalog exported from one of
/// them carries it: per other catalog, each of the photographs `ids`' latest
/// record from `records` (the exporting catalog's own records and those
/// its own export carried).
fn merge_lineage(records: Vec<Baseline>, ids: &BTreeSet<String>) -> Vec<Baseline> {
    let mut by_origin: BTreeMap<String, Baseline> = BTreeMap::new();
    for record in records {
        let merged = by_origin
            .entry(record.origin.clone())
            .or_insert_with(|| Baseline {
                origin: record.origin.clone(),
                ..Baseline::default()
            });
        for (id, parts) in record.photos {
            if !ids.contains(&id) {
                continue;
            }
            let newer = merged
                .photos
                .get(&id)
                .is_none_or(|kept| parts.get(RECORDED) > kept.get(RECORDED));
            if newer {
                merged.photos.insert(id, parts);
            }
        }
    }
    by_origin
        .into_values()
        .filter(|record| !record.photos.is_empty())
        .collect()
}

/// The common stack states of `imported` (the record of the last import) or,
/// where it holds none, those of the catalog exported from this one.
fn stack_baseline(imported: Option<Baseline>, exported: Option<Baseline>) -> Option<Vec<Stack>> {
    imported
        .and_then(|record| record.stacks)
        .or_else(|| exported.and_then(|record| record.stacks))
}

/// One photograph of the other catalog.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Incoming {
    /// Its asset id in the other catalog.
    pub id: String,
    /// The photograph it is here, if any.
    pub target: Option<String>,
    /// "id" or "sha256".
    pub matched_by: Option<&'static str>,
    pub status: Status,
    /// For a changed photograph, what differs: "edit", "copies",
    /// "copyFlags", "metadata", "captureTime", "eyes", "snapshots", "albums",
    /// "provenance" (the other catalog marks it as holding generated
    /// content, this one does not; Replace adds the mark, never removes it).
    pub changes: Vec<&'static str>,
    /// For a changed photograph, which catalog changed it since their last
    /// common state: the default is Replace only when the other alone did.
    pub side: Option<Side>,
    /// Where the other catalog has the original.
    pub path: PathBuf,
    /// Whether that file is there now.
    pub available: bool,
}

/// What `apply` does with each photograph (by its id in the other catalog).
#[derive(Debug, Clone, Default)]
pub struct Plan {
    /// New photographs and where their original is for this catalog (the
    /// file the other catalog refers to, or a verified copy of it).
    pub new: Vec<(String, PathBuf)>,
    /// Changed photographs and what to do with each.
    pub changed: Vec<Changed>,
    /// The import batch kind of the new ones: "add" or "ingest" (copied).
    pub batch_kind: &'static str,
    /// The name of the snapshot that keeps an edit Replace replaces.
    pub before: String,
    /// The name of the snapshot that keeps the other catalog's edit Keep
    /// current does not take (`set_aside`).
    pub kept_name: String,
    /// The other library's stacks to bring in (those holding an imported
    /// photograph, or one whose stack changed there alone), their members
    /// named as they are here (`stacks::sync_stack`).
    pub stacks: Vec<Stack>,
    /// The stack states both catalogs held at the last import (`None`: not
    /// recorded: stacks only complete, as `stacks::merge_stack`).
    pub common_stacks: Option<Vec<Stack>>,
    /// The photographs here that the other library holds (by their id here):
    /// the only ones its stacks can speak of.
    pub known_here: HashSet<String>,
    /// Ids of the other library's stacks the photographer chose to leave as
    /// they are (they still complete, as `merge_stack` does).
    pub stacks_left: HashSet<String>,
}

/// A changed photograph of a `Plan`.
#[derive(Debug, Clone)]
pub struct Changed {
    /// Its id in the other catalog.
    pub incoming: String,
    /// The photograph here.
    pub target: String,
    pub choice: Choice,
    /// What differs (`Incoming::changes`): Replace takes only those.
    pub changes: Vec<&'static str>,
    /// Which catalog changed it (`Incoming::side`): the work of a side
    /// that changed it and loses is kept (`set_aside`).
    pub side: Option<Side>,
}

/// Metadata of a photograph that one side changed and the import did not
/// keep in the photograph (Keep current: the other catalog's; Replace: the
/// one replaced here), kept in the import's report so no rating, label or
/// keyword set on either computer is lost unseen.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SetAside {
    /// The photograph here.
    pub asset: String,
    /// Its file name.
    pub name: String,
    /// Whose metadata the photograph has now: "here" (Keep current) or
    /// "there" (Replace).
    pub kept: &'static str,
    pub here: Metadata,
    pub there: Metadata,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub added: usize,
    /// The import batch the new photographs form (Previous Import).
    pub batch: Option<i64>,
    pub replaced: usize,
    pub virtual_copies: usize,
    pub kept: usize,
    pub albums_created: usize,
    /// Stacks made or extended here.
    pub stacks: usize,
    /// The photographs here whose edits or copies changed (their derived
    /// editor sidecars are to be written again).
    pub touched: Vec<String>,
    /// What puts back the metadata Replace replaced (`travel_import`); the
    /// replaced edit is a step of the photograph's history.
    pub undo: Vec<crate::xmp_review::XmpUndo>,
    /// The other catalog's edits Keep current kept as a snapshot.
    pub snapshots_kept: usize,
    /// The metadata a side changed that the photograph does not have now.
    pub set_aside: Vec<SetAside>,
}

/// What a photograph carries that an import compares, with resources
/// named by their content (a LUT copied into an exported catalog is the
/// same LUT).
#[derive(Debug, PartialEq)]
struct Facts {
    edit: Option<Value>,
    copies: BTreeMap<String, Value>,
    /// Each virtual copy's own flag (schema 35), compared on its own: a
    /// baseline recorded before it has none, so which side changed one is
    /// then unknown.
    copy_flags: BTreeMap<String, i8>,
    metadata: Metadata,
    capture: Option<Value>,
    eyes: Vec<(i64, Option<String>)>,
    snapshots: BTreeSet<(String, String, String)>,
}

/// Resource references replaced by the SHA-256 of the file they name, read
/// once per file. `root` resolves relative references.
struct Digests {
    cache: HashMap<PathBuf, Option<String>>,
}

impl Digests {
    fn normalize(&mut self, value: &mut Value, root: &Path) {
        self.normalize_within(value, root, None);
    }

    /// `normalize`, with a file that is not there — no content to compare —
    /// replaced by its place within `within` (else the reference as it is;
    /// `None` keeps it as it is, as the persisted import baselines do):
    /// one resource copied into a library sits at the same place within it
    /// wherever it came from, so the same missing file compares equal from
    /// either side.
    fn normalize_within(&mut self, value: &mut Value, root: &Path, within: Option<&Path>) {
        rawtonic_metadata::resources::visit(value, &mut |path| {
            let file = match rawtonic_metadata::resources::relative(path) {
                Some(relative) => crate::native_join(root, &relative.to_string_lossy()),
                None => PathBuf::from(path.as_str()),
            };
            let digest = self
                .cache
                .entry(file.clone())
                .or_insert_with(|| {
                    file.is_file()
                        .then(|| {
                            crate::checksum::sha256_file(&file, &AtomicBool::new(false))
                                .ok()
                                .flatten()
                        })
                        .flatten()
                })
                .clone();
            if let Some(digest) = digest {
                *path = format!("sha256:{digest}");
                return;
            }
            // Baselines of import/export keep the plain reference (their
            // recorded digests predate this fallback); only the snapshot
            // comparison names a missing file by its place.
            let Some(within) = within else {
                return;
            };
            let place = match rawtonic_metadata::resources::relative(path) {
                Some(relative) => relative.to_path_buf(),
                None => match Path::new(path).strip_prefix(within).ok() {
                    Some(inside) => inside.to_path_buf(),
                    None => PathBuf::from(path.as_str()),
                },
            };
            *path = format!("file:{}", place.to_string_lossy());
        });
    }
}

impl Library {
    /// The primary version's current edit as stored (blobs read back), its
    /// rating and keywords left out (the metadata holds them).
    fn stored_edit(&self, asset: &str) -> Result<Option<Value>> {
        let version = self.primary_version(asset)?;
        Ok(self.recipe(&version)?.and_then(|recipe| {
            let mut state = recipe.get("editor_state").cloned()?;
            // An edit back to the defaults (`UNEDITED`) is no edit.
            if state.get("adjustments").is_none_or(Value::is_null) {
                return None;
            }
            if let Some(map) = state.as_object_mut() {
                map.remove("rating");
                map.remove("tags");
            }
            Some(state)
        }))
    }

    fn import_facts(&self, asset: &str, root: &Path, digests: &mut Digests) -> Result<Facts> {
        let mut edit = self.stored_edit(asset)?;
        if let Some(edit) = edit.as_mut() {
            digests.normalize(edit, root);
        }
        let mut copies = BTreeMap::new();
        let mut copy_flags = BTreeMap::new();
        let rows: Vec<(String, Option<String>, i8)> = self
            .conn
            .prepare(
                "SELECT name,legacy_state,flag FROM versions WHERE asset_id=? AND is_primary=0",
            )?
            .query_map([asset], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?;
        for (name, text, flag) in rows {
            let mut value: Value = text
                .as_deref()
                .map(serde_json::from_str)
                .transpose()?
                .unwrap_or(Value::Null);
            digests.normalize(&mut value, root);
            copy_flags.insert(name.clone(), flag);
            copies.insert(name, value);
        }
        let eyes = self
            .conn
            .prepare("SELECT face,override_state FROM face_eyes WHERE asset_id=? ORDER BY face")?
            .query_map([asset], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        // Of the photograph and of its virtual copies (by the copy's id).
        let snapshots = self
            .conn
            .prepare(
                "SELECT CASE WHEN v.is_primary=1 THEN '' ELSE v.name END || '/' || s.id,s.name,s.adjustments
                 FROM snapshots s JOIN versions v ON v.id=s.version_id WHERE v.asset_id=?",
            )?
            .query_map([asset], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, String>(2)?)))?
            .collect::<rusqlite::Result<Vec<(String, String, String)>>>()?
            .into_iter()
            .map(|(key, name, text)| -> Result<(String, String, String)> {
                // Resources named by their content, as for edits.
                let mut adjustments: Value = serde_json::from_str(&text)?;
                digests.normalize(&mut adjustments, root);
                Ok((key, name, serde_json::to_string(&adjustments)?))
            })
            .collect::<Result<_>>()?;
        Ok(Facts {
            edit,
            copies,
            copy_flags,
            metadata: self.metadata(asset)?,
            capture: self
                .capture_override(asset)?
                .map(serde_json::to_value)
                .transpose()?
                .or(self
                    .conn
                    .query_row(
                        "SELECT wall_time FROM pending_capture_times WHERE asset_id=?",
                        [asset],
                        |r| r.get::<_, String>(0),
                    )
                    .optional()?
                    .map(|wall_time| serde_json::json!({ "pendingWallTime": wall_time }))),
            eyes,
            snapshots,
        })
    }

    /// A digest of each part of `asset` an import compares (`Facts` and its
    /// albums by name), resources by content.
    fn import_digests(
        &self,
        asset: &str,
        root: &Path,
        digests: &mut Digests,
    ) -> Result<BTreeMap<String, String>> {
        let facts = self.import_facts(asset, root, digests)?;
        let hash = |value: String| -> String { rawtonic_fs::sha256_hex(value.as_bytes()) };
        let mut out = BTreeMap::new();
        out.insert("edit".into(), hash(serde_json::to_string(&facts.edit)?));
        out.insert("copies".into(), hash(serde_json::to_string(&facts.copies)?));
        out.insert(
            "copyFlags".into(),
            hash(serde_json::to_string(&facts.copy_flags)?),
        );
        out.insert(
            "metadata".into(),
            hash(serde_json::to_string(&facts.metadata)?),
        );
        out.insert(
            "captureTime".into(),
            hash(serde_json::to_string(&facts.capture)?),
        );
        out.insert("eyes".into(), hash(serde_json::to_string(&facts.eyes)?));
        out.insert(
            "snapshots".into(),
            hash(serde_json::to_string(&facts.snapshots)?),
        );
        // Each snapshot by its id, so a change of one that was there in
        // common (renamed, settings updated, deleted) is told from one added.
        for (key, name, adjustments) in &facts.snapshots {
            out.insert(
                format!("snapshot/{key}"),
                hash(serde_json::to_string(&(name, adjustments))?),
            );
        }
        out.insert(
            "albums".into(),
            hash(serde_json::to_string(&self.album_paths(asset)?)?),
        );
        Ok(out)
    }

    /// The albums holding `asset` by their name and the names of the groups
    /// above them ("Weddings/Smith"): the same in both catalogs; a virtual
    /// copy's membership with `?vc=<copy>` after it.
    fn album_paths(&self, asset: &str) -> Result<BTreeSet<String>> {
        let mut out = BTreeSet::new();
        for (id, copy) in self.album_memberships(asset)? {
            let mut names = Vec::new();
            let mut next = Some(id);
            while let Some(id) = next {
                let (name, parent): (String, Option<String>) = self.conn.query_row(
                    "SELECT name,parent FROM collections WHERE id=?",
                    [&id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?;
                names.push(name);
                next = parent;
            }
            names.reverse();
            let member = if copy.is_empty() {
                String::new()
            } else {
                format!("?vc={copy}")
            };
            out.insert(names.join("/") + &member);
        }
        Ok(out)
    }

    /// Every photograph's state now, as the record of an Export as Catalog
    /// of this (new) catalog from the catalog at `source` (id `origin`),
    /// whose stacks over the exported photographs (`stacks`, whole) are the
    /// common stacks. It carries what `source` held in common with other
    /// catalogs (`Baseline::lineage`).
    pub fn export_baseline(
        &self,
        origin: &str,
        source: &Path,
        stacks: Vec<Stack>,
    ) -> Result<Baseline, CatalogError> {
        let mut digests = Digests {
            cache: HashMap::new(),
        };
        let mut photos = BTreeMap::new();
        let recorded = now();
        for asset in self.assets(None)? {
            let mut parts = self.import_digests(&asset.id, &self.directory, &mut digests)?;
            parts.insert(RECORDED.into(), recorded.clone());
            photos.insert(asset.id.clone(), parts);
        }
        // The source's records: its own export's (and what that carried)
        // and its imports'.
        let mut records = Vec::new();
        if let Some(mut exported) = read_baseline(&source.join(EXPORT_BASELINE)) {
            records.append(&mut exported.lineage);
            records.push(exported);
        }
        if let Ok(entries) = std::fs::read_dir(source.join(IMPORT_BASELINES)) {
            for entry in entries.flatten() {
                if let Some(record) = read_baseline(&entry.path()) {
                    records.push(record);
                }
            }
        }
        records.retain(|record| record.origin != origin);
        let ids: BTreeSet<String> = photos.keys().cloned().collect();
        Ok(Baseline {
            origin: origin.to_string(),
            stacks: Some(stacks),
            lineage: merge_lineage(records, &ids),
            photos,
        })
    }

    /// The records of the states this catalog and `other` (at `other_dir`)
    /// held in common, in order of preference: this catalog's record of its
    /// last import of `other`; `other`'s record of being exported from this
    /// catalog; and when `other` was exported from a third catalog, this
    /// catalog's record of importing from that one, then what `other`
    /// carries of that one's common states with this catalog. Each
    /// photograph is compared with its latest record among them (`latest`).
    fn photo_baselines(&self, other: &Library, other_dir: &Path) -> Vec<Baseline> {
        let mine = |id: &str| import_record(&self.directory, id).and_then(|f| read_baseline(&f));
        let mut out: Vec<Baseline> = mine(&other.manifest.id).into_iter().collect();
        if let Some(exported) = read_baseline(&other_dir.join(EXPORT_BASELINE)) {
            if exported.origin == self.manifest.id {
                out.push(exported);
            } else {
                out.extend(mine(&exported.origin));
                out.extend(
                    exported
                        .lineage
                        .into_iter()
                        .filter(|record| record.origin == self.manifest.id),
                );
            }
        }
        out
    }

    /// The common states recorded for photographs of `other` (at
    /// `other_dir`): this catalog's last import of it, else its own record
    /// of being exported from this catalog. A record of an export from
    /// another catalog says nothing about this one.
    fn baselines(&self, other: &Library, other_dir: &Path) -> (Option<Baseline>, Option<Baseline>) {
        let imported =
            import_record(&self.directory, &other.manifest.id).and_then(|f| read_baseline(&f));
        let exported = read_baseline(&other_dir.join(EXPORT_BASELINE))
            .filter(|baseline| baseline.origin == self.manifest.id);
        (imported, exported)
    }

    /// The stack states this catalog and `other` held after the last import
    /// from it, or at the export of that catalog from this one (`None`: not
    /// recorded, then a stack changed there is not brought over on its own).
    pub fn common_stacks(&self, other: &Library, other_dir: &Path) -> Option<Vec<Stack>> {
        let (imported, exported) = self.baselines(other, other_dir);
        stack_baseline(imported, exported)
    }

    /// Records the stack states both catalogs hold now (`stack_import_common`),
    /// so a later import tells a stack changed there from one changed here.
    pub fn record_stacks(&self, other: &Library, stacks: Vec<Stack>) -> Result<(), CatalogError> {
        let Some(file) = import_record(&self.directory, &other.manifest.id) else {
            return Ok(());
        };
        let mut record: Baseline = read_baseline(&file).unwrap_or_default();
        record.origin = other.manifest.id.clone();
        record.stacks = Some(stacks);
        std::fs::create_dir_all(self.directory.join(IMPORT_BASELINES))?;
        rawtonic_fs::atomic_write(&file, serde_json::to_vec_pretty(&record)?)?;
        Ok(())
    }

    /// The stacks of `other`, their members named as here (`here`: asset id
    /// there → here); a member that is not here is left out.
    pub fn stacks_as_here(
        other: &Library,
        here: &HashMap<&str, &str>,
    ) -> Result<Vec<Stack>, CatalogError> {
        Ok(other
            .stacks()?
            .into_iter()
            .map(|mut stack| {
                stack.members = stack
                    .members
                    .into_iter()
                    .filter_map(|m| {
                        Some(Member {
                            asset_id: here.get(m.asset_id.as_str())?.to_string(),
                            copy: m.copy,
                        })
                    })
                    .collect();
                stack
            })
            .collect())
    }

    /// Records, after an import from `other`, the photographs whose state
    /// is now the same in both catalogs (`pairs`: their id there and here),
    /// so a later import tells which side changed them since. When `other`
    /// was exported from a third catalog, the parts it has not changed
    /// since are that catalog's state at the export: they are recorded as
    /// in common with it too (a later catalog exported from it then tells
    /// which side changed them).
    pub fn record_import(
        &self,
        other: &Library,
        other_dir: &Path,
        pairs: &[(String, String)],
    ) -> Result<(), CatalogError> {
        let mut digests = Digests {
            cache: HashMap::new(),
        };
        let baselines = self.photo_baselines(other, other_dir);
        let exported = read_baseline(&other_dir.join(EXPORT_BASELINE)).filter(|record| {
            record.origin != self.manifest.id && record.origin != other.manifest.id
        });
        let recorded = now();
        let mut theirs_parent: Vec<(String, BTreeMap<String, String>)> = Vec::new();
        // Another catalog's id that is no plain name: nothing recorded (a
        // later import only asks more).
        let Some(file) = import_record(&self.directory, &other.manifest.id) else {
            return Ok(());
        };
        let mut record: Baseline = read_baseline(&file).unwrap_or_default();
        record.origin = other.manifest.id.clone();
        for (incoming, target) in pairs {
            let theirs = other.import_digests(incoming, other_dir, &mut digests)?;
            let ours = self.import_digests(target, &self.directory, &mut digests)?;
            // Part by part: a part the same in both now is their new common
            // state; one that differs (an album or virtual copy only here, a
            // replaced edit kept as a snapshot here) keeps the state recorded
            // before, else none (a later import counts it as both sides).
            let mut common = latest(baselines.iter().filter_map(|b| b.photos.get(incoming)))
                .cloned()
                .unwrap_or_default();
            for (part, digest) in &theirs {
                if ours.get(part) == Some(digest) {
                    common.insert(part.clone(), digest.clone());
                }
            }
            common.insert(RECORDED.into(), recorded.clone());
            record.photos.insert(incoming.clone(), common);
            if let Some(then) = exported.as_ref().and_then(|b| b.photos.get(incoming)) {
                let unchanged: BTreeMap<String, String> = theirs
                    .iter()
                    .filter(|(part, digest)| {
                        ours.get(*part) == Some(*digest) && then.get(*part) == Some(*digest)
                    })
                    .map(|(part, digest)| (part.clone(), digest.clone()))
                    .collect();
                theirs_parent.push((incoming.clone(), unchanged));
            }
        }
        std::fs::create_dir_all(self.directory.join(IMPORT_BASELINES))?;
        rawtonic_fs::atomic_write(&file, serde_json::to_vec_pretty(&record)?)?;
        if let Some(parent) = exported
            && !theirs_parent.is_empty()
            && let Some(file) = import_record(&self.directory, &parent.origin)
        {
            let mut record: Baseline = read_baseline(&file).unwrap_or_default();
            record.origin = parent.origin.clone();
            for (id, unchanged) in theirs_parent {
                let mut common = record.photos.get(&id).cloned().unwrap_or_default();
                common.extend(unchanged);
                common.insert(RECORDED.into(), recorded.clone());
                record.photos.insert(id, common);
            }
            rawtonic_fs::atomic_write(&file, serde_json::to_vec_pretty(&record)?)?;
        }
        Ok(())
    }

    /// Puts back (`back`) or applies again the metadata an import replaced,
    /// all of them or none: a photograph whose metadata changed since is
    /// left as it is and the step refused.
    pub fn travel_import(
        &self,
        steps: &[crate::xmp_review::XmpUndo],
        back: bool,
    ) -> Result<(), CatalogError> {
        let tx = self.conn.unchecked_transaction()?;
        for step in steps {
            let (to, from) = if back {
                (&step.before, &step.after)
            } else {
                (&step.after, &step.before)
            };
            let metadata: Metadata = serde_json::from_str(to)?;
            metadata.validate()?;
            let written = tx.execute(
                // The XMP beside it is written from the restored metadata
                // (pending): its checksum stays the one of the file as it
                // is now, so the next sync tells no outside change.
                "UPDATE metadata SET rating=?,label=?,flag=?,data=?,xmp_status='pending',from_camera=?
                 WHERE asset_id=? AND data=?",
                params![
                    metadata.rating,
                    metadata.label,
                    metadata.flag,
                    to,
                    back && step.from_camera,
                    step.asset,
                    from
                ],
            )?;
            ensure!(
                written == 1,
                "A photograph's metadata was changed since the import; nothing was put back"
            );
            tx.execute(
                "UPDATE assets SET search_text=? WHERE id=?",
                params![crate::search_text(&metadata), step.asset],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// The albums holding `asset` or one of its virtual copies, by id, each
    /// with the member: '' for the photograph, else the copy's id. A copy
    /// the library forgot (its sidecar in the Trash) is in none: its kept
    /// memberships wait for its Undo there.
    fn album_memberships(&self, asset: &str) -> Result<Vec<(String, String)>> {
        Ok(self
            .conn
            .prepare(
                "SELECT c.id,ca.copy FROM collection_assets ca JOIN collections c ON c.id=ca.collection_id
                 WHERE ca.asset_id=? AND c.kind='album' AND (ca.copy='' OR EXISTS(
                   SELECT 1 FROM versions v WHERE v.asset_id=ca.asset_id AND v.name=ca.copy AND v.is_primary=0))
                 ORDER BY c.id,ca.copy",
            )?
            .query_map([asset], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// The album here that stands for album `id` of `other`: the same id,
    /// else an album of the same name in the group that stands for its
    /// group (top level for top level). None: it is to be made.
    fn matching_album(&self, other: &Library, id: &str) -> Result<Option<String>> {
        if self
            .conn
            .query_row("SELECT 1 FROM collections WHERE id=?", [id], |_| Ok(()))
            .optional()?
            .is_some()
        {
            return Ok(Some(id.to_string()));
        }
        let (name, kind, parent): (String, String, Option<String>) = other.conn.query_row(
            "SELECT name,kind,parent FROM collections WHERE id=?",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        let parent = match parent {
            Some(parent) => match self.matching_album(other, &parent)? {
                Some(here) => Some(here),
                None => return Ok(None),
            },
            None => None,
        };
        Ok(self
            .conn
            .query_row(
                "SELECT id FROM collections WHERE name=? AND kind=? AND parent IS ?",
                params![name, kind, parent],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// The photograph here that `incoming` (of `other`) is: same asset id,
    /// else the same original by SHA-256.
    fn match_incoming(
        &self,
        other: &Library,
        incoming: &crate::Asset,
        claimed: &std::collections::HashSet<String>,
    ) -> Result<Option<(String, &'static str)>> {
        if self
            .conn
            .query_row(
                "SELECT 1 FROM assets WHERE id=?",
                [&incoming.id],
                |_| Ok(()),
            )
            .optional()?
            .is_some()
        {
            return Ok(Some((incoming.id.clone(), "id")));
        }
        let stored: Option<String> = other.conn.query_row(
            "SELECT sha256 FROM assets WHERE id=?",
            [&incoming.id],
            |r| r.get(0),
        )?;
        if let Some(sha) = &stored {
            let found: Vec<String> = self
                .conn
                .prepare("SELECT id FROM assets WHERE sha256=? ORDER BY id")?
                .query_map([sha], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            if let Some(found) = found.into_iter().find(|id| !claimed.contains(id)) {
                return Ok(Some((found, "sha256")));
            }
        }
        // Not recorded on one side: the same size and content fingerprint
        // are a candidate, proven by both files' SHA-256.
        let candidates: Vec<(String, Option<String>)> = self
            .conn
            .prepare("SELECT id,sha256 FROM assets WHERE size=? AND fingerprint=?")?
            .query_map(params![incoming.size as i64, incoming.fingerprint], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        if candidates.is_empty() {
            return Ok(None);
        }
        let never = AtomicBool::new(false);
        let incoming_sha = match stored {
            Some(sha) => Some(sha),
            None if incoming.path.is_file() => {
                crate::checksum::sha256_file(&incoming.path, &never)?
            }
            None => None,
        };
        let Some(incoming_sha) = incoming_sha else {
            return Ok(None);
        };
        for (id, sha) in candidates {
            if claimed.contains(&id) {
                continue;
            }
            let sha = match sha {
                Some(sha) => Some(sha),
                None => {
                    let path = self.asset(&id)?.path;
                    if path.is_file() {
                        crate::checksum::sha256_file(&path, &never)?
                    } else {
                        None
                    }
                }
            };
            if sha.as_deref() == Some(incoming_sha.as_str()) {
                return Ok(Some((id, "sha256")));
            }
        }
        Ok(None)
    }

    /// Sorts every photograph of `other` (a snapshot of the catalog at
    /// `other_dir`) into new, changed and unchanged for this catalog.
    /// Reads only.
    pub fn review_import(
        &self,
        other: &Library,
        other_dir: &Path,
    ) -> Result<Vec<Incoming>, CatalogError> {
        let mut digests = Digests {
            cache: HashMap::new(),
        };
        let (imported, exported) = self.baselines(other, other_dir);
        let photo_baselines = self.photo_baselines(other, other_dir);
        let mut out = Vec::new();
        // In the order the other library registered them, so that of two
        // copies of one file there the earlier keeps its match here, import
        // after import.
        let mut assets = other.assets(None)?;
        let order: HashMap<String, i64> = other
            .conn
            .prepare("SELECT id, rowid FROM assets")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        assets.sort_by_key(|asset| order.get(&asset.id).copied().unwrap_or(i64::MAX));
        // A photograph here is matched by at most one incoming photograph:
        // those with its asset id first, then copies of its file by
        // content (another copy of the same file there is a photograph of
        // its own: new here).
        let mut claimed: std::collections::HashSet<String> = std::collections::HashSet::new();
        for asset in &assets {
            if self
                .conn
                .query_row("SELECT 1 FROM assets WHERE id=?", [&asset.id], |_| Ok(()))
                .optional()?
                .is_some()
            {
                claimed.insert(asset.id.clone());
            }
        }
        for asset in assets {
            // The snapshot sees the other catalog's own photographs inside
            // its (temporary) folder: they are in the other catalog's.
            let path = match asset.path.strip_prefix(&other.directory) {
                Ok(relative) => other_dir.join(relative),
                Err(_) => asset.path.clone(),
            };
            let available = path.is_file();
            let found = self.match_incoming(
                other,
                &crate::Asset {
                    path: path.clone(),
                    ..asset.clone()
                },
                &claimed,
            )?;
            if let Some((target, "sha256")) = &found {
                claimed.insert(target.clone());
            }
            // A file this catalog holds already is that photograph (another
            // row for one file is never added): the first of the other
            // catalog's rows for it is compared with it, a further one is
            // the same photograph again and brings nothing.
            let found = match found {
                Some(found) => Some(found),
                None => match self.asset_at(&path)? {
                    Some(here) if claimed.insert(here.id.clone()) => Some((here.id, "file")),
                    Some(here) => {
                        out.push(Incoming {
                            id: asset.id,
                            target: Some(here.id),
                            matched_by: Some("file"),
                            status: Status::Unchanged,
                            changes: vec![],
                            side: None,
                            path,
                            available,
                        });
                        continue;
                    }
                    None => None,
                },
            };
            let Some((target, by)) = found else {
                out.push(Incoming {
                    id: asset.id,
                    target: None,
                    matched_by: None,
                    status: Status::New,
                    changes: vec![],
                    side: None,
                    path,
                    available,
                });
                continue;
            };
            let theirs = other.import_facts(&asset.id, other_dir, &mut digests)?;
            let ours = self.import_facts(&target, &self.directory, &mut digests)?;
            let mut changes = Vec::new();
            if theirs.edit != ours.edit {
                changes.push("edit");
            }
            if theirs
                .copies
                .iter()
                .any(|(name, state)| ours.copies.get(name) != Some(state))
            {
                changes.push("copies");
            }
            if theirs
                .copy_flags
                .iter()
                .any(|(name, flag)| ours.copy_flags.get(name) != Some(flag))
            {
                changes.push("copyFlags");
            }
            if theirs.metadata != ours.metadata
                || !theirs
                    .metadata
                    .rights_cleared
                    .same_as(&ours.metadata.rights_cleared)
            {
                changes.push("metadata");
            }
            if theirs.capture != ours.capture {
                changes.push("captureTime");
            }
            if theirs.eyes != ours.eyes {
                changes.push("eyes");
            }
            if !theirs.snapshots.is_subset(&ours.snapshots) {
                changes.push("snapshots");
            }
            let ours_albums = self.album_memberships(&target)?;
            for (album, copy) in other.album_memberships(&asset.id)? {
                match self.matching_album(other, &album)? {
                    Some(here) if ours_albums.iter().any(|(id, c)| *id == here && *c == copy) => {}
                    _ => {
                        changes.push("albums");
                        break;
                    }
                }
            }
            // The mark of generated content is only ever added by an import,
            // never dropped: it differs when the other catalog has it and
            // this one does not. It cannot conflict (nothing here is lost),
            // so it counts as the other catalog's change.
            let marked_there = other.has_generated_provenance(&asset.id)?
                && !self.has_generated_provenance(&target)?;
            if marked_there {
                changes.push("provenance");
            }
            let side = if changes.is_empty() {
                None
            } else if changes == ["provenance"] {
                Some(Side::There)
            } else {
                let baseline = latest(
                    photo_baselines
                        .iter()
                        .filter_map(|b| b.photos.get(&asset.id)),
                );
                Some(match baseline {
                    None => Side::Both,
                    Some(baseline) => {
                        let theirs_now =
                            other.import_digests(&asset.id, other_dir, &mut digests)?;
                        let ours_now =
                            self.import_digests(&target, &self.directory, &mut digests)?;
                        // Their edit is an earlier step of our history: we
                        // had it and went on.
                        let theirs_seen = match &theirs.edit {
                            Some(edit) if changes.contains(&"edit") => {
                                self.earlier_edits(&target, &mut digests)?.contains(edit)
                            }
                            _ => false,
                        };
                        let (mut there, mut here) = (false, false);
                        for part in &changes {
                            if *part == "provenance" {
                                there = true;
                                continue;
                            }
                            let then = baseline.get(*part);
                            let there_part =
                                theirs_now.get(*part) != then && !(*part == "edit" && theirs_seen);
                            // Snapshots: Replace adds theirs and updates
                            // those with the same id, never takes one here
                            // away. Ours added since are no conflict; one
                            // in common changed or deleted here is.
                            let here_part = if *part == "snapshots" {
                                baseline.iter().any(|(key, digest)| {
                                    key.starts_with("snapshot/")
                                        && ours_now.get(key) != Some(digest)
                                })
                            } else {
                                ours_now.get(*part) != then || (*part == "edit" && theirs_seen)
                            };
                            if !there_part && !here_part {
                                // Unclear which: the photographer decides.
                                there = true;
                                here = true;
                            }
                            there |= there_part;
                            here |= here_part;
                        }
                        match (there, here) {
                            (true, false) => Side::There,
                            (false, true) => Side::Here,
                            _ => Side::Both,
                        }
                    }
                })
            };
            out.push(Incoming {
                id: asset.id,
                target: Some(target),
                matched_by: Some(by),
                status: if changes.is_empty() {
                    Status::Unchanged
                } else {
                    Status::Changed
                },
                changes,
                side,
                path,
                available,
            });
        }
        // A stack changed there alone (its photographs themselves the same):
        // those photographs are offered as changed in their stack.
        if let Some(common) = stack_baseline(imported, exported) {
            let mut offered: HashSet<String> = HashSet::new();
            {
                let here: HashMap<&str, &str> = out
                    .iter()
                    .filter_map(|p| Some((p.id.as_str(), p.target.as_deref()?)))
                    .collect();
                let theirs = other.stacks()?;
                let known: HashSet<String> = here.values().map(|id| id.to_string()).collect();
                for (stack, mapped) in theirs.iter().zip(Self::stacks_as_here(other, &here)?) {
                    if self.stack_import_offered(&mapped, &common, &known)? {
                        offered.extend(stack.members.iter().map(|m| m.asset_id.clone()));
                    }
                }
            }
            for photo in &mut out {
                if !offered.contains(&photo.id) {
                    continue;
                }
                if photo.status == Status::Unchanged {
                    photo.status = Status::Changed;
                    photo.changes = vec!["stacks"];
                    photo.side = Some(Side::There);
                } else if photo.changes == ["provenance"] {
                    // Only the mark differs besides: the stack is offered
                    // as for an unchanged photograph.
                    photo.changes.push("stacks");
                }
            }
        }
        Ok(out)
    }

    /// The edits of the primary version's history before its current one,
    /// normalized like `facts`.
    fn earlier_edits(&self, asset: &str, digests: &mut Digests) -> Result<Vec<Value>> {
        let version = self.primary_version(asset)?;
        let ids: Vec<i64> = self
            .conn
            .prepare(
                "SELECT r.id FROM recipes r JOIN versions v ON v.id=r.version_id
                 WHERE r.version_id=? AND r.id != coalesce(v.head,-1)",
            )?
            .query_map([&version], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let mut out = Vec::new();
        for id in ids {
            let text: String =
                self.conn
                    .query_row("SELECT payload FROM recipes WHERE id=?", [id], |r| r.get(0))?;
            let mut value: Value = serde_json::from_str(&text)?;
            crate::load_blobs(&self.conn, &mut value)?;
            if let Some(mut state) = value.get("editor_state").cloned() {
                if let Some(map) = state.as_object_mut() {
                    map.remove("rating");
                    map.remove("tags");
                }
                digests.normalize(&mut state, &self.directory);
                out.push(state);
            }
        }
        Ok(out)
    }

    /// Applies `plan` with the photographs of `other` (a snapshot whose
    /// edit resources already name files of this catalog) in one
    /// transaction: nothing is applied when anything fails.
    pub fn apply_import(&self, other: &Library, plan: &Plan) -> Result<Report, CatalogError> {
        ensure!(
            self.manifest.mode == crate::Mode::Catalog,
            "Import from Catalog brings photographs into a catalog; sessions stay self-contained"
        );
        let database = other.directory.join(crate::layout::CATALOG_DATABASE);
        ensure!(database.is_file(), "No snapshot database");
        self.conn.execute(
            "ATTACH DATABASE ? AS other",
            [database.to_string_lossy().as_ref()],
        )?;
        let result = self.apply_attached(other, plan);
        let detached = self.conn.execute_batch("DETACH DATABASE other");
        let report = result?;
        detached?;
        Ok(report)
    }

    fn apply_attached(&self, other: &Library, plan: &Plan) -> Result<Report> {
        let tx = rusqlite::Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let mut report = Report::default();
        // Asset ids of the other catalog → photographs here.
        let mut here: Vec<(String, String)> = Vec::new();
        if !plan.new.is_empty() {
            report.batch = Some(add_new(&tx, self, plan)?);
            report.added = plan.new.len();
            report
                .touched
                .extend(plan.new.iter().map(|(id, _)| id.clone()));
            here.extend(plan.new.iter().map(|(id, _)| (id.clone(), id.clone())));
        }
        for changed in &plan.changed {
            let (incoming, target) = (&changed.incoming, &changed.target);
            match changed.choice {
                Choice::Keep => {
                    report.kept += 1;
                    // Their work, when they changed it: the edit one click
                    // away as a snapshot, the metadata in the report.
                    if changed.side != Some(Side::Here) {
                        if changed.changes.contains(&"edit")
                            && keep_their_edit(&tx, self, other, incoming, target, &plan.kept_name)?
                        {
                            report.snapshots_kept += 1;
                            report.touched.push(target.clone());
                        }
                        if changed.changes.contains(&"metadata") {
                            report.set_aside.push(SetAside {
                                asset: target.clone(),
                                name: file_name(self, target)?,
                                kept: "here",
                                here: self.metadata(target)?,
                                there: other.metadata(incoming)?,
                            });
                        }
                    }
                }
                Choice::Replace => {
                    // Ours, when we changed it (the replaced edit is a
                    // snapshot, see `replace`).
                    if changed.side != Some(Side::There) && changed.changes.contains(&"metadata") {
                        report.set_aside.push(SetAside {
                            asset: target.clone(),
                            name: file_name(self, target)?,
                            kept: "there",
                            here: self.metadata(target)?,
                            there: other.metadata(incoming)?,
                        });
                    }
                    report.undo.extend(replace(
                        &tx,
                        self,
                        other,
                        incoming,
                        target,
                        &changed.changes,
                        &plan.before,
                    )?);
                    here.push((incoming.clone(), target.clone()));
                    report.touched.push(target.clone());
                    report.replaced += 1;
                }
                Choice::VirtualCopy => {
                    as_virtual_copy(&tx, other, incoming, target)?;
                    report.touched.push(target.clone());
                    report.virtual_copies += 1;
                }
            }
        }
        for (incoming, target) in &here {
            for (album, copy) in other.album_memberships(incoming)? {
                let (id, created) = ensure_album(&tx, self, other, &album)?;
                report.albums_created += created;
                // A virtual copy's membership stays the copy's (copies keep
                // their ids across catalogs).
                tx.execute(
                    "INSERT OR IGNORE INTO collection_assets(collection_id,asset_id,copy) VALUES(?,?,?)",
                    params![id, target, copy],
                )?;
            }
        }
        // Stacks after every photograph and copy is in; a photograph in a
        // stack here stays in it.
        for stack in &plan.stacks {
            report.stacks += usize::from(
                crate::stacks::sync_stack(
                    &tx,
                    stack,
                    plan.common_stacks
                        .as_deref()
                        .filter(|_| !plan.stacks_left.contains(&stack.id)),
                    &plan.known_here,
                )?
                .is_some(),
            );
        }
        prune_blobs(&tx)?;
        tx.commit()?;
        Ok(report)
    }
}

/// The columns of `table` here (the snapshot was migrated to the same
/// schema), in order.
fn columns(tx: &Connection, table: &str) -> Result<Vec<String>> {
    Ok(tx
        .prepare(&format!("PRAGMA main.table_info({table})"))?
        .query_map([], |r| r.get::<_, String>(1))?
        .collect::<rusqlite::Result<_>>()?)
}

/// Copies the rows of `other.<table>` (aliased `o`, joined with `join`)
/// into `main.<table>`, each column as it is unless `set` gives an
/// expression for it.
fn copy_rows(tx: &Connection, table: &str, join: &str, set: &[(&str, &str)]) -> Result<usize> {
    let cols = columns(tx, table)?;
    let values: Vec<String> = cols
        .iter()
        .map(|col| {
            set.iter()
                .find(|(name, _)| name == col)
                .map(|(_, expr)| expr.to_string())
                .unwrap_or_else(|| format!("o.{col}"))
        })
        .collect();
    Ok(tx.execute(
        &format!(
            "INSERT INTO main.{table}({}) SELECT {} FROM other.{table} o {join}",
            cols.join(","),
            values.join(",")
        ),
        [],
    )?)
}

/// New photographs with all their records: versions and history, virtual
/// copies, snapshots, masks, metadata and keywords, capture-time
/// corrections, eye reads and calls; their asset ids stay.
fn add_new(tx: &Connection, lib: &Library, plan: &Plan) -> Result<i64> {
    tx.execute_batch(
        "CREATE TEMP TABLE IF NOT EXISTS import_new(id TEXT PRIMARY KEY, root TEXT NOT NULL, rel TEXT NOT NULL, missing INTEGER NOT NULL);
         DELETE FROM temp.import_new;",
    )?;
    for (id, path) in &plan.new {
        // The spelling the catalog registers (`asset_at`), so a file it holds
        // under another spelling is found taken below.
        let path = &crate::resolve_moved(path);
        let (root, rel) = match path.strip_prefix(&lib.directory) {
            Ok(relative) => ("session".to_string(), portable_relative(relative)?),
            Err(_) => {
                let parent = path.parent().context("No parent")?;
                let root = crate::one_root::root_for(tx, parent)?;
                insert_root(tx, &root, &parent.to_string_lossy())?;
                (
                    root,
                    portable_relative(Path::new(path.file_name().context("No filename")?))?,
                )
            }
        };
        tx.execute(
            "INSERT INTO temp.import_new(id,root,rel,missing) VALUES(?,?,?,?)",
            params![id, root, rel, !path.is_file()],
        )?;
        log::info!(
            "Import from Catalog adds {} as photograph {id} (record {root})",
            path.display()
        );
    }
    let taken: Option<String> = tx
        .query_row(
            "SELECT a.rel_path FROM temp.import_new n JOIN main.assets a ON a.root_id=n.root AND a.rel_path=n.rel",
            [],
            |r| r.get(0),
        )
        .optional()?;
    ensure!(
        taken.is_none(),
        "Another photograph of this catalog is registered at {}",
        taken.unwrap_or_default()
    );
    let recipe_offset: i64 =
        tx.query_row("SELECT coalesce(max(id),0) FROM main.recipes", [], |r| {
            r.get(0)
        })?;
    let snapshot_offset: i64 =
        tx.query_row("SELECT coalesce(max(key),0) FROM main.snapshots", [], |r| {
            r.get(0)
        })?;
    let ro = recipe_offset.to_string();
    let so = snapshot_offset.to_string();
    copy_rows(
        tx,
        "assets",
        "JOIN temp.import_new n ON n.id=o.id",
        &[
            ("root_id", "n.root"),
            ("rel_path", "n.rel"),
            ("missing", "n.missing"),
            ("trashed", "0"),
        ],
    )?;
    let new_asset = "WHERE o.asset_id IN (SELECT id FROM temp.import_new)";
    copy_rows(tx, "metadata", new_asset, &[("xmp_status", "'pending'")])?;
    copy_rows(tx, "versions", new_asset, &[("head", "NULL")])?;
    let new_version = "WHERE o.version_id IN (SELECT id FROM other.versions WHERE asset_id IN (SELECT id FROM temp.import_new))";
    let recipe_id = format!("o.id+{ro}");
    let recipe_parent = format!("o.parent+{ro}");
    // Parents before their children (the history's own references).
    let in_order = format!("{new_version} ORDER BY o.id");
    copy_rows(
        tx,
        "recipes",
        &in_order,
        &[("id", &recipe_id), ("parent", &recipe_parent)],
    )?;
    let snapshot_key = format!("o.key+{so}");
    copy_rows(tx, "snapshots", new_version, &[("key", &snapshot_key)])?;
    tx.execute_batch(&format!(
        "INSERT OR IGNORE INTO main.recipe_blobs(hash,data)
           SELECT b.hash,b.data FROM other.recipe_blobs b WHERE b.hash IN
             (SELECT hash FROM other.recipe_blob_refs WHERE recipe_id IN (SELECT o.id FROM other.recipes o {new_version})
              UNION SELECT hash FROM other.snapshot_blob_refs WHERE snapshot_key IN (SELECT o.key FROM other.snapshots o {new_version}));
         INSERT INTO main.recipe_blob_refs(recipe_id,hash)
           SELECT r.recipe_id+{ro},r.hash FROM other.recipe_blob_refs r WHERE r.recipe_id IN (SELECT o.id FROM other.recipes o {new_version});
         INSERT INTO main.snapshot_blob_refs(snapshot_key,hash)
           SELECT s.snapshot_key+{so},s.hash FROM other.snapshot_blob_refs s WHERE s.snapshot_key IN (SELECT o.key FROM other.snapshots o {new_version});
         UPDATE main.versions SET head=(SELECT o.head+{ro} FROM other.versions o WHERE o.id=main.versions.id)
           WHERE id IN (SELECT id FROM other.versions WHERE asset_id IN (SELECT id FROM temp.import_new));"
    ))?;
    copy_rows(tx, "masks", new_version, &[])?;
    for table in [
        "capture_overrides",
        "pending_capture_times",
        "eye_reads",
        "face_eyes",
        "image_hashes",
    ] {
        copy_rows(tx, table, new_asset, &[])?;
    }
    tx.execute(
        "INSERT INTO import_batches(kind) VALUES(?)",
        [plan.batch_kind],
    )?;
    let batch = tx.last_insert_rowid();
    tx.execute(
        "INSERT INTO asset_imports(asset_id,batch_id) SELECT id,? FROM temp.import_new",
        [batch],
    )?;
    tx.execute_batch("DELETE FROM temp.import_new")?;
    Ok(batch)
}

/// The edit an unedited photograph stores when an import replaces an edit
/// with none: it opens with the defaults of a never-edited photograph (as
/// `with_library_metadata` shows one), and has an edit of its own, so an
/// editor sidecar beside it is never adopted over it.
const UNEDITED: &str = r#"{"schema_version":1,"process_version":"rapidraw-1.6.4","adjustments":null,"editor_state":{"version":1,"adjustments":null},"layers":[]}"#;

/// The incoming photograph's edit, virtual copies, metadata, capture-time
/// correction, eye calls and snapshots replace the photograph's here (only
/// what differs). The edit is a new step of its history, and the edit it
/// replaces is kept as a snapshot named `before` (the app's Snapshots
/// panel brings it back); copies only here stay. Returns what puts the
/// replaced metadata back, when it replaced any.
fn replace(
    tx: &Connection,
    lib: &Library,
    other: &Library,
    incoming: &str,
    target: &str,
    changes: &[&str],
    before: &str,
) -> Result<Option<crate::xmp_review::XmpUndo>> {
    let mut undo = None;
    let version: String = tx.query_row(
        "SELECT id FROM versions WHERE asset_id=? AND is_primary=1",
        [target],
        |r| r.get(0),
    )?;
    let theirs = other.primary_version(incoming)?;
    if changes.contains(&"edit") {
        if let Some(adjustments) = lib
            .recipe(&version)?
            .and_then(|recipe| recipe.pointer("/editor_state/adjustments").cloned())
            .filter(Value::is_object)
        {
            crate::snapshots::insert(
                tx,
                &lib.directory,
                &version,
                &[crate::Snapshot::new(before, adjustments)?],
            )?;
        }
        let payload = match other.recipe(&theirs)? {
            Some(recipe) => serde_json::to_string(&recipe)?,
            None => UNEDITED.to_string(),
        };
        write_recipe(tx, &version, &payload)?;
    }
    if changes.contains(&"metadata") {
        let (before, xmp_hash, xmp_status, from_camera): (String, Option<String>, String, bool) =
            tx.query_row(
                "SELECT data,xmp_hash,xmp_status,from_camera FROM metadata WHERE asset_id=?",
                [target],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )?;
        let theirs = other.metadata(incoming)?;
        write_metadata(tx, target, &theirs)?;
        // `write_metadata` stores exactly this serialization.
        undo = Some(crate::xmp_review::XmpUndo {
            asset: target.to_string(),
            before,
            after: serde_json::to_string(&theirs)?,
            xmp_hash,
            xmp_status,
            from_camera,
            // The capture time comes over as a change of its own.
            capture_before: None,
            capture_after: None,
            xmp_capture: None,
        });
    }
    // The mark of generated content (an Edit With render) comes with the
    // photograph, whatever else differs, and is never cleared by an import,
    // so the export marking does not rest on the file's own XMP.
    carry_generated_mark(tx, other, incoming, target)?;
    // Their virtual copies (state, flag and snapshots); copies only here stay.
    let copies: Vec<(String, String, Option<String>, i8)> = other
        .conn
        .prepare(
            "SELECT id,name,legacy_state,flag FROM versions WHERE asset_id=? AND is_primary=0",
        )?
        .query_map([incoming], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    if changes.contains(&"copies")
        || changes.contains(&"copyFlags")
        || changes.contains(&"snapshots")
    {
        for (their_copy, name, state, flag) in copies {
            let existing: Option<String> = tx
                .query_row(
                    "SELECT id FROM versions WHERE asset_id=? AND name=? AND is_primary=0",
                    params![target, name],
                    |r| r.get(0),
                )
                .optional()?;
            let here = match existing {
                Some(here) => {
                    // Their flag only when their copies' flags changed (a
                    // snapshot-only change keeps the pick made here).
                    tx.execute(
                        "UPDATE versions SET legacy_state=?,flag=CASE WHEN ? THEN ? ELSE flag END WHERE id=?",
                        params![state, changes.contains(&"copyFlags"), flag, here],
                    )?;
                    here
                }
                None => {
                    let here = uuid::Uuid::new_v4().to_string();
                    tx.execute(
                        "INSERT INTO versions(id,asset_id,name,is_primary,legacy_state,flag) VALUES(?,?,?,0,?,?)",
                        params![here, target, name, state, flag],
                    )?;
                    here
                }
            };
            let snapshots = crate::snapshots::read(&other.conn, &lib.directory, &their_copy)?;
            crate::snapshots::upsert(tx, &lib.directory, &here, &snapshots)?;
        }
    }
    if changes.contains(&"snapshots") {
        let snapshots = crate::snapshots::read(&other.conn, &lib.directory, &theirs)?;
        crate::snapshots::upsert(tx, &lib.directory, &version, &snapshots)?;
    }
    let set_target = format!("'{}'", target.replace('\'', "''"));
    let theirs_only = format!("WHERE o.asset_id='{}'", incoming.replace('\'', "''"));
    if changes.contains(&"captureTime") {
        for table in ["capture_overrides", "pending_capture_times"] {
            tx.execute(&format!("DELETE FROM {table} WHERE asset_id=?"), [target])?;
            copy_rows(tx, table, &theirs_only, &[("asset_id", &set_target)])?;
        }
        crate::capture_time::apply_imported_capture_time(tx, target)?;
    }
    if changes.contains(&"eyes") {
        tx.execute("DELETE FROM face_eyes WHERE asset_id=?", [target])?;
        tx.execute("DELETE FROM eye_reads WHERE asset_id=?", [target])?;
        copy_rows(tx, "eye_reads", &theirs_only, &[("asset_id", &set_target)])?;
        copy_rows(tx, "face_eyes", &theirs_only, &[("asset_id", &set_target)])?;
    }
    Ok(undo)
}

/// The file name of the photograph `asset` here.
fn file_name(lib: &Library, asset: &str) -> Result<String> {
    Ok(lib
        .asset(asset)?
        .path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default())
}

/// Keeps the edit of `incoming` (of `other`) that Keep current leaves out
/// as a snapshot `name` of the photograph `target`, unless it has it
/// already (a snapshot, or a step of its history). Returns whether it made
/// one.
fn keep_their_edit(
    tx: &Connection,
    lib: &Library,
    other: &Library,
    incoming: &str,
    target: &str,
    name: &str,
) -> Result<bool> {
    let theirs = other.primary_version(incoming)?;
    let Some(adjustments) = other
        .recipe(&theirs)?
        .and_then(|recipe| recipe.pointer("/editor_state/adjustments").cloned())
        .filter(Value::is_object)
    else {
        return Ok(false);
    };
    let version: String = tx.query_row(
        "SELECT id FROM versions WHERE asset_id=? AND is_primary=1",
        [target],
        |r| r.get(0),
    )?;
    // Compared with resources named by their content: a snapshot read
    // back names them by absolute path, the incoming edit by the other
    // catalog's own reference. A resource that is gone has no content: it
    // compares by its place within its library instead — the snapshot's
    // names this catalog's, the incoming edit's the other's — so that the
    // same missing file is the same edit from either side.
    let mut digests = Digests {
        cache: HashMap::new(),
    };
    let mut wanted = adjustments.clone();
    digests.normalize_within(&mut wanted, &lib.directory, Some(&other.directory));
    let mut same_edit = |mut value: Value| {
        digests.normalize_within(&mut value, &lib.directory, Some(&lib.directory));
        value == wanted
    };
    let mut have = false;
    for snapshot in crate::snapshots::read(tx, &lib.directory, &version)? {
        if same_edit(snapshot.adjustments) {
            have = true;
            break;
        }
    }
    let payloads: Vec<String> = tx
        .prepare("SELECT payload FROM recipes WHERE version_id=?")?
        .query_map([&version], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut in_history = false;
    for text in payloads {
        if have {
            break;
        }
        let mut value: Value = serde_json::from_str(&text)?;
        crate::load_blobs(tx, &mut value)?;
        if let Some(earlier) = value.pointer("/editor_state/adjustments").cloned()
            && same_edit(earlier)
        {
            in_history = true;
            break;
        }
    }
    if have || in_history {
        return Ok(false);
    }
    crate::snapshots::insert(
        tx,
        &lib.directory,
        &version,
        &[crate::Snapshot::new(name, adjustments)?],
    )?;
    Ok(true)
}

/// The incoming photograph's edit as a new virtual copy here; the
/// photograph's own edit and metadata stay.
fn as_virtual_copy(tx: &Connection, other: &Library, incoming: &str, target: &str) -> Result<()> {
    // The copy is a render of their photograph: the mark comes with it too
    // (the review offers a photograph that differs only by it).
    carry_generated_mark(tx, other, incoming, target)?;
    let theirs = other.primary_version(incoming)?;
    let state = other
        .recipe(&theirs)?
        .and_then(|recipe| recipe.get("editor_state").cloned())
        .unwrap_or_else(|| serde_json::json!({"version": 1, "adjustments": null}));
    let taken: BTreeSet<String> = tx
        .prepare("SELECT name FROM versions WHERE asset_id=? AND is_primary=0")?
        .query_map([target], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let name = loop {
        let candidate = uuid::Uuid::new_v4().simple().to_string()[..6].to_string();
        if valid_copy_id(&candidate) && !taken.contains(&candidate) {
            break candidate;
        }
    };
    tx.execute(
        "INSERT INTO versions(id,asset_id,name,is_primary,legacy_state) VALUES(?,?,?,0,?)",
        params![
            uuid::Uuid::new_v4().to_string(),
            target,
            name,
            serde_json::to_string(&state)?
        ],
    )?;
    Ok(())
}

/// Gives `target` the mark of generated content its photograph `incoming`
/// has in `other` (never clears one: an import only adds the mark).
fn carry_generated_mark(
    tx: &Connection,
    other: &Library,
    incoming: &str,
    target: &str,
) -> Result<()> {
    let theirs: Option<String> = other
        .conn
        .query_row(
            "SELECT source_type FROM assets WHERE id=? AND generated_provenance=1",
            [incoming],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(source_type) = theirs {
        tx.execute(
            "UPDATE assets SET generated_provenance=1,source_type=? WHERE id=?",
            rusqlite::params![source_type, target],
        )?;
    }
    Ok(())
}

/// The album here standing for album `id` of `other`, made (with the
/// groups above it) when there is none. Returns its id and how many albums
/// and groups were made.
fn ensure_album(
    tx: &Connection,
    lib: &Library,
    other: &Library,
    id: &str,
) -> Result<(String, usize)> {
    if let Some(found) = lib.matching_album(other, id)? {
        return Ok((found, 0));
    }
    let (name, kind, parent, position): (String, String, Option<String>, i64) =
        other.conn.query_row(
            "SELECT name,kind,parent,position FROM collections WHERE id=?",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;
    let (parent, made) = match parent {
        Some(parent) => {
            let (here, made) = ensure_album(tx, lib, other, &parent)?;
            (Some(here), made)
        }
        None => (None, 0),
    };
    // Its own id when free (a later import finds it by id), else a new one.
    let free = tx
        .query_row("SELECT 1 FROM collections WHERE id=?", [id], |_| Ok(()))
        .optional()?
        .is_none();
    let new_id = if free {
        id.to_string()
    } else {
        uuid::Uuid::new_v4().to_string()
    };
    tx.execute(
        "INSERT INTO collections(id,name,parent,kind,position) VALUES(?,?,?,?,?)",
        params![new_id, name, parent, kind, position],
    )?;
    Ok((new_id, made + 1))
}

#[cfg(test)]
mod tests {
    use super::Digests;

    /// `text` has the form `pattern`, `d` standing for a digit.
    fn shape(text: &str, pattern: &str) -> bool {
        text.len() == pattern.len()
            && text.bytes().zip(pattern.bytes()).all(|(t, p)| match p {
                b'd' => t.is_ascii_digit(),
                _ => t == p,
            })
    }

    /// When a record was recorded: UTC to the millisecond (pinned, DEPC1).
    #[test]
    fn records_are_dated_in_utc_to_the_millisecond() {
        let now = super::now();
        assert!(shape(&now, "dddd-dd-ddTdd:dd:dd.dddZ"), "{now}");
    }
    use serde_json::json;
    use std::collections::HashMap;

    /// Baselines recorded before the snapshot fallback named a missing
    /// resource by its plain reference; `normalize` must still do so, or an
    /// untouched edit would differ from its baseline after an update.
    #[test]
    fn a_baseline_keeps_a_missing_resource_as_it_is() {
        let root = std::env::temp_dir().join("rawtonic-baseline-missing-resource");
        let reference = "rawtonic-resource:resources/gone/look.cube";
        let mut edit = json!({ "lutPath": reference });
        let mut digests = Digests {
            cache: HashMap::new(),
        };
        digests.normalize(&mut edit, &root);
        assert_eq!(edit, json!({ "lutPath": reference }));

        let mut snapshot = json!({ "lutPath": reference });
        digests.normalize_within(&mut snapshot, &root, Some(&root));
        assert_eq!(
            snapshot,
            json!({ "lutPath": "file:resources/gone/look.cube" })
        );
    }
}
