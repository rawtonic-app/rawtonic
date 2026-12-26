//! Import from Catalog (G39): brings the work of another Rawtonic catalog
//! (or session) — typically one made by Export as Catalog and edited on
//! another computer — into this catalog.
//!
//! The other library is never written: its database is read through a
//! snapshot in this catalog's `.cache` (migrated there when it is older),
//! its files only read. `review` lists what is new, changed and unchanged
//! (`rawtonic_catalog::catalog_import`); `import` reviews again, copies the
//! edit resources the imported photographs use into this catalog's
//! `resources/`, copies the originals of new photographs when asked — and
//! always those inside the other library's folder, which belong to it —
//! (verified, no clobber, staged and only put in place before the database
//! transaction, taken back when it fails) and applies everything in one
//! transaction.
use crate::IngestError;
use crate::catalog_export::folder_names;
use crate::error::ensure;
use crate::transfer::{ResourceCopier, check, copy_file};
use anyhow::{Context, Result};
use rawtonic_catalog::{
    Library, Mode,
    catalog_import::{Changed, Choice, Incoming, Plan, Report, Side, Status},
    portable::ResourceUse,
    stacks::Stack,
    subset::{read_manifest, snapshot_database},
};
use rawtonic_fs::Canonical;
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};

/// The other library, read through a snapshot of its database.
pub struct Source {
    /// Declared (so dropped) before the folder holding it: Windows cannot
    /// remove a database file that is still open.
    pub snapshot: Library,
    /// Holds the snapshot; removed when dropped.
    _temp: rawtonic_fs::staging::Staging,
    /// The other library's folder.
    pub directory: PathBuf,
}

/// Opens the library at `other` for import into `target` (a catalog).
pub fn open_source(target: &Library, other: &Path) -> Result<Source, IngestError> {
    ensure!(
        target.manifest.mode == Mode::Catalog,
        "Import from Catalog brings photographs into a catalog; a session stays self-contained"
    );
    let other = other
        .canonical()
        .with_context(|| format!("{} is not available", other.display()))?;
    ensure!(
        other != target.directory,
        "Choose another catalog than the open one"
    );
    let mut manifest = read_manifest(&other)?;
    let cache = target.directory.join(".cache");
    fs::create_dir_all(&cache)?;
    let temp = rawtonic_fs::staging::Staging::new_in(
        &cache,
        rawtonic_fs::staging::CATALOG_SNAPSHOT,
        &format!("Import from Catalog of {}", other.display()),
    )?;
    snapshot_database(&other, &manifest, temp.path())?;
    manifest.mode = Mode::Catalog;
    rawtonic_fs::atomic_write(
        &temp
            .path()
            .join(rawtonic_catalog::layout::manifest_name(Mode::Catalog)),
        serde_json::to_vec_pretty(&manifest)?,
    )?;
    // Opening migrates the snapshot (an older catalog), never the other.
    let snapshot = Library::open(temp.path())?;
    snapshot.check_integrity()?;
    Ok(Source {
        _temp: temp,
        snapshot,
        directory: other,
    })
}

/// What the review dialog shows.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Review {
    pub name: String,
    /// New and changed photographs (unchanged ones are only counted).
    pub photos: Vec<Incoming>,
    pub new: usize,
    pub changed: usize,
    pub unchanged: usize,
    /// Photographs inside a third library's folder: not imported (their
    /// latest edit is in that library).
    pub left_out: usize,
}

/// Whether `photo` lies inside a third library's folder (neither the other
/// catalog's nor this one's): that library holds its latest edit, so the
/// other catalog's record of it may be older. Such photographs are left out.
fn owned_elsewhere(target: &Library, source: &Source, photo: &Incoming) -> bool {
    rawtonic_catalog::session_for(&photo.path)
        .is_some_and(|library| library != source.directory && library != target.directory)
}

/// The photographs of the other library this import can take.
fn incoming(target: &Library, source: &Source) -> Result<(Vec<Incoming>, usize)> {
    let all = target.review_import(&source.snapshot, &source.directory)?;
    let count = all.len();
    let kept: Vec<Incoming> = all
        .into_iter()
        .filter(|photo| !owned_elsewhere(target, source, photo))
        .collect();
    let left_out = count - kept.len();
    Ok((kept, left_out))
}

pub fn review(target: &Library, source: &Source) -> Result<Review, IngestError> {
    let (all, left_out) = incoming(target, source)?;
    let count = |status| all.iter().filter(|p| p.status == status).count();
    Ok(Review {
        left_out,
        name: source.snapshot.manifest.name.clone(),
        new: count(Status::New),
        changed: count(Status::Changed),
        unchanged: count(Status::Unchanged),
        photos: all
            .into_iter()
            .filter(|p| p.status != Status::Unchanged)
            .collect(),
    })
}

/// How new photographs come in.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", tag = "mode", content = "folder")]
pub enum NewPhotos {
    /// Registered where the other catalog has them.
    Reference,
    /// Copied (verified, no clobber) into this folder, in a folder per
    /// folder they come from.
    Copy(PathBuf),
}

/// The photographer's choices.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Options {
    pub new_photos: NewPhotos,
    /// One choice for every changed photograph; `None`: Replace, except
    /// Keep current for those only this catalog changed.
    pub changed: Option<Choice>,
    /// Per photograph (by its id in the other catalog), over `changed`.
    #[serde(default)]
    pub overrides: HashMap<String, Choice>,
    /// Bring in the new photographs at all.
    #[serde(default = "yes")]
    pub include_new: bool,
    /// The name of the snapshot that keeps an edit Replace replaces (the
    /// app's translation of "Before import from …").
    #[serde(default = "before_import")]
    pub before_snapshot: String,
    /// The name of the snapshot that keeps the other catalog's edit Keep
    /// current does not take (the app's translation of "From …, not
    /// imported").
    #[serde(default = "kept_from_import")]
    pub kept_snapshot: String,
}

fn kept_from_import() -> String {
    "Not imported".into()
}

fn before_import() -> String {
    "Before import".into()
}

fn yes() -> bool {
    true
}

/// The default for a changed photograph: Replace only when the other
/// catalog alone changed it since their last common state; Keep current
/// when this catalog did (alone or as well), so newer work here is never
/// replaced unasked.
pub fn default_choice(photo: &Incoming) -> Choice {
    if photo.side == Some(Side::There) {
        Choice::Replace
    } else {
        Choice::Keep
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Progress {
    pub phase: &'static str,
    pub done: usize,
    pub total: usize,
}

/// What an import did.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Receipt {
    #[serde(flatten)]
    pub report: Report,
    pub unchanged: usize,
    pub originals_copied: usize,
    /// New photographs whose original was not there: added as missing.
    pub offline: usize,
    pub missing_resources: usize,
    /// Photographs inside a third library's folder, not imported.
    pub left_out: usize,
    /// New photographs whose original the other catalog does not hold (an
    /// edits-only export of photographs from elsewhere): not imported.
    pub without_original: usize,
    /// Where the import's report of metadata set aside (`Report::set_aside`)
    /// was kept, in this catalog's `import-reports/`.
    pub report_file: Option<PathBuf>,
}

/// This catalog's folder of the reports of imports that set metadata aside.
pub const IMPORT_REPORTS: &str = "import-reports";

/// Imports the library at `other` into `target` as `options` says.
pub fn import(
    target: &Library,
    other: &Path,
    options: &Options,
    cancel: &AtomicBool,
    mut progress: impl FnMut(Progress),
) -> Result<Receipt, IngestError> {
    let source = open_source(target, other)?;
    let (photos, left_out) = incoming(target, &source)?;
    let mut receipt = Receipt {
        unchanged: photos
            .iter()
            .filter(|p| p.status == Status::Unchanged)
            .count(),
        left_out,
        ..Receipt::default()
    };
    // A new photograph has to come with its original when it is copied (or
    // lies inside the other catalog, which holds it): without, as in an
    // edits-only export, there is nothing here to put its work on. It is
    // left out and counted; the other catalog keeps it.
    let copy_all = matches!(options.new_photos, NewPhotos::Copy(_));
    let (new, without): (Vec<&Incoming>, Vec<&Incoming>) = photos
        .iter()
        .filter(|p| p.status == Status::New && options.include_new)
        .partition(|p| p.available || !(copy_all || p.path.starts_with(&source.directory)));
    receipt.without_original = without.len();
    let without: HashSet<&str> = without.iter().map(|p| p.id.as_str()).collect();
    let choice_of = |p: &Incoming| {
        options
            .overrides
            .get(&p.id)
            .copied()
            .or(options.changed)
            .unwrap_or_else(|| default_choice(p))
    };
    // A photograph the same in both, only its stack changed there: Replace
    // brings the stack, any other choice leaves it (a stack is no virtual
    // copy).
    // (Besides the stack, the generated-content mark may differ: the photograph
    // is then also changed, but its choice stands for its stack like any.)
    let is_stack_only = |p: &Incoming| {
        p.changes.contains(&"stacks")
            && p.changes
                .iter()
                .all(|c| matches!(*c, "stacks" | "provenance"))
    };
    let stack_only: Vec<&Incoming> = photos
        .iter()
        .filter(|p| p.status == Status::Changed && is_stack_only(p))
        .collect();
    let (replaced, kept): (Vec<&Incoming>, Vec<&Incoming>) = stack_only
        .iter()
        .partition(|p| choice_of(p) == Choice::Replace);
    let stack_replaced: HashSet<&str> = replaced.iter().map(|p| p.id.as_str()).collect();
    let changed: Vec<Changed> = photos
        .iter()
        .filter(|p| {
            p.status == Status::Changed && (!is_stack_only(p) || p.changes.contains(&"provenance"))
        })
        .map(|p| Changed {
            incoming: p.id.clone(),
            target: p.target.clone().expect("a changed photograph has one here"),
            choice: choice_of(p),
            changes: p.changes.clone(),
            side: p.side,
        })
        .collect();
    // Keep current keeps everything of the photograph here, its stack too.
    let stack_left: HashSet<&str> = kept
        .iter()
        .map(|p| p.id.as_str())
        .chain(
            changed
                .iter()
                .filter(|c| c.choice == Choice::Keep)
                .map(|c| c.incoming.as_str()),
        )
        .collect();
    let used: Vec<String> = new
        .iter()
        .map(|p| p.id.clone())
        .chain(
            changed
                .iter()
                .filter(|c| c.choice != Choice::Keep)
                .map(|c| c.incoming.clone()),
        )
        .collect();
    // Photographs the same in both: their common state now (before the
    // snapshot keeps only what comes in). A record that cannot be written
    // only makes a later import ask more (changed on both sides).
    let same: Vec<(String, String)> = photos
        .iter()
        .filter(|p| p.status == Status::Unchanged)
        .filter_map(|p| Some((p.id.clone(), p.target.clone()?)))
        .collect();
    if let Err(error) = target.record_import(&source.snapshot, &source.directory, &same) {
        log::warn!("Import from Catalog: common states not recorded: {error:#}");
    }
    // Changed photographs kept here whose other side changed them: their
    // edit is kept as a snapshot and their metadata in the report, so they
    // stay in the snapshot too (but bring no stack).
    let aside: Vec<String> = changed
        .iter()
        .filter(|c| c.choice == Choice::Keep && c.side != Some(Side::Here))
        .filter(|c| c.changes.contains(&"edit") || c.changes.contains(&"metadata"))
        .map(|c| c.incoming.clone())
        .collect();
    // Those that differ by the mark too are in `changed` and counted there.
    let stack_kept = kept
        .iter()
        .filter(|p| !p.changes.contains(&"provenance"))
        .count();
    if used.is_empty() && aside.is_empty() && stack_replaced.is_empty() {
        receipt.report.kept = changed.len() + stack_kept;
        return Ok(receipt);
    }
    let common_stacks = target.common_stacks(&source.snapshot, &source.directory);
    // The other library's stacks holding a photograph that comes in, their
    // members named as here (read before the snapshot keeps only what
    // comes in). Photographs kept as they are here (unchanged, Keep
    // current) are members too; one imported as a virtual copy is not.
    let (stacks, theirs_as_here, known_here, stacks_left) = {
        let here: HashMap<&str, &str> = photos
            .iter()
            .filter_map(|p| match (p.status, &p.target) {
                (Status::New, _) if options.include_new && !without.contains(p.id.as_str()) => {
                    Some((p.id.as_str(), p.id.as_str()))
                }
                (Status::New, _) => None,
                (_, Some(target)) => Some((p.id.as_str(), target.as_str())),
                _ => None,
            })
            .filter(|(id, _)| {
                !changed
                    .iter()
                    .any(|c| c.incoming == *id && c.choice == Choice::VirtualCopy)
            })
            .collect();
        // A photograph that differs here only by the mark (and its stack)
        // brings its stack only by its stack's own offer (`stack_replaced`):
        // the mark alone never overrides another member's Keep current.
        let marked_only: HashSet<&str> = changed
            .iter()
            .filter(|c| {
                c.changes
                    .iter()
                    .all(|k| matches!(*k, "provenance" | "stacks"))
            })
            .map(|c| c.incoming.as_str())
            .collect();
        let used: HashSet<&str> = used
            .iter()
            .map(String::as_str)
            .filter(|id| !marked_only.contains(id))
            .collect();
        let all = Library::stacks_as_here(&source.snapshot, &here)?;
        let named = source.snapshot.stacks()?;
        // The ones to bring: those with an imported photograph or one whose
        // stack is offered. One choice stands for the whole stack: with a
        // photograph set to Keep current it is only completed, however the
        // others are set.
        let chosen: Vec<Stack> = named
            .iter()
            .zip(&all)
            .filter(|(theirs, _)| {
                let any = |set: &HashSet<&str>| {
                    theirs
                        .members
                        .iter()
                        .any(|m| set.contains(m.asset_id.as_str()))
                };
                any(&used) || (any(&stack_replaced) && !any(&stack_left))
            })
            .map(|(_, here)| here.clone())
            .collect();
        let known: HashSet<String> = here.values().map(|id| id.to_string()).collect();
        let left: HashSet<String> = named
            .iter()
            .filter(|s| {
                s.members
                    .iter()
                    .any(|m| stack_left.contains(m.asset_id.as_str()))
            })
            .map(|s| s.id.clone())
            .collect();
        (chosen, all, known, left)
    };
    // Only what comes in: no other photograph's resources are copied (a
    // stack changed alone brings no photograph).
    if !used.is_empty() || !aside.is_empty() {
        let retained: Vec<String> = used.iter().chain(&aside).cloned().collect();
        source.snapshot.retain_only(&retained)?;
        check(cancel)?;
        // The edit resources the imported photographs use, into this catalog's
        // `resources/` (references in a database are its library's own).
        let mut copier = ResourceCopier::new(&target.directory, &source.directory, cancel);
        source
            .snapshot
            .rewrite_resources(|value, used: ResourceUse<'_>| {
                // The other library's presets, styles and export recipes are not
                // imported: their files stay where they are.
                if used.owner.is_none() && !used.current {
                    return Ok(value.to_string());
                }
                copier.rewrite(value, used)
            })?;
        receipt.missing_resources = copier.missing.len();
        drop(copier);
    }
    let mut placed = Placed::default();
    let mut plan = Plan {
        new: Vec::new(),
        changed,
        batch_kind: "add",
        before: options.before_snapshot.clone(),
        kept_name: options.kept_snapshot.clone(),
        stacks,
        common_stacks: common_stacks.clone(),
        known_here: known_here.clone(),
        stacks_left,
    };
    // A new photograph inside the other library's folder (its own copies)
    // belongs to it: referring to it would edit it in that library's name.
    // It is always copied — to the chosen folder, or by reference into
    // this catalog's own `Photos/`; only photographs outside any library
    // (or already inside this catalog) are referred to where they are.
    // Those inside a third library were left out above.
    let folder = match &options.new_photos {
        NewPhotos::Copy(folder) => folder.clone(),
        NewPhotos::Reference => target.directory.join(&target.manifest.capture),
    };
    let (to_copy, referenced): (Vec<&Incoming>, Vec<&Incoming>) = new
        .iter()
        .copied()
        .partition(|p| copy_all || p.path.starts_with(&source.directory));
    for photo in referenced {
        if !photo.available {
            receipt.offline += 1;
        }
        plan.new.push((photo.id.clone(), photo.path.clone()));
    }
    if !to_copy.is_empty() {
        if copy_all {
            plan.batch_kind = "ingest";
        }
        fs::create_dir_all(&folder)?;
        let copied = copy_originals(
            target,
            &source,
            &to_copy,
            &folder,
            cancel,
            &mut progress,
            &mut placed,
        )?;
        receipt.originals_copied = copied.len();
        plan.new.extend(copied);
    }
    progress(Progress {
        phase: "applying",
        done: 0,
        total: used.len(),
    });
    match check(cancel).and_then(|_| Ok(target.apply_import(&source.snapshot, &plan)?)) {
        Ok(report) => {
            placed.keep();
            // What came in is now the same here: the new common state.
            let pairs: Vec<(String, String)> = plan
                .new
                .iter()
                .map(|(id, _)| (id.clone(), id.clone()))
                .chain(
                    plan.changed
                        .iter()
                        .filter(|c| c.choice == Choice::Replace)
                        .map(|c| (c.incoming.clone(), c.target.clone())),
                )
                .collect();
            if let Err(error) = target.record_import(&source.snapshot, &source.directory, &pairs) {
                log::warn!("Import from Catalog: common states not recorded: {error:#}");
            }
            // What both catalogs hold of stacks now.
            let common = target
                .stack_import_common(
                    &theirs_as_here,
                    &common_stacks.unwrap_or_default(),
                    &known_here,
                )
                .and_then(|common| target.record_stacks(&source.snapshot, common));
            if let Err(error) = common {
                log::warn!("Import from Catalog: common stacks not recorded: {error:#}");
            }
            receipt.report = report;
            receipt.report.kept += stack_kept;
            if !receipt.report.set_aside.is_empty() {
                match write_report(target, &source, &receipt.report) {
                    Ok(file) => receipt.report_file = Some(file),
                    Err(error) => {
                        log::warn!("Import from Catalog: report not kept: {error:#}")
                    }
                }
            }
            Ok(receipt)
        }
        Err(error) => {
            placed.take_back();
            Err(error.into())
        }
    }
}

/// Keeps the metadata an import set aside as `import-reports/<time>
/// <catalog id>.json` in `target`'s folder (written once, never replaced).
fn write_report(target: &Library, source: &Source, report: &Report) -> Result<PathBuf> {
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Kept<'a> {
        imported_at: String,
        from: &'a str,
        from_folder: &'a Path,
        set_aside: &'a [rawtonic_catalog::catalog_import::SetAside],
    }
    let at = jiff::Timestamp::now();
    let folder = target.directory.join(IMPORT_REPORTS);
    fs::create_dir_all(&folder)?;
    let id = &source.snapshot.manifest.id;
    let safe: String = id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .take(64)
        .collect();
    let file = folder.join(format!(
        "{} {safe}.json",
        at.strftime("%Y-%m-%d %H%M%S%.3f")
    ));
    let bytes = serde_json::to_vec_pretty(&Kept {
        imported_at: at.strftime("%Y-%m-%dT%H:%M:%S%.3fZ").to_string(),
        from: &source.snapshot.manifest.name,
        from_folder: &source.directory,
        set_aside: &report.set_aside,
    })?;
    let mut temp = tempfile::NamedTempFile::new_in(&folder)?;
    std::io::Write::write_all(&mut temp, &bytes)?;
    rawtonic_fs::sync_file(temp.as_file())?;
    rawtonic_fs::no_clobber::persist(temp, &file)?;
    Ok(file)
}

/// Folders of copied originals put in place before the database
/// transaction: taken back into their staging folder (and removed with it)
/// unless the import is kept.
#[derive(Default)]
struct Placed {
    stage: Option<rawtonic_fs::staging::Staging>,
    moves: Vec<(PathBuf, PathBuf)>,
}

impl Placed {
    fn keep(&mut self) {
        self.moves.clear();
    }

    fn take_back(&mut self) {
        for (staged, placed) in self.moves.drain(..).rev() {
            if let Err(error) = rawtonic_fs::rename_no_clobber(&placed, &staged) {
                log::warn!(
                    "Could not take back {} after a failed import: {error}",
                    placed.display()
                );
            }
        }
    }
}

impl Drop for Placed {
    fn drop(&mut self) {
        self.take_back();
        drop(self.stage.take());
    }
}

/// Copies the originals of `new` (with their XMP and companion JPEG) into
/// `folder/<their folder's name>/`, verified, then puts each folder in
/// place under a free name. Returns (id, new place).
fn copy_originals(
    target: &Library,
    source: &Source,
    new: &[&Incoming],
    folder: &Path,
    cancel: &AtomicBool,
    progress: &mut impl FnMut(Progress),
    placed: &mut Placed,
) -> Result<Vec<(String, PathBuf)>> {
    let folder = folder
        .canonical()
        .with_context(|| format!("{} is not available", folder.display()))?;
    ensure!(
        !folder.starts_with(&source.directory),
        "Choose a folder outside the catalog you import from"
    );
    // A folder another library owns would make the copies its photographs
    // (their edits would go there, not here).
    if let Some(library) = rawtonic_catalog::session_for(&folder.join("_"))
        && library != target.directory
    {
        crate::error::bail!(
            "{} belongs to {}; choose a folder outside other projects and catalogs",
            folder.display(),
            library.display()
        );
    }
    let missing: Vec<String> = new
        .iter()
        .filter(|p| !p.available)
        .map(|p| p.path.display().to_string())
        .collect();
    ensure!(
        missing.is_empty(),
        "Originals not available ({}); connect their drive or add them by reference:\n{}",
        missing.len(),
        missing.join("\n")
    );
    let stage = rawtonic_fs::staging::Staging::new_in(
        &folder,
        rawtonic_fs::staging::CATALOG_IMPORT,
        &format!("Import from Catalog into {}", target.directory.display()),
    )?;
    let stage_root = stage.path().to_path_buf();
    placed.stage = Some(stage);
    let originals: Vec<PathBuf> = new.iter().map(|p| p.path.clone()).collect();
    let names = folder_names(&originals);
    let mut staged = Vec::new();
    for (index, photo) in new.iter().enumerate() {
        check(cancel)?;
        let asset = source.snapshot.asset(&photo.id)?;
        let name = &names[photo.path.parent().context("Original has no folder")?];
        let file = photo.path.file_name().context("Original has no filename")?;
        let to = stage_root.join(name).join(file);
        ensure!(!to.exists(), "Two photographs would share {}", to.display());
        copy_file(&photo.path, &to, cancel)?;
        ensure!(
            fs::metadata(&to)?.len() == asset.size
                && rawtonic_catalog::fingerprint(&to)? == asset.fingerprint,
            "Original has changed since it was registered: {}",
            photo.path.display()
        );
        let mut sidecars = Vec::new();
        if let Some(xmp) = rawtonic_metadata::sidecar_path(&photo.path)
            && xmp.try_exists()?
        {
            sidecars.push(xmp);
        }
        if let Some(record) = source.snapshot.companion_record(&asset)?
            && let Some(companion) = record.path.file_name()
        {
            let companion = photo.path.with_file_name(companion);
            if record.matches(&companion) {
                sidecars.push(companion);
            }
        }
        for sidecar in sidecars {
            let beside = to.with_file_name(sidecar.file_name().context("Sidecar has no name")?);
            if !beside.exists() {
                copy_file(&sidecar, &beside, cancel)?;
            }
        }
        staged.push((photo.id.clone(), PathBuf::from(name), PathBuf::from(file)));
        progress(Progress {
            phase: "originals",
            done: index + 1,
            total: new.len(),
        });
    }
    check(cancel)?;
    // Each staged folder under a name free in `folder`.
    let mut place_of = HashMap::new();
    let mut taken = HashSet::new();
    for (_, name, _) in &staged {
        if place_of.contains_key(name) {
            continue;
        }
        let base = name.to_string_lossy().into_owned();
        let mut candidate = base.clone();
        let mut n = 2;
        while folder.join(&candidate).exists() || !taken.insert(candidate.clone()) {
            candidate = format!("{base} ({n})");
            n += 1;
        }
        let from = stage_root.join(name);
        let to = folder.join(&candidate);
        rawtonic_fs::rename_no_clobber(&from, &to)
            .with_context(|| format!("Cannot put the copies in {}", to.display()))?;
        placed.moves.push((from, to.clone()));
        place_of.insert(name.clone(), to);
    }
    Ok(staged
        .into_iter()
        .map(|(id, name, file)| (id, place_of[&name].join(file)))
        .collect())
}
