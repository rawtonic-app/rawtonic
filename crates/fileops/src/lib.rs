//! Journaled, undoable file operations: rename, move and trash.
//!
//! Every operation is planned completely, validated, written to a SQLite
//! journal and only then carried out, one no-clobber rename at a time. A
//! failure rolls the applied steps back; an interrupted operation (crash,
//! power loss) is rolled back by [`Journal::recover`] on the next start. A
//! finished operation can be undone as long as nothing has taken its place,
//! and an undone one redone ([`Journal::redo`]) until a new operation runs:
//! redo validates the plan again and runs it like the original.
//!
//! Only [`Journal::purge`] deletes, and only what is inside one folder the
//! caller names (a session's own `Trash/`), listed by [`plan_purge`] without
//! following links. Everything else is renames: "Trash" is either a rename
//! into such a folder or the system Trash through a [`SystemTrash`] the
//! caller provides, which must be able to put items back. A move to
//! another volume ([`Target::OtherVolume`], ADR 0016) is a verified copy
//! published by an exclusive rename, after which the original goes to the
//! system Trash; its staging copies are the only other files this crate
//! removes.
use anyhow::{Context, Result};
pub use error::FileOpsError;
use error::{bail, ensure, stopped};
use rawtonic_fs::Canonical;
use rawtonic_fs::rename_no_clobber;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};

#[cfg(test)]
mod copy_move_tests;
mod error;
mod migrations;
mod tree;
mod volume;
mod xattr;
use rawtonic_fs::volume::{VolumeInfo, volume_info};
pub use tree::TreeEntry;
pub use volume::{
    CopyObserver, Publish, SPACE_RESERVE, Stamp, Unobserved, probe_exclusive_rename, publish_mode,
};
use volume::{Tally, copy_verified, same_content, sync_folder};

/// Where a step puts its file or folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum Target {
    /// A rename on the same volume.
    Path { path: PathBuf },
    /// The system Trash; `item` identifies the trashed file once it is there.
    SystemTrash { item: Option<String> },
    /// A file or folder moved to another volume (ADR 0016): copied into a
    /// staging folder next to `path`, verified byte for byte, renamed to
    /// `path` without replacing anything, then the source goes to the
    /// system Trash.
    OtherVolume {
        path: PathBuf,
        #[serde(default)]
        copy: Box<CopyState>,
    },
}

/// The progress of a [`Target::OtherVolume`] step, in the direction being
/// carried out (an undo copies back from `path` to `from`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CopyState {
    /// The first source's Unix permission bits, kept across undo/redo.
    /// None for old journals and file systems that synthesize these bits.
    #[serde(default)]
    pub original_mode: Option<u32>,
    /// The step moves a folder with everything in it (kept across
    /// undo/redo).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub folder: bool,
    /// A folder: the first source's Unix permission bits of each entry
    /// below it, by its path there (kept across undo/redo, like
    /// `original_mode`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub modes: BTreeMap<PathBuf, u32>,
    /// Where this direction's copy is staged, recorded before it is made.
    #[serde(default)]
    pub staged: Option<PathBuf>,
    /// The staged copy was verified against its source (and may since
    /// have been published).
    #[serde(default)]
    pub copied: bool,
    /// The source's size and modification time when its copy was verified:
    /// a source that changed after that is kept, not trashed.
    #[serde(default)]
    pub stamp: Option<Stamp>,
    /// The verified copy's own size and modification time: the source goes
    /// to the Trash only while its copy is still there unchanged.
    #[serde(default)]
    pub copy_stamp: Option<Stamp>,
    /// A folder: every entry below it with the stamps a file's `stamp` and
    /// `copy_stamp` hold (for the folder itself these stay empty).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tree: Option<Vec<TreeEntry>>,
    /// This direction copies straight into the final name, created
    /// exclusively (`Publish::InPlace`: its volume cannot rename
    /// exclusively); `staged` is then not used. Journaled before the file
    /// is created.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub in_place: bool,
    /// The file under the final name was created by this direction
    /// (journaled before anything is written to it). It is visible from
    /// then on, so it is never removed again: a direction rolled back keeps
    /// it and its note names it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub created: bool,
    /// When the file `created` names was created, as its volume tells it
    /// (journaled with `created`): a file under that name created later,
    /// by anyone, has another.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub born: Option<Born>,
    /// The Trash item of the source this direction trashed.
    #[serde(default)]
    pub trashed: Option<String>,
    /// The last finished direction kept its source (it changed, its copy
    /// was not there unchanged, its volume has no Trash, or the direction
    /// was interrupted before it went): both copies exist. A move's undo
    /// needs it; a redo takes a copy its undo kept as the copy again.
    #[serde(default)]
    pub kept: bool,
    /// A redo found at the destination the copy its undo kept, still a
    /// file with the source's very bytes: it is taken as the copy, nothing
    /// is copied, and only the source goes to the Trash.
    #[serde(default)]
    pub present: bool,
}

/// One file or folder of an operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Step {
    pub from: PathBuf,
    pub to: Target,
    /// The new name a rename of this step took before renaming, on a volume
    /// without an exclusive rename (`rawtonic_fs::Claim`): journaled before
    /// the rename goes on, so recovery after a crash removes it while it is
    /// still that entry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claim: Option<StepClaim>,
}

/// A [`rawtonic_fs::Claim`] taken at `to` by a rename of `from`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StepClaim {
    pub from: PathBuf,
    pub to: PathBuf,
    pub claim: rawtonic_fs::Claim,
}

/// Records a claim in the journal before the rename goes on.
type NoteClaim<'a> = &'a mut dyn FnMut(StepClaim) -> Result<()>;

/// For renames whose claims are not journaled (rollbacks and recovery).
fn unjournaled(_: StepClaim) -> Result<()> {
    Ok(())
}

impl Step {
    pub fn rename(from: impl Into<PathBuf>, to: impl Into<PathBuf>) -> Self {
        Self {
            from: from.into(),
            to: Target::Path { path: to.into() },
            claim: None,
        }
    }
    pub fn system_trash(from: impl Into<PathBuf>) -> Self {
        Self {
            from: from.into(),
            to: Target::SystemTrash { item: None },
            claim: None,
        }
    }
    /// A copy move (ADR 0016), also on one volume.
    pub fn other_volume(from: impl Into<PathBuf>, to: impl Into<PathBuf>) -> Self {
        Self {
            from: from.into(),
            to: Target::OtherVolume {
                path: to.into(),
                copy: Box::default(),
            },
            claim: None,
        }
    }
    /// A move: a rename on the same volume, otherwise a copy move.
    pub fn moving(from: impl Into<PathBuf>, to: impl Into<PathBuf>) -> Result<Self, FileOpsError> {
        let (from, to) = (from.into(), to.into());
        Ok(if same_volume(&from, &to)? {
            Self::rename(from, to)
        } else {
            Self::other_volume(from, to)
        })
    }
    /// Where the step puts its file, unless it goes to the system Trash.
    pub fn target(&self) -> Option<&Path> {
        match &self.to {
            Target::Path { path } | Target::OtherVolume { path, .. } => Some(path),
            Target::SystemTrash { .. } => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum State {
    /// Written before the first step; seen after a crash only.
    Applying,
    Done,
    /// Written before undoing; seen after a crash only.
    Undoing,
    Undone,
    /// A failed or interrupted operation whose applied steps were reversed.
    RolledBack,
    /// Written before redoing an undone operation; seen after a crash only
    /// (recovery puts it back to undone).
    Redoing,
    /// Emptying a folder: its entries are being moved aside. Seen after a
    /// crash only (recovery puts them back).
    Purging,
    /// Every entry was moved aside: from here on they are deleted, and a
    /// crash finishes the deletion at the next start.
    PurgeCommitted,
    /// Emptied for good. Not undoable, and the end of Undo for every
    /// operation before it.
    Purged,
    /// Every copy to another volume is in place; the sources are going to
    /// the system Trash. A crash finishes that at the next start.
    Finishing,
    /// An undo's copies back are in place; the copies it moved away from
    /// are going to the system Trash. A crash finishes that at the next start.
    UndoFinishing,
}

impl State {
    fn as_str(self) -> &'static str {
        match self {
            State::Applying => "applying",
            State::Done => "done",
            State::Undoing => "undoing",
            State::Undone => "undone",
            State::RolledBack => "rolledBack",
            State::Redoing => "redoing",
            State::Purging => "purging",
            State::PurgeCommitted => "purgeCommitted",
            State::Purged => "purged",
            State::Finishing => "finishing",
            State::UndoFinishing => "undoFinishing",
        }
    }
    fn parse(text: &str) -> Result<Self> {
        Ok(match text {
            "applying" => State::Applying,
            "done" => State::Done,
            "undoing" => State::Undoing,
            "undone" => State::Undone,
            "rolledBack" => State::RolledBack,
            "redoing" => State::Redoing,
            "purging" => State::Purging,
            "purgeCommitted" => State::PurgeCommitted,
            "purged" => State::Purged,
            "finishing" => State::Finishing,
            "undoFinishing" => State::UndoFinishing,
            other => bail!("Unknown file operation state {other}"),
        })
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Payload {
    steps: Vec<Step>,
    /// Folders the operation created for its targets, outermost first.
    #[serde(default)]
    created_dirs: Vec<PathBuf>,
    #[serde(default)]
    note: Option<String>,
    /// The caller's own data, e.g. album memberships to restore on undo.
    #[serde(default)]
    context: Option<serde_json::Value>,
    /// A purge: the folder it empties.
    #[serde(default)]
    purge_folder: Option<PathBuf>,
    /// A purge: every file (and link) it deletes, at its place before.
    #[serde(default)]
    removed: Vec<PathBuf>,
    /// The staging folders of the copies being made (ADR 0016).
    #[serde(default)]
    staging_dirs: Vec<PathBuf>,
    /// Copies rolled-back directions made in place and left, kept across
    /// undo and redo.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    kept: Vec<KeptCopy>,
}

impl Payload {
    fn has_copies(&self) -> bool {
        self.steps
            .iter()
            .any(|s| matches!(s.to, Target::OtherVolume { .. }))
    }
}

/// The states only an interrupted operation is found in ([`Journal::recover`]).
const INTERRUPTED_SQL: &str = "SELECT id FROM operations
     WHERE state IN ('applying','undoing','redoing','purging','purgeCommitted',
                     'finishing','undoFinishing')
     ORDER BY seq";

/// What [`Journal::recover_reporting`] did with one interrupted operation.
#[derive(Debug, Clone)]
pub struct Recovered {
    /// The state it was found in.
    pub before: State,
    /// The operation as recovery left it.
    pub operation: Operation,
}

/// A journaled operation.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Operation {
    pub id: String,
    /// Caller-defined kind, e.g. `rename`, `move`, `trash`.
    pub kind: String,
    /// What the user sees, e.g. "Rename 3 photos".
    pub label: String,
    pub state: State,
    pub steps: Vec<Step>,
    pub created_dirs: Vec<PathBuf>,
    /// Why an operation was rolled back, or what recovery could not restore.
    pub note: Option<String>,
    pub context: Option<serde_json::Value>,
    /// A purge: every file (and link) it deletes, at its place in the
    /// emptied folder; folders are not listed.
    pub removed: Vec<PathBuf>,
    /// The copies made in place that rolled-back directions of this
    /// operation left (ADR 0016), as they were left; see
    /// [`Journal::kept_copies`].
    pub kept: Vec<KeptCopy>,
    /// Whether the caller has brought its own records (catalog, albums) in
    /// line with the operation's current state.
    pub synced: bool,
    pub created_at: String,
}

impl Operation {
    /// Pairs of (old, new) location for the operation's current state:
    /// after it was done (`from` → target) or undone/rolled back (none).
    pub fn renames(&self) -> Vec<(PathBuf, PathBuf)> {
        self.steps
            .iter()
            .filter_map(|step| Some((step.from.clone(), step.target()?.to_path_buf())))
            .collect()
    }
    /// A purge's top-level entries of the emptied folder, at their place
    /// there (what the caller's records forget, with everything below).
    pub fn purged(&self) -> Vec<PathBuf> {
        if !matches!(
            self.state,
            State::Purging | State::PurgeCommitted | State::Purged
        ) {
            return Vec::new();
        }
        self.steps.iter().map(|step| step.from.clone()).collect()
    }
    /// Sources the operation sent to the system Trash.
    pub fn trashed(&self) -> Vec<PathBuf> {
        self.steps
            .iter()
            .filter(|step| matches!(step.to, Target::SystemTrash { .. }))
            .map(|step| step.from.clone())
            .collect()
    }
}

/// The system Trash, provided by the platform layer. It must be able to put
/// an item back, otherwise trashing through it would not be undoable.
pub trait SystemTrash {
    /// Moves `path` to the Trash and returns an identifier to find it there.
    fn trash(&self, path: &Path) -> Result<String>;
    /// Puts a trashed item back at `original` without replacing anything.
    fn restore(&self, item: &str, original: &Path) -> Result<()>;
    /// Completes a restore interrupted before the journal commit. Legacy
    /// adapters accept an original already back in place. Adapters with
    /// identity-bearing receipts override this to verify that identity.
    fn restore_for_recovery(&self, item: &str, original: &Path) -> Result<()> {
        if exists(original) {
            Ok(())
        } else if !self.contains(item) {
            Err(anyhow::Error::new(UnavailableTrashItem).context(format!(
                "{} may be in the system Trash; put it back from there",
                original.display()
            )))
        } else {
            self.restore(item, original)
        }
    }
    /// Whether the item is still in the Trash.
    fn contains(&self, item: &str) -> bool;
}

/// Legacy adapters cannot recover a receipt they no longer list. Keep the
/// recovery note, without retrying that terminal outcome on every startup.
#[derive(Debug)]
struct UnavailableTrashItem;
impl std::fmt::Display for UnavailableTrashItem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("The recorded item is no longer available in the system Trash")
    }
}
impl std::error::Error for UnavailableTrashItem {}

/// A Trash step whose entry left its place although the system Trash
/// reported a failure: the operation cannot say that nothing changed.
#[derive(Debug)]
struct LeftInTrash;
impl std::fmt::Display for LeftInTrash {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("The item left its folder for the system Trash")
    }
}
impl std::error::Error for LeftInTrash {}

fn left_in_trash(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| cause.is::<LeftInTrash>())
}

/// Only a proven absence: an unreadable place (drive gone, no access) says
/// nothing about where the entry is.
fn proven_absent(path: &Path) -> bool {
    matches!(fs::symlink_metadata(path), Err(e) if e.kind() == io::ErrorKind::NotFound)
}

/// A trash that refuses: for callers that only rename.
pub struct NoSystemTrash;

impl SystemTrash for NoSystemTrash {
    fn trash(&self, _path: &Path) -> Result<String> {
        bail!("The system Trash is not available here; nothing was moved")
    }
    fn restore(&self, _item: &str, _original: &Path) -> Result<()> {
        bail!("The system Trash is not available here")
    }
    fn contains(&self, _item: &str) -> bool {
        false
    }
}

/// The hidden folder inside an emptied folder that its entries are moved
/// into before they are deleted (followed by the operation's id).
const PURGE_STAGING_PREFIX: &str = ".rawtonic-emptying-";

/// The sequence number of the last emptied folder: Undo and Redo end there.
const BARRIER_SQL: &str =
    "SELECT COALESCE(MAX(seq),0) FROM operations WHERE state IN ('purgeCommitted','purged')";

/// The operation journal, one SQLite file (e.g. in the app's data folder).
pub struct Journal {
    conn: Connection,
}

impl Journal {
    pub fn open(path: &Path) -> Result<Self, FileOpsError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path).with_context(|| {
            format!("Cannot open the file operation journal {}", path.display())
        })?;
        conn.busy_timeout(Duration::from_secs(5))?;
        conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL;")?;
        migrations::migrate(&conn)?;
        Ok(Self { conn })
    }

    /// Validates the whole plan, journals it and carries it out. On failure
    /// the applied steps are reversed and the error is returned; the journal
    /// keeps the operation as rolled back. A finished operation clears the
    /// redo stack.
    pub fn execute(
        &self,
        kind: &str,
        label: &str,
        steps: Vec<Step>,
        trash: &dyn SystemTrash,
    ) -> Result<Operation, FileOpsError> {
        self.execute_with(kind, label, steps, trash, &Unobserved)
    }

    /// [`Journal::execute`] with an observer of the copies to other volumes
    /// (bytes copied; Stop while copying rolls back like a failure).
    pub fn execute_with(
        &self,
        kind: &str,
        label: &str,
        mut steps: Vec<Step>,
        trash: &dyn SystemTrash,
        observer: &dyn CopyObserver,
    ) -> Result<Operation, FileOpsError> {
        ensure!(!steps.is_empty(), "Nothing to do");
        for step in &mut steps {
            if let Target::OtherVolume { copy, .. } = &mut step.to {
                copy.folder = fs::symlink_metadata(&step.from).is_ok_and(|m| m.is_dir());
            }
        }
        validate(&steps)?;
        #[cfg(unix)]
        for step in &mut steps {
            if let Target::OtherVolume { copy, .. } = &mut step.to {
                // One lookup of the source's volume for both: the recorded
                // mode and the ceilings of everything in the folder.
                let source = volume::unix_mode(&step.from)?;
                copy.original_mode = source;
                if copy.folder {
                    copy.modes = tree::modes(&step.from, source.is_some())?;
                }
            }
        }
        check_copies(&copy_pairs(&steps, Direction::Forward))?;
        let created_dirs = create_target_parents(&steps)?;
        let staging_dirs = plan_staging(&mut steps, Direction::Forward)?;
        let mut payload = Payload {
            steps,
            created_dirs,
            staging_dirs,
            ..Payload::default()
        };
        let id = uuid::Uuid::new_v4().to_string();
        self.insert(&id, kind, label, State::Applying, &payload)?;
        #[cfg(test)]
        crash::point("journaled");
        if let Err(error) = self.run_forward(&id, State::Applying, &mut payload, trash, observer) {
            self.store(&id, State::RolledBack, &payload)?;
            // A published folder's copy stays (see `unpublish`).
            let kept = payload
                .note
                .as_deref()
                .and_then(|n| n.split_once("; could not reverse every step: "))
                .map(|(_, kept)| format!("Not everything was put back: {kept}"));
            let headline = kept.unwrap_or_else(|| {
                if left_in_trash(&error) {
                    "Not everything was put back".into()
                } else {
                    "Nothing was changed".into()
                }
            });
            return Err(error.context(headline).into());
        }
        if payload.has_copies() {
            self.store_clearing_redo(&id, State::Finishing, &payload)?;
            self.finish_copies(
                &id,
                State::Finishing,
                &mut payload,
                Direction::Forward,
                trash,
            )?;
            self.store(&id, State::Done, &payload)?;
        } else {
            self.store_clearing_redo(&id, State::Done, &payload)?;
        }
        self.operation(&id)
    }

    /// Copies (phase 1) and applies every step in order (phase 2); on
    /// failure reverses what it applied, removes the staging folders and
    /// the created folders, and leaves the reason in the payload's note.
    fn run_forward(
        &self,
        id: &str,
        state: State,
        payload: &mut Payload,
        trash: &dyn SystemTrash,
        observer: &dyn CopyObserver,
    ) -> Result<()> {
        // The steps that may have changed the file system.
        let mut applied = 0;
        let result = (|| -> Result<()> {
            self.stage_copies(id, state, payload, Direction::Forward, observer)?;
            for index in 0..payload.steps.len() {
                if observer.cancelled() {
                    bail!(stopped());
                }
                if matches!(payload.steps[index].to, Target::OtherVolume { .. }) {
                    // A publish can fail after its rename (syncing the
                    // folder); taking a copy back checks the file system,
                    // so it is safe to reverse either way.
                    applied = index + 1;
                }
                let mut step = payload.steps[index].clone();
                let result = apply(&mut step, trash, &mut |claim| {
                    payload.steps[index].claim = Some(claim);
                    self.store_keeping_sync(id, state, payload)?;
                    #[cfg(test)]
                    crash::point("claimed");
                    Ok(())
                });
                step.claim = payload.steps[index].claim.take();
                payload.steps[index] = step;
                result?;
                applied = index + 1;
                if matches!(payload.steps[index].to, Target::SystemTrash { .. }) {
                    // The only state the file system cannot tell later.
                    self.store_keeping_sync(id, state, payload)?;
                }
                #[cfg(test)]
                crash::point("applied");
            }
            // Stop is honoured until the originals start going to the Trash.
            if observer.cancelled() {
                bail!(stopped());
            }
            Ok(())
        })();
        let Err(error) = result else {
            return Ok(());
        };
        let reversed = reverse_steps(&payload.steps[..applied], trash);
        let cleaned = remove_staging(payload);
        remove_created_dirs(&payload.created_dirs);
        let mut note = format!("{error:#}");
        // Copies made in place stay (see `keep_in_place`).
        let mut kept = keep_in_place(payload, Direction::Forward);
        if let Err(e) = reversed {
            kept.insert(0, format!("{e:#}"));
        }
        if !kept.is_empty() {
            note.push_str(&format!(
                "; could not reverse every step: {}",
                kept.join("; ")
            ));
        }
        if let Err(e) = cleaned {
            note.push_str(&format!("; {e:#}"));
        }
        payload.note = Some(note);
        Err(error)
    }

    /// Phase 1 of a direction: makes the staging folders, checks their
    /// volumes rename exclusively and copies every file there, verified,
    /// journaling each verified copy. Nothing visible changes.
    fn stage_copies(
        &self,
        id: &str,
        state: State,
        payload: &mut Payload,
        direction: Direction,
        observer: &dyn CopyObserver,
    ) -> Result<()> {
        let pairs = copy_pairs(&payload.steps, direction);
        let mut in_place = Vec::new();
        for dir in &payload.staging_dirs {
            fs::create_dir(dir)
                .with_context(|| format!("Cannot create the folder {}", dir.display()))?;
            if publish_mode(dir)? == Publish::InPlace {
                in_place.push(dir.clone());
            }
            // Found out before anything is copied, for the copies staged
            // here only.
            let here: Vec<_> = payload
                .steps
                .iter()
                .filter(|s| {
                    matches!(&s.to, Target::OtherVolume { copy, .. }
                        if copy.staged.as_deref().and_then(Path::parent) == Some(dir.as_path()))
                })
                .filter_map(|s| copy_ends(s, direction))
                .collect();
            if let Some((file, attributes)) = first_with_attributes(&here)? {
                xattr::probe(dir).map_err(|e| xattr::cannot_keep(dir, &file, &attributes, &e))?;
            }
        }
        if !in_place.is_empty() {
            for step in &mut payload.steps {
                let Target::OtherVolume { copy, .. } = &mut step.to else {
                    continue;
                };
                if copy
                    .staged
                    .as_deref()
                    .and_then(Path::parent)
                    .is_some_and(|dir| in_place.iter().any(|d| d == dir))
                {
                    ensure!(!copy.folder, "{}", folder_in_place_refusal(&step.from));
                    copy.in_place = true;
                }
            }
            // Before any final name is created.
            self.store_keeping_sync(id, state, payload)?;
            #[cfg(test)]
            crash::point("in place planned");
        }
        let total = pairs.iter().map(|(source, _)| bytes_of(source)).sum();
        let mut tally = Tally {
            observer,
            done: 0,
            total,
        };
        for index in 0..payload.steps.len() {
            let step = &payload.steps[index];
            let Target::OtherVolume { path, copy } = &step.to else {
                continue;
            };
            let Some(staged) = copy.staged.clone() else {
                continue;
            };
            let source = match direction {
                Direction::Forward => step.from.clone(),
                Direction::Back => path.clone(),
            };
            if copy.folder {
                let entries = tree::copy_verified(
                    &source,
                    &staged,
                    copy.original_mode,
                    &copy.modes,
                    &mut tally,
                )?;
                if let Target::OtherVolume { copy, .. } = &mut payload.steps[index].to {
                    copy.copied = true;
                    copy.tree = Some(entries);
                }
            } else if copy.in_place {
                let destination = match direction {
                    Direction::Forward => path.clone(),
                    Direction::Back => step.from.clone(),
                };
                // Journaled as created before a byte is written to it.
                let mut created = payload.clone();
                if let Target::OtherVolume { copy, .. } = &mut created.steps[index].to {
                    copy.created = true;
                }
                let original_mode = copy.original_mode;
                let opened = std::cell::Cell::new(false);
                let born = std::cell::Cell::new(None);
                let copied = copy_verified(
                    &source,
                    &destination,
                    original_mode,
                    &mut tally,
                    &mut |file| {
                        opened.set(true);
                        born.set(Born::of(&file.metadata()?));
                        if let Target::OtherVolume { copy, .. } = &mut created.steps[index].to {
                            copy.born = born.get();
                        }
                        #[cfg(test)]
                        crash::point("in place opened");
                        #[cfg(test)]
                        crash::fail("in place journaled")?;
                        self.store_keeping_sync(id, state, &created)?;
                        #[cfg(test)]
                        crash::point("in place created");
                        Ok(())
                    },
                    true,
                );
                if let Target::OtherVolume { copy, .. } = &mut payload.steps[index].to {
                    // A failure after the creation leaves a file that stays
                    // and is named, also when journaling its creation failed.
                    copy.created = opened.get();
                    copy.born = born.get();
                }
                let (stamp, copy_stamp) = copied?;
                if let Target::OtherVolume { copy, .. } = &mut payload.steps[index].to {
                    copy.copied = true;
                    copy.stamp = Some(stamp);
                    copy.copy_stamp = Some(copy_stamp);
                }
            } else {
                let (stamp, copy_stamp) = copy_verified(
                    &source,
                    &staged,
                    copy.original_mode,
                    &mut tally,
                    &mut |_| Ok(()),
                    false,
                )?;
                if let Target::OtherVolume { copy, .. } = &mut payload.steps[index].to {
                    copy.copied = true;
                    copy.stamp = Some(stamp);
                    copy.copy_stamp = Some(copy_stamp);
                }
            }
            self.store_keeping_sync(id, state, payload)?;
            #[cfg(test)]
            crash::point("copy recorded");
        }
        // Stop pressed during the last verification still stops the move.
        if observer.cancelled() {
            bail!(stopped());
        }
        Ok(())
    }

    /// Phase 3 of a direction: the copies are in place and are the photos
    /// now; each source goes to the system Trash, checked just before:
    /// only while it is unchanged since its copy was verified and its copy
    /// is still there unchanged (by size and modification time; for an
    /// original an undo leaves in place, by its bytes). Otherwise, or when
    /// its volume has no Trash, it is kept and the note says so. Never
    /// rolls back. Journals each trashed item, removes the staging folders.
    fn finish_copies(
        &self,
        id: &str,
        state: State,
        payload: &mut Payload,
        direction: Direction,
        trash: &dyn SystemTrash,
    ) -> Result<()> {
        #[cfg(test)]
        crash::point("finishing");
        let mut kept = Vec::new();
        let forward = direction == Direction::Forward;
        for index in 0..payload.steps.len() {
            let step = &mut payload.steps[index];
            let Some((source, destination)) = copy_ends(step, direction) else {
                continue;
            };
            let Target::OtherVolume { copy, .. } = &mut step.to else {
                continue;
            };
            if !forward {
                // From here `kept` tells what the undo kept (see below).
                copy.kept = false;
            }
            if copy.trashed.is_some() || (forward && copy.kept) || !exists(&source) {
                continue;
            }
            let copy_there = is_kind(&destination, copy.folder)
                && if copy.staged.is_none() {
                    same_entry(&source, &destination, copy.folder).unwrap_or(false)
                } else {
                    copy_unchanged(copy, &destination)
                };
            if !copy_there {
                copy.kept = true;
                kept.push(format!(
                    "{} was kept: its copy at {} is not there unchanged",
                    source.display(),
                    destination.display()
                ));
            } else if !source_unchanged(copy, &source)
                || !tree::same_attributes(&source, &destination, copy.tree.as_deref())
            {
                copy.kept = true;
                kept.push(format!(
                    "{} changed while it was moved and was kept",
                    source.display()
                ));
            } else {
                match trash.trash(&source) {
                    Ok(item) => copy.trashed = Some(item),
                    // The Trash took it but could not say where.
                    Err(e) if !exists(&source) => kept.push(format!(
                        "{} went to the Trash, which did not say where ({e:#}); \
                         put it back from there to undo",
                        source.display()
                    )),
                    Err(e) => {
                        copy.kept = true;
                        kept.push(format!(
                            "{} was kept: it cannot go to the Trash ({e:#})",
                            source.display()
                        ));
                    }
                }
            }
            #[cfg(test)]
            crash::point("trashed");
            self.store_keeping_sync(id, state, payload)?;
            #[cfg(test)]
            crash::point("trash recorded");
        }
        if let Err(e) = remove_staging(payload) {
            kept.push(format!("{e:#}"));
        }
        add_note(payload, kept);
        Ok(())
    }

    /// Recovery of an interrupted phase 3: nothing more goes to the Trash.
    /// The sources still there are kept (both copies exist; the copies are
    /// the photos), the note says so, the staging folders go.
    fn keep_remaining_sources(payload: &mut Payload, direction: Direction) {
        let mut kept = Vec::new();
        let forward = direction == Direction::Forward;
        for step in &mut payload.steps {
            let Some((source, _)) = copy_ends(step, direction) else {
                continue;
            };
            let Target::OtherVolume { copy, .. } = &mut step.to else {
                continue;
            };
            if copy.trashed.is_some() || (forward && copy.kept) || !exists(&source) {
                if !forward {
                    copy.kept = false;
                }
                continue;
            }
            copy.kept = true;
            kept.push(format!(
                "{} was kept: the move was interrupted before it went to the Trash",
                source.display()
            ));
        }
        if let Err(e) = remove_staging(payload) {
            kept.push(format!("{e:#}"));
        }
        add_note(payload, kept);
    }

    /// Undoes a finished operation. Refuses, changing nothing, when any file
    /// has moved on since or something now occupies an original location.
    /// An undone operation goes onto the redo stack.
    pub fn undo(&self, id: &str, trash: &dyn SystemTrash) -> Result<Operation, FileOpsError> {
        self.undo_with(id, trash, &Unobserved)
    }

    /// [`Journal::undo`] with an observer of the copies back to other
    /// volumes: an undo of a move to another volume is a copy move back
    /// (ADR 0016); the copies it leaves go to the system Trash.
    pub fn undo_with(
        &self,
        id: &str,
        trash: &dyn SystemTrash,
        observer: &dyn CopyObserver,
    ) -> Result<Operation, FileOpsError> {
        let op = self.operation(id)?;
        ensure!(
            op.state == State::Done,
            "Only finished operations can be undone"
        );
        ensure!(
            self.seq(id)? > self.barrier()?,
            "The Trash was emptied after this change; it can no longer be undone"
        );
        let mut vacated = HashSet::new();
        for step in op.steps.iter().rev() {
            match &step.to {
                Target::Path { path } => {
                    ensure!(
                        exists(path),
                        "{} is no longer there; nothing was undone",
                        path.display()
                    );
                    ensure!(
                        !exists(&step.from)
                            || rawtonic_fs::same_directory_entry(&step.from, path)
                            || vacated.contains(&stored_path(&step.from)),
                        "{} exists again; nothing was undone",
                        step.from.display()
                    );
                    if path.is_file() {
                        vacated.insert(stored_path(path));
                    }
                }
                Target::SystemTrash { item } => {
                    let item = item.as_deref().context("Trashed item was not recorded")?;
                    ensure!(
                        trash.contains(item),
                        "{} is no longer in the Trash; nothing was undone",
                        step.from.display()
                    );
                    ensure!(
                        !exists(&step.from),
                        "{} exists again; nothing was undone",
                        step.from.display()
                    );
                }
                Target::OtherVolume { path, copy } => {
                    ensure!(
                        is_kind(path, copy.folder),
                        "{} is no longer there; nothing was undone",
                        path.display()
                    );
                    if copy.kept {
                        // Both copies stayed: only the moved one goes.
                        ensure!(
                            is_kind(&step.from, copy.folder)
                                && same_entry(&step.from, path, copy.folder)?,
                            "{} and {} differ now; nothing was undone",
                            step.from.display(),
                            path.display()
                        );
                    } else {
                        ensure!(
                            !exists(&step.from),
                            "{} exists again; nothing was undone",
                            step.from.display()
                        );
                    }
                }
            }
        }
        let mut steps = op.steps.clone();
        check_copies(&copy_pairs(&steps, Direction::Back)).context("Nothing was undone")?;
        let staging_dirs = plan_staging(&mut steps, Direction::Back)?;
        for step in &mut steps {
            // A kept original is not copied back: only the moved copy goes,
            // if it does not change meanwhile.
            if let Target::OtherVolume { path, copy } = &mut step.to
                && copy.staged.is_none()
            {
                record_source(copy, path)?;
            }
        }
        let mut payload = Payload {
            steps,
            created_dirs: op.created_dirs.clone(),
            context: op.context.clone(),
            staging_dirs,
            kept: op.kept.clone(),
            ..Payload::default()
        };
        self.store(id, State::Undoing, &payload)?;
        #[cfg(test)]
        crash::point("undo journaled");
        if let Err(error) =
            self.stage_copies(id, State::Undoing, &mut payload, Direction::Back, observer)
        {
            let cleaned = remove_staging(&payload);
            let kept = keep_in_place(&mut payload, Direction::Back);
            let mut note = format!("Undo failed: {error:#}");
            for problem in cleaned.err().map(|e| format!("{e:#}")).iter().chain(&kept) {
                note.push_str(&format!("; {problem}"));
            }
            payload.note = Some(note);
            self.store(id, State::Done, &payload)?;
            return Err(error
                .context(rolled_back("Nothing was undone", &kept))
                .into());
        }
        let total = payload.steps.len();
        // One more round after the last step: Stop is honoured until the
        // copies left behind start going to the Trash.
        for undone in 0..=total {
            let step = (undone < total).then(|| payload.steps[total - 1 - undone].clone());
            let reversed = if observer.cancelled() {
                Err(anyhow::Error::new(stopped()))
            } else if let Some(step) = &step {
                let index = total - 1 - undone;
                reverse_for_undo(step, trash, &mut |claim| {
                    payload.steps[index].claim = Some(claim);
                    self.store_keeping_sync(id, State::Undoing, &payload)?;
                    #[cfg(test)]
                    crash::point("claimed");
                    Ok(())
                })
            } else {
                break;
            };
            if let Err(error) = reversed {
                // Put back what was already undone: the operation stays
                // done. A copy's publish back may fail after its rename;
                // taking it back checks the file system, so it is included.
                let from = if step
                    .as_ref()
                    .is_some_and(|s| matches!(s.to, Target::OtherVolume { .. }))
                {
                    total - 1 - undone
                } else {
                    total - undone
                };
                let redo = payload.steps[from..]
                    .iter_mut()
                    .try_for_each(|step| reapply_after_undo(step, trash));
                let cleaned = remove_staging(&payload);
                let mut note = format!("Undo failed: {error:#}");
                let mut kept = keep_published_folders(&mut payload, Direction::Back);
                if let Err(e) = redo {
                    let problem = format!("could not restore: {e:#}");
                    note.push_str(&format!("; {problem}"));
                    kept.push(problem);
                }
                if let Err(e) = cleaned {
                    note.push_str(&format!("; {e:#}"));
                }
                let in_place = keep_in_place(&mut payload, Direction::Back);
                for kept in &in_place {
                    note.push_str(&format!("; {kept}"));
                }
                kept.extend(in_place);
                payload.note = Some(note);
                self.store(id, State::Done, &payload)?;
                return Err(error
                    .context(rolled_back("Nothing was undone", &kept))
                    .into());
            }
            #[cfg(test)]
            crash::point("reversed");
        }
        if payload.has_copies() {
            self.store_keeping_sync(id, State::UndoFinishing, &payload)?;
            self.finish_copies(
                id,
                State::UndoFinishing,
                &mut payload,
                Direction::Back,
                trash,
            )?;
        }
        remove_created_dirs(&payload.created_dirs);
        #[cfg(test)]
        crash::point("before undone");
        let tx = self.conn.unchecked_transaction()?;
        self.store(id, State::Undone, &payload)?;
        self.set_redoable(id, true)?;
        tx.commit()?;
        self.operation(id)
    }

    /// Redoes an undone operation on the redo stack: its plan is validated
    /// again as if new (every source back in place, no target taken, same
    /// volume for renames), journaled and carried out like the original.
    /// Refuses, changing nothing, when the world changed since the undo; a
    /// failing step rolls the applied ones back and the operation stays
    /// undone (and redoable); a crash is rolled back by [`Journal::recover`].
    pub fn redo(&self, id: &str, trash: &dyn SystemTrash) -> Result<Operation, FileOpsError> {
        self.redo_with(id, trash, &Unobserved)
    }

    /// [`Journal::redo`] with an observer of the copies to other volumes.
    pub fn redo_with(
        &self,
        id: &str,
        trash: &dyn SystemTrash,
        observer: &dyn CopyObserver,
    ) -> Result<Operation, FileOpsError> {
        let op = self.operation(id)?;
        ensure!(
            op.state == State::Undone && self.redoable(id)?,
            "Only an undone operation can be redone, and only until another file operation runs"
        );
        let mut steps = op.steps.clone();
        for step in &mut steps {
            let from = step.from.clone();
            match &mut step.to {
                // The item of the first trashing was put back by the undo.
                Target::SystemTrash { item } => *item = None,
                Target::OtherVolume { path, copy } => {
                    // A copy the undo kept (its trashing was interrupted or
                    // refused) is the copy again, if it is still a file
                    // with the original's bytes; anything else at the
                    // destination is refused below as an existing file.
                    let present = copy.kept
                        && is_kind(path, copy.folder)
                        && is_kind(&from, copy.folder)
                        && same_entry(&from, path, copy.folder).unwrap_or(false);
                    **copy = CopyState {
                        original_mode: copy.original_mode,
                        folder: copy.folder,
                        modes: std::mem::take(&mut copy.modes),
                        present,
                        ..CopyState::default()
                    };
                }
                Target::Path { .. } => {}
            }
        }
        validate(&steps).context("Nothing was redone")?;
        check_copies(&copy_pairs(&steps, Direction::Forward)).context("Nothing was redone")?;
        let created_dirs = create_target_parents(&steps).context("Nothing was redone")?;
        let staging_dirs = plan_staging(&mut steps, Direction::Forward)?;
        for step in &mut steps {
            if let Target::OtherVolume { copy, .. } = &mut step.to
                && copy.present
            {
                record_source(copy, &step.from)?;
            }
        }
        let mut payload = Payload {
            steps,
            created_dirs,
            staging_dirs,
            context: op.context.clone(),
            kept: op.kept.clone(),
            ..Payload::default()
        };
        // The caller's records still follow the undone state until it is done.
        self.store_keeping_sync(id, State::Redoing, &payload)?;
        #[cfg(test)]
        crash::point("redo journaled");
        if let Err(error) = self.run_forward(id, State::Redoing, &mut payload, trash, observer) {
            if let Some(note) = &mut payload.note {
                *note = format!("Redo failed: {note}");
            }
            keep_present_copies(&mut payload);
            let mut kept = keep_published_folders(&mut payload, Direction::Forward);
            kept.extend(keep_in_place(&mut payload, Direction::Forward));
            self.store_keeping_sync(id, State::Undone, &payload)?;
            let nothing = if left_in_trash(&error) {
                "Not everything was put back"
            } else {
                "Nothing was redone"
            };
            return Err(error.context(rolled_back(nothing, &kept)).into());
        }
        if payload.has_copies() {
            let tx = self.conn.unchecked_transaction()?;
            self.store(id, State::Finishing, &payload)?;
            self.set_redoable(id, false)?;
            tx.commit()?;
            self.finish_copies(
                id,
                State::Finishing,
                &mut payload,
                Direction::Forward,
                trash,
            )?;
        }
        let tx = self.conn.unchecked_transaction()?;
        self.store(id, State::Done, &payload)?;
        self.set_redoable(id, false)?;
        tx.commit()?;
        self.operation(id)
    }

    /// The newest finished operation, the one Undo applies to (none before
    /// the last emptied folder).
    pub fn last_undoable(&self) -> Result<Option<Operation>, FileOpsError> {
        let id: Option<String> = self
            .conn
            .query_row(
                &format!(
                    "SELECT id FROM operations WHERE state='done' AND seq > ({BARRIER_SQL})
                     ORDER BY seq DESC LIMIT 1"
                ),
                [],
                |r| r.get(0),
            )
            .optional()?;
        id.map(|id| self.operation(&id)).transpose()
    }

    /// The operation Redo applies to: the one undone last. (Undo always
    /// takes the newest finished operation and a new operation clears the
    /// stack, so that is the redoable one with the lowest sequence.)
    pub fn last_redoable(&self) -> Result<Option<Operation>, FileOpsError> {
        let id: Option<String> = self
            .conn
            .query_row(
                &format!(
                    "SELECT id FROM operations WHERE state='undone' AND redoable=1
                     AND seq > ({BARRIER_SQL}) ORDER BY seq ASC LIMIT 1"
                ),
                [],
                |r| r.get(0),
            )
            .optional()?;
        id.map(|id| self.operation(&id)).transpose()
    }

    fn barrier(&self) -> Result<i64> {
        Ok(self.conn.query_row(BARRIER_SQL, [], |r| r.get(0))?)
    }

    fn seq(&self, id: &str) -> Result<i64> {
        Ok(self
            .conn
            .query_row("SELECT seq FROM operations WHERE id=?", [id], |r| r.get(0))?)
    }

    fn redoable(&self, id: &str) -> Result<bool> {
        let (redoable, seq): (bool, i64) = self.conn.query_row(
            "SELECT redoable, seq FROM operations WHERE id=?",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok(redoable && seq > self.barrier()?)
    }

    fn set_redoable(&self, id: &str, redoable: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE operations SET redoable=? WHERE id=?",
            params![redoable, id],
        )?;
        Ok(())
    }

    /// Permanently deletes what `plan` lists in its folder (see
    /// [`plan_purge`]). Refuses, deleting nothing, when the folder's
    /// contents differ from the plan now. The entries are first moved, one
    /// no-clobber rename each, into a hidden folder inside it (so what is
    /// added to the folder meanwhile is never deleted); a failure or crash
    /// during that puts them back. Once all are aside the operation is
    /// committed: they are deleted (never following a link), and a crash
    /// finishes the deletion at the next [`Journal::recover`]. Not undoable;
    /// it ends Undo and Redo for every earlier operation, and its caller
    /// syncs its records like any operation's ([`Journal::unsynced`]).
    /// When some files could not be deleted the result stays committed
    /// with a note; the next recovery tries again.
    pub fn purge(
        &self,
        kind: &str,
        label: &str,
        plan: &PurgePlan,
    ) -> Result<Operation, FileOpsError> {
        ensure!(!plan.entries.is_empty(), "The folder is empty");
        let now = plan_purge(&plan.folder).context("Nothing was deleted")?;
        ensure!(
            now == *plan,
            "{} changed since it was listed; nothing was deleted",
            plan.folder.display()
        );
        let id = uuid::Uuid::new_v4().to_string();
        let staging = plan.folder.join(format!("{PURGE_STAGING_PREFIX}{id}"));
        let mut steps = Vec::with_capacity(plan.entries.len());
        for entry in &plan.entries {
            ensure!(
                directly_in(entry, &plan.folder),
                "{} is not in {}; nothing was deleted",
                entry.display(),
                plan.folder.display()
            );
            let name = entry.file_name().context("An entry has no name")?;
            steps.push(Step::rename(entry, staging.join(name)));
        }
        validate(&steps).context("Nothing was deleted")?;
        let created_dirs = create_target_parents(&steps).context("Nothing was deleted")?;
        let mut payload = Payload {
            steps,
            created_dirs,
            purge_folder: Some(plan.folder.clone()),
            removed: plan.files.clone(),
            ..Payload::default()
        };
        self.insert(&id, kind, label, State::Purging, &payload)?;
        for index in 0..payload.steps.len() {
            let mut step = payload.steps[index].clone();
            let applied = apply(&mut step, &NoSystemTrash, &mut |claim| {
                payload.steps[index].claim = Some(claim);
                self.store_keeping_sync(&id, State::Purging, &payload)
            });
            step.claim = payload.steps[index].claim.take();
            payload.steps[index] = step;
            if let Err(error) = applied {
                let reversed = reverse_steps(&payload.steps[..index], &NoSystemTrash);
                remove_created_dirs(&payload.created_dirs);
                payload.note = Some(match reversed {
                    Ok(()) => format!("{error:#}"),
                    Err(e) => format!("{error:#}; could not reverse every step: {e:#}"),
                });
                self.store(&id, State::RolledBack, &payload)?;
                return Err(error.context("Nothing was deleted").into());
            }
        }
        self.store_clearing_redo(&id, State::PurgeCommitted, &payload)?;
        self.finish_purge(&id, payload)?;
        self.operation(&id)
    }

    /// Deletes a committed purge's entries (already aside) and records it
    /// as purged; on failure it stays committed with a note.
    fn finish_purge(&self, id: &str, mut payload: Payload) -> Result<()> {
        match delete_staged(&payload) {
            Ok(()) => {
                remove_created_dirs(&payload.created_dirs);
                payload.note = None;
                self.store(id, State::Purged, &payload)
            }
            Err(error) => {
                payload.note = Some(format!(
                    "Not everything could be deleted yet (tried again at the next start): {error:#}"
                ));
                self.store(id, State::PurgeCommitted, &payload)
            }
        }
    }

    fn interrupted(&self) -> Result<Vec<String>> {
        let mut q = self.conn.prepare(INTERRUPTED_SQL)?;
        Ok(q.query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// [`Journal::recover`] that also adds to `report` what it did with each
    /// interrupted operation, also when it fails part way. An operation an
    /// earlier recovery already reported and could not finish then is left
    /// out.
    pub fn recover_reporting(
        &self,
        trash: &dyn SystemTrash,
        report: &mut Vec<Recovered>,
    ) -> Result<Vec<Operation>, FileOpsError> {
        let found = self
            .interrupted()?
            .iter()
            .map(|id| self.operation(id))
            .collect::<Result<Vec<_>, _>>()?;
        let result = self.recover(trash);
        for before in found {
            let after = self.operation(&before.id)?;
            let retried = before.note.as_deref().is_some_and(|note| {
                note.starts_with("Recovery: ") || note.starts_with("Not everything could be")
            });
            if after.state == before.state && (retried || after.note == before.note) {
                continue;
            }
            report.push(Recovered {
                before: before.state,
                operation: after,
            });
        }
        result
    }

    /// Rolls back operations a crash interrupted (an interrupted redo goes
    /// back to undone; an interrupted undo of a copy move back to done),
    /// finishes what was committed (the deletion of a purge, the trashing
    /// of the sources of copies in place) and returns every operation whose
    /// caller records still need to follow it (including those).
    pub fn recover(&self, trash: &dyn SystemTrash) -> Result<Vec<Operation>, FileOpsError> {
        for id in self.interrupted()? {
            let state = self.operation(&id)?.state;
            let mut payload = self.payload(&id)?;
            match state {
                State::PurgeCommitted => {
                    self.finish_purge(&id, payload)?;
                    continue;
                }
                State::Finishing => {
                    // The copies are the photos: the move is done; the
                    // sources not yet in the Trash are kept.
                    Self::keep_remaining_sources(&mut payload, Direction::Forward);
                    self.store(&id, State::Done, &payload)?;
                    continue;
                }
                State::UndoFinishing => {
                    Self::keep_remaining_sources(&mut payload, Direction::Back);
                    remove_created_dirs(&payload.created_dirs);
                    self.store(&id, State::Undone, &payload)?;
                    self.set_redoable(&id, true)?;
                    continue;
                }
                _ => {}
            }
            payload.note = None;
            let mut problems = Vec::new();
            let claimed_from = report_claims(&mut payload, &mut problems);
            let mut receipt_restore_failed = false;
            if state == State::Undoing && payload.has_copies() {
                // An undo copying back is rolled back: the move stays done.
                for step in &payload.steps {
                    if let Err(e) = reapply_after_undo_if_reversed(step, trash) {
                        problems.push(format!("{e:#}"));
                    }
                }
                keep_published_folders(&mut payload, Direction::Back);
                problems.extend(keep_in_place(&mut payload, Direction::Back));
                note_unjournaled_in_place(&payload.steps, Direction::Back, &mut problems);
            } else {
                for (step, &claimed) in payload.steps.iter().zip(&claimed_from).rev() {
                    if let Err(e) = restore_if_moved(step, trash, claimed) {
                        receipt_restore_failed |=
                            matches!(step.to, Target::SystemTrash { item: Some(_) })
                                && !e.is::<UnavailableTrashItem>();
                        problems.push(format!("{e:#}"));
                    }
                }
                problems.extend(keep_in_place(&mut payload, Direction::Forward));
                note_unjournaled_in_place(&payload.steps, Direction::Forward, &mut problems);
            }
            if let Err(e) = remove_staging(&payload) {
                problems.push(format!("{e:#}"));
            }
            if !(state == State::Undoing && payload.has_copies()) {
                remove_created_dirs(&payload.created_dirs);
            }
            if !problems.is_empty() {
                payload.note = Some(format!("Recovery: {}", problems.join("; ")));
            }
            if receipt_restore_failed {
                // Preserve the receipt and interrupted state for a safe retry.
                // An occupied path is not proof that its trashed entry returned.
                self.store(&id, state, &payload)?;
                continue;
            }
            match state {
                State::Undoing if payload.has_copies() => {
                    // The records may have followed nothing of the undo,
                    // but syncing done again is harmless.
                    self.store(&id, State::Done, &payload)?;
                }
                State::Undoing => {
                    self.store(&id, State::Undone, &payload)?;
                    self.set_redoable(&id, true)?;
                    // An interrupted undo may have reversed steps the
                    // caller's records still show as done.
                    self.set_synced(&id, false)?;
                }
                State::Redoing => {
                    // Back to undone: the records follow it as far as they
                    // did before the redo began.
                    keep_present_copies(&mut payload);
                    keep_published_folders(&mut payload, Direction::Forward);
                    self.store_keeping_sync(&id, State::Undone, &payload)?;
                }
                _ => {
                    // Applying or purging: nothing the records follow changed.
                    self.store(&id, State::RolledBack, &payload)?;
                    self.set_synced(&id, true)?;
                }
            }
        }
        self.unsynced()
    }

    /// Finished, undone or purged operations the caller's records do not
    /// follow yet (their sync failed or never ran), oldest first: sync them
    /// in order.
    pub fn unsynced(&self) -> Result<Vec<Operation>, FileOpsError> {
        let ids: Vec<String> = {
            let mut q = self.conn.prepare(
                "SELECT id FROM operations WHERE synced=0
                 AND state IN ('done','undone','purgeCommitted','purged') ORDER BY seq",
            )?;
            q.query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?
        };
        ids.iter().map(|id| self.operation(id)).collect()
    }

    /// Stores the caller's data with an operation (kept through undo).
    pub fn set_context(&self, id: &str, context: serde_json::Value) -> Result<(), FileOpsError> {
        let mut payload = self.payload(id)?;
        payload.context = Some(context);
        self.conn.execute(
            "UPDATE operations SET payload=? WHERE id=?",
            params![
                serde_json::to_string(&payload).map_err(anyhow::Error::from)?,
                id
            ],
        )?;
        Ok(())
    }

    /// Records that the caller's own records follow the operation's state.
    pub fn mark_synced(&self, id: &str) -> Result<(), FileOpsError> {
        Ok(self.set_synced(id, true)?)
    }

    fn set_synced(&self, id: &str, synced: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE operations SET synced=? WHERE id=?",
            params![synced, id],
        )?;
        Ok(())
    }

    /// The newest operations, newest first.
    pub fn history(&self, limit: usize) -> Result<Vec<Operation>, FileOpsError> {
        let ids: Vec<String> = {
            let mut q = self
                .conn
                .prepare("SELECT id FROM operations ORDER BY seq DESC LIMIT ?")?;
            q.query_map([limit as i64], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?
        };
        ids.iter().map(|id| self.operation(id)).collect()
    }

    pub fn operation(&self, id: &str) -> Result<Operation, FileOpsError> {
        let (kind, label, state, synced, payload, created_at): (
            String,
            String,
            String,
            bool,
            String,
            String,
        ) = self
            .conn
            .query_row(
                "SELECT kind,label,state,synced,payload,created_at FROM operations WHERE id=?",
                [id],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                },
            )
            .optional()?
            .with_context(|| format!("No file operation {id}"))?;
        let payload: Payload = serde_json::from_str(&payload).map_err(anyhow::Error::from)?;
        Ok(Operation {
            id: id.to_string(),
            kind,
            label,
            state: State::parse(&state)?,
            steps: payload.steps,
            created_dirs: payload.created_dirs,
            note: payload.note,
            context: payload.context,
            removed: payload.removed,
            kept: payload.kept,
            synced,
            created_at,
        })
    }

    /// The copies made in place that the operation's rolled-back
    /// directions left and that are still there, each the very file the
    /// move created ([`KeptCopy::is_there`]).
    pub fn kept_copies(&self, id: &str) -> Result<Vec<KeptCopy>, FileOpsError> {
        Ok(self
            .payload(id)?
            .kept
            .into_iter()
            .filter(KeptCopy::is_there)
            .collect())
    }

    /// Moves a copy the operation `id` left ([`Journal::kept_copies`]) to
    /// the system Trash and forgets it; returns the Trash item. Refused,
    /// changing nothing, for any other file: one the journal does not
    /// record as created by that operation, one that is no longer that
    /// file, one whose original is gone, or one holding anything its
    /// original does not (bytes beyond or other than the start of the
    /// original's, or another extended attribute). Nothing is ever deleted. It is
    /// not an undoable operation: putting it back would be a rename the
    /// volume cannot do without risking replacing a file (exFAT on macOS),
    /// and a redo could not hold these checks; it is taken back by dragging
    /// it out of the Trash.
    pub fn trash_kept_copy(
        &self,
        id: &str,
        path: &Path,
        trash: &dyn SystemTrash,
    ) -> Result<String, FileOpsError> {
        let mut payload = self.payload(id)?;
        let kept = payload
            .kept
            .iter()
            .find(|k| k.path == path)
            .with_context(|| {
                format!(
                    "{} is not a copy this move left; nothing was moved to the Trash",
                    path.display()
                )
            })?;
        ensure!(
            kept.is_there(),
            "{} is no longer the copy the move left; nothing was moved to the Trash",
            path.display()
        );
        ensure!(
            fs::symlink_metadata(&kept.source).is_ok_and(|m| m.is_file()),
            "The original {} is gone, so {} may be its only copy; nothing was moved to the Trash",
            kept.source.display(),
            path.display()
        );
        // Its creation time tells it only to the volume's step: what
        // decides is that it holds nothing the original does not.
        ensure!(
            volume::holds_only_source(path, &kept.source)?,
            "{} holds something its original {} does not (another program may have written \
             into it); nothing was moved to the Trash",
            path.display(),
            kept.source.display()
        );
        let item = trash.trash(path)?;
        payload.kept.retain(|k| k.path != path);
        self.conn.execute(
            "UPDATE operations SET payload=? WHERE id=?",
            params![
                serde_json::to_string(&payload).map_err(anyhow::Error::from)?,
                id
            ],
        )?;
        Ok(item)
    }

    fn payload(&self, id: &str) -> Result<Payload> {
        let payload: String =
            self.conn
                .query_row("SELECT payload FROM operations WHERE id=?", [id], |r| {
                    r.get(0)
                })?;
        Ok(serde_json::from_str(&payload)?)
    }

    fn insert(
        &self,
        id: &str,
        kind: &str,
        label: &str,
        state: State,
        payload: &Payload,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO operations(id,kind,label,state,payload) VALUES(?,?,?,?,?)",
            params![
                id,
                kind,
                label,
                state.as_str(),
                serde_json::to_string(payload)?
            ],
        )?;
        Ok(())
    }

    fn store(&self, id: &str, state: State, payload: &Payload) -> Result<()> {
        // A changed state invalidates what the caller synced.
        self.conn.execute(
            "UPDATE operations SET state=?, payload=?, synced=0 WHERE id=?",
            params![state.as_str(), serde_json::to_string(payload)?, id],
        )?;
        Ok(())
    }

    /// For states the caller's records do not see change (a redo before it
    /// is done, and its rollback to undone).
    fn store_keeping_sync(&self, id: &str, state: State, payload: &Payload) -> Result<()> {
        self.conn.execute(
            "UPDATE operations SET state=?, payload=? WHERE id=?",
            params![state.as_str(), serde_json::to_string(payload)?, id],
        )?;
        Ok(())
    }

    /// A new operation is done (or a purge committed): nothing undone
    /// before can be redone any more. One transaction.
    fn store_clearing_redo(&self, id: &str, state: State, payload: &Payload) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        self.store(id, state, payload)?;
        self.conn
            .execute("UPDATE operations SET redoable=0 WHERE redoable=1", [])?;
        tx.commit()?;
        Ok(())
    }
}

/// What emptying a folder deletes: its entries and every file and link
/// below them, listed without following links.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PurgePlan {
    /// The folder emptied (it stays), by its real path.
    pub folder: PathBuf,
    /// Its entries, sorted.
    pub entries: Vec<PathBuf>,
    /// Every file and link at or below the entries, sorted; links are
    /// deleted themselves, never what they point to.
    pub files: Vec<PathBuf>,
}

/// Moving everything in `from` into `to` (a session's Capture, Selects or
/// Output folder changed with "Move contents", G38), as the operations to
/// run, each one undo step: the files and the folders on `to`'s volume in
/// one, and each folder going to another volume in an operation of its own
/// (as [`Journal::execute`] requires). Nothing is planned when a name in
/// `from` is taken in `to`, when `to` is inside `from`, or when `from`
/// holds a link or something that is neither file nor folder: all of it
/// moves or nothing does. Empty when `from` is empty.
pub fn plan_move_contents(from: &Path, to: &Path) -> Result<Vec<Vec<Step>>, FileOpsError> {
    let real = |p: &Path| {
        p.canonical()
            .with_context(|| format!("{} is not available", p.display()))
    };
    let (from, to) = (real(from)?, real(to)?);
    ensure!(from.is_dir(), "{} is not a folder", from.display());
    ensure!(to.is_dir(), "{} is not a folder", to.display());
    ensure!(from != to, "The folders are the same");
    ensure!(
        !to.starts_with(&from),
        "{} is inside {}; its contents cannot move into it",
        to.display(),
        from.display()
    );
    let mut entries: Vec<PathBuf> = fs::read_dir(&from)?
        .map(|entry| entry.map(|e| e.path()))
        .collect::<io::Result<_>>()?;
    entries.sort();
    let mut together = Vec::new();
    let mut alone = Vec::new();
    for entry in entries {
        let meta = fs::symlink_metadata(&entry)?;
        ensure!(
            meta.is_file() || meta.is_dir(),
            "{} is a link or a special file; nothing was moved",
            entry.display()
        );
        let target = to.join(entry.file_name().context("No name")?);
        ensure!(
            fs::symlink_metadata(&target).is_err(),
            "{} is already in {}; nothing was moved",
            target.file_name().unwrap_or_default().to_string_lossy(),
            to.display()
        );
        let step = Step::moving(&entry, target)?;
        if meta.is_dir() && matches!(step.to, Target::OtherVolume { .. }) {
            alone.push(vec![step]);
        } else {
            together.push(step);
        }
    }
    let mut operations = Vec::new();
    if !together.is_empty() {
        operations.push(together);
    }
    operations.extend(alone);
    Ok(operations)
}

/// Lists what [`Journal::purge`] would delete in `folder`. The folder must
/// be given by its real path (absolute, no `..`, no link in it or on the
/// way to it) and be a folder, not a link; nothing below it is followed.
pub fn plan_purge(folder: &Path) -> Result<PurgePlan, FileOpsError> {
    ensure!(
        folder.is_absolute(),
        "{} is not an absolute path",
        folder.display()
    );
    let meta = fs::symlink_metadata(folder)
        .with_context(|| format!("{} was not found", folder.display()))?;
    ensure!(
        !meta.file_type().is_symlink(),
        "{} is a link; only a real folder can be emptied",
        folder.display()
    );
    ensure!(meta.is_dir(), "{} is not a folder", folder.display());
    let real = folder
        .canonical()
        .with_context(|| format!("Cannot resolve {}", folder.display()))?;
    ensure!(
        real == folder,
        "{} must be given by its real path ({})",
        folder.display(),
        real.display()
    );
    let mut entries: Vec<PathBuf> = fs::read_dir(folder)?
        .map(|entry| entry.map(|e| folder.join(e.file_name())))
        .collect::<io::Result<_>>()?;
    entries.sort();
    let mut files = Vec::new();
    for entry in &entries {
        list_files(entry, &mut files)?;
    }
    files.sort();
    Ok(PurgePlan {
        folder: folder.to_path_buf(),
        entries,
        files,
    })
}

fn list_files(path: &Path, files: &mut Vec<PathBuf>) -> Result<()> {
    // Not following links: a link to a folder is listed as a file.
    if fs::symlink_metadata(path)?.is_dir() {
        for entry in fs::read_dir(path)? {
            list_files(&path.join(entry?.file_name()), files)?;
        }
    } else {
        files.push(path.to_path_buf());
    }
    Ok(())
}

/// Whether `entry` is a single named entry of `folder`.
fn directly_in(entry: &Path, folder: &Path) -> bool {
    use std::path::Component;
    let Ok(below) = entry.strip_prefix(folder) else {
        return false;
    };
    let mut parts = below.components();
    matches!(
        (parts.next(), parts.next()),
        (Some(Component::Normal(_)), None)
    )
}

/// Deletes a committed purge's entries from its hidden folder. Checks the
/// journal's paths first (the hidden folder directly in the emptied one,
/// each entry directly in that), so that nothing else is ever deleted.
fn delete_staged(payload: &Payload) -> Result<()> {
    let folder = payload
        .purge_folder
        .as_deref()
        .context("The purge has no folder")?;
    let mut first_error = None;
    for step in &payload.steps {
        let Target::Path { path } = &step.to else {
            bail!("A purge step leads to the system Trash");
        };
        let staging = path.parent().context("A purge entry has no folder")?;
        ensure!(
            directly_in(staging, folder)
                && staging
                    .file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with(PURGE_STAGING_PREFIX))
                && directly_in(path, staging)
                && directly_in(&step.from, folder),
            "{} is not an entry set aside in {}; it was not deleted",
            path.display(),
            folder.display()
        );
        if let Err(e) = remove_tree(path) {
            first_error.get_or_insert(
                anyhow::Error::new(e).context(format!("Cannot delete {}", path.display())),
            );
        }
    }
    first_error.map_or(Ok(()), Err)
}

/// Deletes a file, a link (not what it points to) or a folder with
/// everything in it (links inside are deleted, never followed). Already
/// gone is fine.
fn remove_tree(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => fs::remove_dir_all(path),
        // A link to a folder is a directory entry on Windows.
        Ok(meta) if meta.file_type().is_symlink() => {
            fs::remove_file(path).or_else(|e| fs::remove_dir(path).map_err(|_| e))
        }
        Ok(_) => fs::remove_file(path),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

fn exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

#[cfg(windows)]
fn hard_link_count(path: &Path) -> std::io::Result<u32> {
    use std::os::windows::io::AsRawHandle;
    // BY_HANDLE_FILE_INFORMATION, all fields DWORD or FILETIME (two DWORDs).
    #[repr(C)]
    #[derive(Default)]
    struct Information {
        _attributes: u32,
        _creation: [u32; 2],
        _access: [u32; 2],
        _write: [u32; 2],
        _volume: u32,
        _size_high: u32,
        _size_low: u32,
        links: u32,
        _index_high: u32,
        _index_low: u32,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFileInformationByHandle(
            handle: *mut std::ffi::c_void,
            information: *mut Information,
        ) -> i32;
    }
    let file = std::fs::File::open(path)?;
    let mut information = Information::default();
    // SAFETY: the file owns a live handle and the writable structure matches
    // the Win32 layout for the duration of the call.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut information) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(information.links)
}

/// Refuse to trash a photo whose inode is also another registered photo
/// that stays (is not among `sources`). A rename removes just one name, but
/// the surviving photo still shares its bytes and must be named to the user
/// before any operation starts; the app then offers to trash only the
/// selected names (G40), which keeps the named one. When every registered
/// name of the file is selected, nothing stays and nothing is refused.
pub fn refuse_shared_photos(sources: &[PathBuf], registered: &[PathBuf]) -> Result<()> {
    if let Some((source, other)) = shared_photos(sources, registered)?.into_iter().next() {
        anyhow::bail!(
            "{} shares its file with {}; nothing was trashed",
            source.display(),
            other.display()
        );
    }
    Ok(())
}

/// Each of `sources` whose file is also a registered photo that is not
/// among `sources`, with one such photo (the one that keeps the file).
pub fn shared_photos(
    sources: &[PathBuf],
    registered: &[PathBuf],
) -> Result<Vec<(PathBuf, PathBuf)>> {
    let mut shared = Vec::new();
    for source in sources {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if std::fs::metadata(source)?.nlink() < 2 {
                continue;
            }
        }
        #[cfg(windows)]
        if hard_link_count(source)? == 1 {
            continue;
        }
        let selected = |path: &PathBuf| -> Result<bool> {
            for other in sources {
                if other == path || other.canonical()? == path.canonical()? {
                    return Ok(true);
                }
            }
            Ok(false)
        };
        for other in registered {
            if source != other && same_file(source, other) {
                // Symlink/prefix spellings of the same name are not a second
                // hard link. Canonicalization preserves distinct hard-link names.
                if source.canonical()? == other.canonical()? || selected(other)? {
                    continue;
                }
                shared.push((source.clone(), other.clone()));
                break;
            }
        }
    }
    Ok(shared)
}

/// Resolve case aliases using the entry's stored spelling. Hard link
/// names still name different directory entries.
fn stored_path(path: &Path) -> PathBuf {
    if fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file()) {
        return rawtonic_fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    }
    path.to_path_buf()
}

/// Preflight the complete move, including companions. Execution and redo
/// repeat validation because the destination can change after preview.
pub fn validate_move(steps: &[Step]) -> Result<(), FileOpsError> {
    Ok(validate(steps)?)
}

// Ask the destination itself, including on systems with per-directory
// case sensitivity. Never claim a planned name just to test its spelling.
fn ignores_case(folder: &Path) -> io::Result<bool> {
    let probe = rawtonic_fs::temp::file_for(&folder.join("case"))?;
    let name = probe.path().file_name().unwrap().to_ascii_uppercase();
    let alias = probe.path().with_file_name(name);
    match fs::symlink_metadata(&alias) {
        Ok(_) => Ok(same_file(probe.path(), &alias)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

fn validate(steps: &[Step]) -> Result<()> {
    validate_with(steps, ignores_case)
}

fn validate_with(steps: &[Step], probe: impl Fn(&Path) -> io::Result<bool>) -> Result<()> {
    let mut spellings = BTreeMap::new();
    let mut sensitive = HashSet::new();
    let mut sources = HashSet::new();
    let mut targets = HashSet::new();
    let mut vacated = HashSet::new();
    for step in steps {
        ensure!(
            step.from.is_absolute(),
            "{} is not an absolute path",
            step.from.display()
        );
        ensure!(
            sources.insert(step.from.clone()),
            "{} appears twice",
            step.from.display()
        );
        ensure!(exists(&step.from), "{} was not found", step.from.display());
        ensure!(
            !targets.contains(&stored_path(&step.from)),
            "{} would be replaced before it could move",
            step.from.display()
        );
        if let Some(path) = step.target() {
            ensure!(
                path.is_absolute(),
                "{} is not an absolute path",
                path.display()
            );
            ensure!(
                targets.insert(stored_path(path)),
                "Two files would be named {}",
                path.display()
            );
            // Only probe when a second spelling is actually planned. A
            // missing destination directory inherits its parent's policy.
            if let (Some(parent), Some(name)) = (path.parent(), path.file_name()) {
                let key = (parent, name.to_string_lossy().to_lowercase());
                if let Some(first) = spellings.insert(key, path)
                    && !sensitive.contains(parent)
                {
                    let folder = parent
                        .ancestors()
                        .find(|p| p.is_dir())
                        .context("Cannot find the destination folder")?;
                    ensure!(
                        !probe(folder).with_context(|| format!(
                            "Cannot check file names in {}",
                            folder.display()
                        ))?,
                        "{} and {} would have the same name in this folder, which ignores letter case",
                        first.display(),
                        path.display()
                    );
                    sensitive.insert(parent);
                }
            }
            ensure!(path != step.from, "{} would not move", path.display());
            ensure!(
                !path.starts_with(&step.from),
                "{} cannot be moved into itself",
                step.from.display()
            );
            match &step.to {
                Target::OtherVolume { copy, .. } if copy.present => {}
                Target::OtherVolume { .. } => {
                    ensure!(!exists(path), "{} already exists", path.display())
                }
                _ => ensure!(
                    !exists(path)
                        || rawtonic_fs::same_directory_entry(&step.from, path)
                        || vacated.contains(&stored_path(path)),
                    "{} already exists",
                    path.display()
                ),
            }
            if let Target::Path { .. } = step.to {
                ensure!(
                    same_volume(&step.from, path)?,
                    "{} is on another volume than {}; a rename cannot move it there",
                    path.display(),
                    step.from.display()
                );
            }
        }
        // An ordered rename may make room for another rename (a JPEG's
        // old stem XMP, then the incoming RAW's). Copy moves require a
        // free path throughout staging and undo.
        if matches!(&step.to, Target::Path { .. })
            && fs::symlink_metadata(&step.from).is_ok_and(|m| m.is_file())
        {
            vacated.insert(stored_path(&step.from));
        }
    }
    // A folder copied to another volume moves on its own: what keeps its
    // published copy (see `unpublish`) need not care for other steps.
    ensure!(
        steps.len() == 1
            || !steps
                .iter()
                .any(|s| matches!(&s.to, Target::OtherVolume { copy, .. } if copy.folder)),
        "A folder moves to another drive in an operation of its own"
    );
    Ok(())
}

/// Creates missing parent folders of the targets; returns them outermost first.
fn create_target_parents(steps: &[Step]) -> Result<Vec<PathBuf>> {
    let mut created = Vec::new();
    for step in steps {
        let Some(path) = step.target() else {
            continue;
        };
        let Some(parent) = path.parent() else {
            continue;
        };
        let mut missing: Vec<&Path> = parent.ancestors().take_while(|p| !exists(p)).collect();
        missing.reverse();
        for dir in missing {
            fs::create_dir(dir)
                .with_context(|| format!("Cannot create the folder {}", dir.display()))?;
            created.push(dir.to_path_buf());
        }
    }
    Ok(created)
}

fn remove_created_dirs(dirs: &[PathBuf]) {
    for dir in dirs.iter().rev() {
        // Only empty folders go; anything placed there since stays.
        let _ = fs::remove_dir(dir);
    }
}

/// Renames `from` to `to` without replacing anything, journaling a claim
/// through `note` first.
fn rename_noting(from: &Path, to: &Path, note: NoteClaim) -> io::Result<()> {
    rawtonic_fs::rename_no_clobber_noting(from, to, |claim| {
        note(StepClaim {
            from: from.to_path_buf(),
            to: to.to_path_buf(),
            claim: *claim,
        })
        .map_err(io::Error::other)
    })
    .map(drop)
}

fn apply(step: &mut Step, trash: &dyn SystemTrash, note: NoteClaim) -> Result<()> {
    match &mut step.to {
        Target::Path { path } => rename_noting(&step.from, path, note)
            .with_context(|| format!("Cannot move {} to {}", step.from.display(), path.display())),
        Target::SystemTrash { item } => match trash.trash(&step.from) {
            Ok(trashed) => {
                *item = Some(trashed);
                Ok(())
            }
            // The Trash took it but could not prove where: never claim
            // that nothing changed while the entry has left its folder.
            Err(e) if proven_absent(&step.from) => {
                Err(anyhow::Error::new(LeftInTrash).context(format!(
                    "{} went to the Trash, which could not confirm it ({e:#}); \
                     put it back from there to undo",
                    step.from.display()
                )))
            }
            Err(e) => Err(e.context(format!("Cannot move {} to the Trash", step.from.display()))),
        },
        Target::OtherVolume { .. } => publish(step, Direction::Forward),
    }
}

fn reverse(step: &Step, trash: &dyn SystemTrash, note: NoteClaim) -> Result<()> {
    match &step.to {
        Target::Path { path } => rename_noting(path, &step.from, note).with_context(|| {
            format!(
                "Cannot move {} back to {}",
                path.display(),
                step.from.display()
            )
        }),
        Target::SystemTrash { item } => {
            let item = item.as_deref().context("Trashed item was not recorded")?;
            if let Some(parent) = step.from.parent() {
                fs::create_dir_all(parent)?;
            }
            trash
                .restore(item, &step.from)
                .with_context(|| format!("Cannot put {} back from the Trash", step.from.display()))
        }
        Target::OtherVolume { .. } => unpublish(step, Direction::Forward),
    }
}

fn reverse_steps(steps: &[Step], trash: &dyn SystemTrash) -> Result<()> {
    let mut first_error = None;
    for step in steps.iter().rev() {
        if let Err(e) = reverse(step, trash, &mut unjournaled) {
            first_error.get_or_insert(e);
        }
    }
    first_error.map_or(Ok(()), Err)
}

/// Recovery: names what interrupted renames claimed and left (a second
/// link, an empty placeholder) while it is still that entry; it is never
/// removed (by then the name may hold another program's file). Returns, per
/// step, whether such a leftover occupies the step's original name (an
/// interrupted undo's claim): that name then does not hold the file.
fn report_claims(payload: &mut Payload, problems: &mut Vec<String>) -> Vec<bool> {
    let mut at_from = vec![false; payload.steps.len()];
    for (index, step) in payload.steps.iter_mut().enumerate() {
        let Some(claimed) = step.claim.take() else {
            continue;
        };
        if rawtonic_fs::claim_left(&claimed.from, &claimed.to, &claimed.claim) {
            at_from[index] = claimed.to == step.from;
            let what = match claimed.claim.kind {
                rawtonic_fs::ClaimKind::Link => "a second link of the file",
                rawtonic_fs::ClaimKind::Placeholder => "an empty placeholder file",
                rawtonic_fs::ClaimKind::PlaceholderFolder => "an empty placeholder folder",
            };
            problems.push(format!(
                "{} is {what} an interrupted rename of {} left; it was not removed",
                claimed.to.display(),
                claimed.from.display()
            ));
        }
    }
    at_from
}

/// Recovery: reverses a step only where the file system shows it applied.
/// `claimed_from`: what is at the original name is a leftover of an
/// interrupted rename back, not the file.
fn restore_if_moved(step: &Step, trash: &dyn SystemTrash, claimed_from: bool) -> Result<()> {
    if let Target::OtherVolume { .. } = step.to {
        // The source stays until the operation finishes; only a published
        // copy is taken back.
        return unpublish(step, Direction::Forward);
    }
    if let Target::SystemTrash { item: Some(item) } = &step.to {
        if let Some(parent) = step.from.parent() {
            fs::create_dir_all(parent)?;
        }
        return trash.restore_for_recovery(item, &step.from);
    }
    if exists(&step.from) && !claimed_from {
        return Ok(());
    }
    match &step.to {
        Target::Path { path } if exists(path) => reverse(step, trash, &mut unjournaled),
        Target::Path { path } => bail!(
            "neither {} nor {} exists",
            step.from.display(),
            path.display()
        ),
        Target::SystemTrash { item: Some(item) } if trash.contains(item) => {
            reverse(step, trash, &mut unjournaled)
        }
        Target::SystemTrash { .. } => bail!(
            "{} may be in the system Trash; put it back from there",
            step.from.display()
        ),
        Target::OtherVolume { .. } => unreachable!("handled above"),
    }
}

/// (source, destination) of a copy move's step in a direction.
fn copy_ends(step: &Step, direction: Direction) -> Option<(PathBuf, PathBuf)> {
    let Target::OtherVolume { path, .. } = &step.to else {
        return None;
    };
    Some(match direction {
        Direction::Forward => (step.from.clone(), path.clone()),
        Direction::Back => (path.clone(), step.from.clone()),
    })
}

/// Whether `path` is what a copy move's step moves: a file, or for a
/// folder step a real folder (never a link).
fn is_kind(path: &Path, folder: bool) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| if folder { m.is_dir() } else { m.is_file() })
}

/// Whether two files, or two folders with everything in them, hold the
/// same bytes and kept extended attributes.
fn same_entry(a: &Path, b: &Path, folder: bool) -> Result<bool> {
    if folder {
        tree::same(a, b)
    } else {
        Ok(same_content(a, b, false, None)? && xattr::same(a, b))
    }
}

/// The bytes a copy of `path` (a file or a folder) writes; 0 when unknown.
fn bytes_of(path: &Path) -> u64 {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => tree::size(path).map(|(bytes, _)| bytes).unwrap_or(0),
        Ok(meta) => meta.len(),
        Err(_) => 0,
    }
}

/// Records how a source that is not copied looks now (an original an undo
/// leaves in place, a copy a redo takes over): its stamp, or a folder's
/// entries with theirs.
fn record_source(copy: &mut CopyState, path: &Path) -> Result<()> {
    if copy.folder {
        copy.tree = Some(tree::list(path)?);
    } else {
        copy.stamp = Some(Stamp::of(path)?);
    }
    Ok(())
}

/// Whether a source is as recorded when its copy was verified.
fn source_unchanged(copy: &CopyState, path: &Path) -> bool {
    match &copy.tree {
        Some(entries) => tree::unchanged(path, entries).unwrap_or(false),
        None => Stamp::of(path).ok() == copy.stamp,
    }
}

/// Whether a verified copy is still there as it was verified.
fn copy_unchanged(copy: &CopyState, path: &Path) -> bool {
    match &copy.tree {
        Some(entries) => tree::copy_unchanged(path, entries),
        None => Stamp::of(path).ok() == copy.copy_stamp,
    }
}

/// A redo rolled back: the copies it was to take over are copies its undo
/// kept again, so the next redo takes them over too.
fn keep_present_copies(payload: &mut Payload) {
    for step in &mut payload.steps {
        if let Target::OtherVolume { copy, .. } = &mut step.to
            && copy.present
        {
            copy.kept = true;
        }
    }
}

/// Adds what the user should know to the payload's note.
fn add_note(payload: &mut Payload, lines: Vec<String>) {
    if lines.is_empty() {
        return;
    }
    let mut note = payload.note.take().map(|n| vec![n]).unwrap_or_default();
    note.extend(lines);
    payload.note = Some(note.join("; "));
}

/// Which way a copy move runs: the move itself, or its undo (copying back
/// from the target to the original place).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Direction {
    Forward,
    Back,
}

/// The folder next to a target that a copy move stages its copies in
/// (followed by a fresh id).
const MOVE_STAGING_PREFIX: &str = ".rawtonic-moving-";

/// (source, destination) of every file a direction copies: an undo copies
/// back only what the move did not keep in place.
fn copy_pairs(steps: &[Step], direction: Direction) -> Vec<(PathBuf, PathBuf)> {
    steps
        .iter()
        .filter_map(|step| match (&step.to, direction) {
            (Target::OtherVolume { path, copy }, Direction::Forward) if !copy.present => {
                Some((step.from.clone(), path.clone()))
            }
            (Target::OtherVolume { path, copy }, Direction::Back) if !copy.kept => {
                Some((path.clone(), step.from.clone()))
            }
            _ => None,
        })
        .collect()
}

/// What a set of copies needs: per destination volume, the bytes to copy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CopyNeed {
    pub volume: VolumeInfo,
    pub bytes: u64,
    pub files: usize,
}

/// The volumes a set of (source, destination) copies writes to and what
/// each needs (a folder's: every file in it), refusing what a copy move
/// does not support: a source that is neither a regular file nor a folder
/// (a link), a folder with such an entry in it, and sources or
/// destinations on network drives.
pub fn copy_needs(pairs: &[(PathBuf, PathBuf)]) -> Result<Vec<CopyNeed>, FileOpsError> {
    let mut needs: BTreeMap<PathBuf, CopyNeed> = BTreeMap::new();
    for (source, destination) in pairs {
        let meta = fs::symlink_metadata(source)
            .with_context(|| format!("{} was not found", source.display()))?;
        ensure!(
            meta.is_file() || meta.is_dir(),
            "{} is a link or special file; only files and folders can be moved to another drive",
            source.display()
        );
        let (bytes, files) = if meta.is_dir() {
            tree::size(source)?
        } else {
            (meta.len(), 1)
        };
        let from = volume_info(source)?;
        ensure!(
            !from.network,
            "{} is on a network drive ({}); moving photos from network drives is not supported yet",
            source.display(),
            from.name
        );
        let to = volume_info(destination)?;
        ensure!(
            !to.network,
            "{} is a network drive; moving photos to network drives is not supported yet",
            to.name
        );
        // One need per volume: a folder a volume is mounted into makes a
        // different mount point for the same drive, so the root decides.
        let key = match needs
            .iter()
            .find(|(mount, _)| volume::same_mount(mount, &to.mount_point))
        {
            Some((mount, _)) => mount.clone(),
            None => to.mount_point.clone(),
        };
        let need = needs.entry(key).or_insert_with(|| CopyNeed {
            volume: to,
            bytes: 0,
            files: 0,
        });
        need.bytes += bytes;
        need.files += files;
    }
    Ok(needs.into_values().collect())
}

/// [`copy_needs`], refusing when a volume has too little free space (the
/// bytes plus [`SPACE_RESERVE`]).
fn check_copies(pairs: &[(PathBuf, PathBuf)]) -> Result<()> {
    for need in copy_needs(pairs)? {
        ensure!(
            need.volume.free_bytes >= need.bytes.saturating_add(SPACE_RESERVE),
            "{} to copy do not fit on {}: {} free there, and {} are kept free",
            format_bytes(need.bytes),
            need.volume.name,
            format_bytes(need.volume.free_bytes),
            format_bytes(SPACE_RESERVE)
        );
    }
    Ok(())
}

/// Bytes for a message, in decimal units as file browsers show them.
pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["bytes", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1000.0 && unit + 1 < UNITS.len() {
        value /= 1000.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} bytes")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// Plans where a direction stages its copies: one new staging folder per
/// destination folder, each file named by its step's number in it. Returns the staging
/// folders (not made yet). The progress of the direction starts over; an
/// undo keeps what the move recorded about the originals.
fn plan_staging(steps: &mut [Step], direction: Direction) -> Result<Vec<PathBuf>> {
    let mut folders: BTreeMap<PathBuf, PathBuf> = BTreeMap::new();
    for (index, step) in steps.iter_mut().enumerate() {
        let from = step.from.clone();
        let Target::OtherVolume { path, copy } = &mut step.to else {
            continue;
        };
        copy.copied = false;
        copy.stamp = None;
        copy.copy_stamp = None;
        copy.tree = None;
        copy.in_place = false;
        copy.created = false;
        copy.born = None;
        copy.staged = None;
        copy.trashed = None;
        let destination = match direction {
            Direction::Forward if copy.present => continue,
            Direction::Forward => path.clone(),
            Direction::Back if copy.kept => continue,
            Direction::Back => from,
        };
        let Some(parent) = destination.parent() else {
            bail!("{} has no folder", destination.display());
        };
        let staging = folders.entry(parent.to_path_buf()).or_insert_with(|| {
            parent.join(format!("{MOVE_STAGING_PREFIX}{}", uuid::Uuid::new_v4()))
        });
        // The step's number alone: a name of any length fits.
        copy.staged = Some(staging.join(index.to_string()));
    }
    Ok(folders.into_values().collect())
}

/// Whether copies of `sources` can be put in `folder` without risking
/// replacing a file and keeping their extended attributes (ADR 0016):
/// makes a staging folder there, probes an exclusive rename in it (and
/// keeping an attribute, when a source has some) and removes it again.
pub fn probe_folder(folder: &Path, sources: &[PathBuf]) -> Result<(), FileOpsError> {
    let dir = folder.join(format!("{MOVE_STAGING_PREFIX}{}", uuid::Uuid::new_v4()));
    fs::create_dir(&dir).with_context(|| format!("Cannot write in {}", folder.display()))?;
    let result = publish_mode(&dir).and_then(|mode| {
        if mode == Publish::InPlace
            && let Some(folder) = sources
                .iter()
                .find(|s| fs::symlink_metadata(s).is_ok_and(|m| m.is_dir()))
        {
            bail!("{}", folder_in_place_refusal(folder));
        }
        let pairs: Vec<_> = sources.iter().map(|s| (s.clone(), dir.clone())).collect();
        match first_with_attributes(&pairs)? {
            Some((file, attributes)) => Ok(xattr::probe(&dir)
                .map_err(|e| xattr::cannot_keep(folder, &file, &attributes, &e))?),
            None => Ok(()),
        }
    });
    volume::remove_probe(&dir);
    let _ = fs::remove_dir(&dir);
    result
}

/// Why a folder cannot be moved to a volume that publishes in place.
fn folder_in_place_refusal(folder: &Path) -> String {
    format!(
        "The drive cannot rename files without risking replacing one (such as exFAT \
         drives on macOS), so the folder {} cannot be moved to it as a whole; its photos \
         can be moved; nothing was moved",
        folder.display()
    )
}

/// The first file or folder of the copies' sources (in a folder, at any
/// depth) with extended attributes a copy keeps, and those attributes.
fn first_with_attributes(
    pairs: &[(PathBuf, PathBuf)],
) -> Result<Option<(PathBuf, Vec<xattr::Attribute>)>> {
    for (source, _) in pairs {
        if let Some(found) = tree::with_attributes(source)? {
            return Ok(Some(found));
        }
    }
    Ok(None)
}

/// Whether `dir` is a staging folder of a copy move.
fn is_staging_dir(dir: &Path) -> bool {
    dir.file_name()
        .is_some_and(|n| n.to_string_lossy().starts_with(MOVE_STAGING_PREFIX))
}

/// Removes the staging folders of the payload: only the staged names the
/// journal recorded directly in them (files, never following a link) and
/// the probe files, then each folder if it is empty. A folder that is not
/// a staging folder is never touched.
fn remove_staging(payload: &Payload) -> Result<()> {
    let mut problems = Vec::new();
    for dir in &payload.staging_dirs {
        // A real folder of that name, never one put in its place by a link.
        let real = fs::symlink_metadata(dir).map(|m| m.is_dir() && !m.file_type().is_symlink());
        match real {
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Ok(true) if is_staging_dir(dir) => {}
            _ => {
                problems.push(format!(
                    "{} is not a staging folder; it was left",
                    dir.display()
                ));
                continue;
            }
        }
        for step in &payload.steps {
            let Target::OtherVolume { copy, .. } = &step.to else {
                continue;
            };
            let Some(staged) = copy.staged.as_deref().filter(|s| directly_in(s, dir)) else {
                continue;
            };
            match fs::symlink_metadata(staged) {
                Ok(meta) if meta.is_file() => {
                    if let Err(e) = fs::remove_file(staged) {
                        problems.push(format!("Cannot remove {}: {e}", staged.display()));
                    }
                }
                // A folder's copy: only what is a copy of the moved folder.
                Ok(meta) if meta.is_dir() && copy.folder => {
                    if let Err(e) = remove_staged_folder(staged, step) {
                        problems.push(format!("{e:#}"));
                    }
                }
                Ok(_) => problems.push(format!("{} is not a copy; it was left", staged.display())),
                Err(_) => {}
            }
        }
        volume::remove_probe(dir);
        match fs::remove_dir(dir) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => problems.push(format!("Cannot remove the folder {}: {e}", dir.display())),
        }
    }
    if problems.is_empty() {
        Ok(())
    } else {
        bail!(problems.join("; "))
    }
}

/// Puts a verified staged copy at its destination with an exclusive rename.
fn publish(step: &Step, direction: Direction) -> Result<()> {
    let Target::OtherVolume { path, copy } = &step.to else {
        bail!("Not a copy move");
    };
    let destination = match direction {
        Direction::Forward => path.as_path(),
        Direction::Back => step.from.as_path(),
    };
    let Some(staged) = copy.staged.as_deref() else {
        // An undo leaves a kept original where it is.
        return Ok(());
    };
    ensure!(copy.copied, "{} was not copied", staged.display());
    if copy.in_place {
        // Verified under its final name already.
        return Ok(());
    }
    rename_no_clobber(staged, destination).with_context(|| {
        format!(
            "Cannot put the copy of {} at {}",
            step.from.display(),
            destination.display()
        )
    })?;
    if let Some(parent) = destination.parent() {
        sync_folder(parent)?;
    }
    #[cfg(test)]
    crash::point("published");
    Ok(())
}

/// Takes a published copy back into its staging folder (to be removed with
/// it), where the file system shows it was published and it still holds
/// its source's bytes. A copy that differs from its source, or whose
/// source is gone, stays where it is: both are never lost.
fn unpublish(step: &Step, direction: Direction) -> Result<()> {
    let Target::OtherVolume { path, copy } = &step.to else {
        bail!("Not a copy move");
    };
    let (source, destination) = match direction {
        Direction::Forward => (step.from.as_path(), path.as_path()),
        Direction::Back => (path.as_path(), step.from.as_path()),
    };
    let Some(staged) = copy.staged.as_deref() else {
        return Ok(());
    };
    if copy.in_place {
        // Never taken back (see `keep_in_place`).
        return Ok(());
    }
    if !copy.copied || exists(staged) || !exists(destination) {
        // Never published (a file there now is someone else's).
        return Ok(());
    }
    // A published folder is never taken back: by now anything may be
    // writing in it. Both stay; the original is untouched.
    ensure!(
        !copy.folder,
        "the complete, verified copy of {} stays at {}, and the original is unchanged",
        source.display(),
        destination.display()
    );
    // The source must be a file of its own: not gone, not a link (or a
    // hard link) to the copy, which would then be the only one left.
    ensure!(
        is_kind(source, copy.folder) && !same_file(source, destination),
        "{} is gone or not a file of its own; its copy stays at {}",
        source.display(),
        destination.display()
    );
    ensure!(
        same_entry(source, destination, copy.folder)?,
        "{} differs from {} now; both were kept",
        destination.display(),
        source.display()
    );
    rename_no_clobber(destination, staged)
        .map(drop)
        .with_context(|| format!("Cannot take the copy at {} back", destination.display()))
}

/// A direction rolled back after it published a folder: that copy is
/// never taken back (see `unpublish`), so both folders stay and the step
/// counts as having kept its original, as when an original could not go to
/// the Trash: a later undo trashes only the moved folder (while the two are
/// the same), a later redo takes the folder there as its copy. Returns what
/// stays where, for the error.
fn keep_published_folders(payload: &mut Payload, direction: Direction) -> Vec<String> {
    let mut kept = Vec::new();
    for step in &mut payload.steps {
        let Some((source, destination)) = copy_ends(step, direction) else {
            continue;
        };
        if let Target::OtherVolume { copy, .. } = &mut step.to
            && copy.folder
            && copy.copied
            && copy.staged.as_deref().is_some_and(|s| !exists(s))
            && is_kind(&source, true)
            && is_kind(&destination, true)
        {
            copy.kept = true;
            kept.push(format!(
                "the complete copy of {} stays at {}",
                source.display(),
                destination.display()
            ));
        }
    }
    kept
}

/// The context of a rolled-back direction's error: nothing changed, or
/// what stays (`kept`).
fn rolled_back(nothing: &str, kept: &[String]) -> String {
    if kept.is_empty() {
        nothing.to_string()
    } else {
        format!("Not everything was put back: {}", kept.join("; "))
    }
}

/// Removes a folder's staged copy: only the files below it that are at a
/// path the moved folder has (recorded with its copy, or there now at
/// either end), then the folders that are empty then. Anything else stays,
/// and with it the staged folder, which the error names.
fn remove_staged_folder(staged: &Path, step: &Step) -> Result<()> {
    let Target::OtherVolume { path, copy } = &step.to else {
        bail!("Not a copy move");
    };
    let mut known: HashSet<PathBuf> = copy.tree.iter().flatten().map(|e| e.path.clone()).collect();
    for end in [&step.from, path] {
        if let Ok(entries) = tree::list(end) {
            known.extend(entries.into_iter().map(|e| e.path));
        }
    }
    let entries = tree::list(staged)
        .with_context(|| format!("{} was left: it holds more than a copy", staged.display()))?;
    for entry in entries.iter().rev() {
        let below = staged.join(&entry.path);
        if entry.folder {
            let _ = fs::remove_dir(&below);
        } else if known.contains(&entry.path) {
            fs::remove_file(&below)
                .with_context(|| format!("Cannot remove {}", below.display()))?;
        }
    }
    fs::remove_dir(staged).with_context(|| {
        format!(
            "{} was left: it holds files that are not copies of {}",
            staged.display(),
            step.from.display()
        )
    })
}

/// What a rolled-back direction leaves of the copies it made in place
/// (`CopyState::in_place`), for its note and error; each one still the
/// file the direction created is recorded in `payload.kept`. Such a file
/// is visible from its creation on, so another program may have written
/// into it or opened it meanwhile; it is never removed again (ADR 0016),
/// complete or not, while its source was never touched. Only the user may
/// move it to the Trash ([`Journal::trash_kept_copy`]).
fn keep_in_place(payload: &mut Payload, direction: Direction) -> Vec<String> {
    let mut kept = Vec::new();
    for step in &payload.steps {
        let Some((source, destination)) = copy_ends(step, direction) else {
            continue;
        };
        if let Target::OtherVolume { copy, .. } = &step.to
            && copy.in_place
            && copy.created
            && fs::symlink_metadata(&destination).is_ok_and(|m| m.is_file())
        {
            kept.push(if copy.copied {
                format!(
                    "the verified copy of {} stays at {}; the original was not touched",
                    source.display(),
                    destination.display()
                )
            } else {
                format!(
                    "a copy of {}, maybe incomplete, stays at {}; the original was not touched",
                    source.display(),
                    destination.display()
                )
            });
            if let Some(born) = copy.born {
                let left = KeptCopy {
                    path: destination,
                    source,
                    complete: copy.copied,
                    born,
                };
                if left.is_there() {
                    payload.kept.retain(|k| k.path != left.path);
                    payload.kept.push(left);
                }
            }
        }
    }
    kept
}

/// A copy a rolled-back direction made in place and left under its final
/// name (ADR 0016).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeptCopy {
    pub path: PathBuf,
    /// The original it is a copy of (not touched by the move).
    pub source: PathBuf,
    /// It was verified to hold all of the original's bytes (otherwise it
    /// may hold only their start).
    pub complete: bool,
    /// When the direction created it (`CopyState::born`).
    pub born: Born,
}

impl KeptCopy {
    /// The file at `path` is still the one the direction created (a file,
    /// not a link, with that creation time), whatever was written into it.
    /// Creation times resolve to the volume's step (10 ms on exFAT, 2 s on
    /// FAT): a file made under the name within that step of the copy's
    /// removal is not told apart.
    pub fn is_there(&self) -> bool {
        fs::symlink_metadata(&self.path)
            .is_ok_and(|m| m.is_file() && Born::of(&m) == Some(self.born))
    }
}

/// A file's creation time, as its volume records it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Born {
    pub secs: i64,
    pub nanos: u32,
}

impl Born {
    /// `None` where the volume or the platform does not tell it.
    fn of(meta: &fs::Metadata) -> Option<Self> {
        let since = meta
            .created()
            .ok()?
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?;
        Some(Self {
            secs: since.as_secs() as i64,
            nanos: since.subsec_nanos(),
        })
    }
}

/// After a crash: a copy to be made in place whose creation was not
/// journaled may have left an empty file under its final name (the crash
/// came between creating and journaling it). Such a name may also be
/// someone else's, so it is not removed; the note says so.
fn note_unjournaled_in_place(steps: &[Step], direction: Direction, problems: &mut Vec<String>) {
    for step in steps {
        let Some((_, destination)) = copy_ends(step, direction) else {
            continue;
        };
        if let Target::OtherVolume { copy, .. } = &step.to
            && copy.in_place
            && !copy.created
            && fs::symlink_metadata(&destination).is_ok_and(|m| m.is_file() && m.len() == 0)
        {
            problems.push(format!(
                "{} may be an empty file the interrupted move left; it was not removed",
                destination.display()
            ));
        }
    }
}

/// Undo of one step: renames back, puts back from the Trash, publishes a
/// copy back.
fn reverse_for_undo(step: &Step, trash: &dyn SystemTrash, note: NoteClaim) -> Result<()> {
    match step.to {
        Target::OtherVolume { .. } => publish(step, Direction::Back),
        _ => reverse(step, trash, note),
    }
}

/// Re-applies a step an undo had reversed, when the undo fails.
fn reapply_after_undo(step: &mut Step, trash: &dyn SystemTrash) -> Result<()> {
    match step.to {
        Target::OtherVolume { .. } => unpublish(step, Direction::Back),
        _ => apply(step, trash, &mut unjournaled),
    }
}

/// Recovery of an undo of a copy move: re-applies each step the file
/// system shows reversed, so the operation is done again.
fn reapply_after_undo_if_reversed(step: &Step, trash: &dyn SystemTrash) -> Result<()> {
    match &step.to {
        Target::OtherVolume { .. } => unpublish(step, Direction::Back),
        Target::Path { path } if exists(&step.from) && !exists(path) => {
            rename_no_clobber(&step.from, path)
                .map(drop)
                .with_context(|| {
                    format!("Cannot move {} to {}", step.from.display(), path.display())
                })
        }
        Target::SystemTrash { .. } if exists(&step.from) => trash
            .trash(&step.from)
            .map(drop)
            .with_context(|| format!("Cannot move {} to the Trash", step.from.display())),
        _ => Ok(()),
    }
}

/// Whether `a` and `b` are one file (a case-only rename on a
/// case-insensitive volume), as the journal's no-clobber checks see it.
#[cfg(unix)]
pub fn same_file(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (fs::symlink_metadata(a), fs::symlink_metadata(b)) {
        (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
        _ => false,
    }
}

/// Windows: the volume serial and file index. A spelling comparison would
/// call two files one where a folder is case-sensitive (NTFS allows it per
/// folder) or where the system folds case differently from Rust.
#[cfg(windows)]
pub fn same_file(a: &Path, b: &Path) -> bool {
    same_file::is_same_file(a, b).unwrap_or(false)
}

#[cfg(not(any(unix, windows)))]
pub fn same_file(a: &Path, b: &Path) -> bool {
    let _ = (a, b);
    false
}

/// The volume of `path`'s nearest existing ancestor.
#[cfg(unix)]
fn same_volume(from: &Path, to: &Path) -> Result<bool> {
    use std::os::unix::fs::MetadataExt;
    let source = fs::symlink_metadata(from)?.dev();
    let existing = to
        .ancestors()
        .skip(1)
        .find(|p| exists(p))
        .context("Target has no existing folder")?;
    Ok(fs::metadata(existing)?.dev() == source)
}

#[cfg(not(unix))]
fn same_volume(from: &Path, to: &Path) -> Result<bool> {
    use std::path::Component;
    let prefix = |p: &Path| match p.components().next() {
        Some(Component::Prefix(prefix)) => Some(prefix.as_os_str().to_ascii_lowercase()),
        _ => None,
    };
    Ok(prefix(from) == prefix(to))
}

/// Simulated crashes for the tests: an armed point panics, leaving the
/// journal and the files as a power cut would.
#[cfg(test)]
pub(crate) mod crash {
    use std::cell::Cell;
    thread_local! {
        static COUNTDOWN: Cell<Option<usize>> = const { Cell::new(None) };
        static AT_LABEL: Cell<Option<&'static str>> = const { Cell::new(None) };
        static FAIL_AT: Cell<Option<&'static str>> = const { Cell::new(None) };
    }
    /// Crash at the `n`-th point reached from now (0 = the next).
    pub fn arm(n: usize) {
        COUNTDOWN.set(Some(n));
    }
    /// Crash at the first point named `label`.
    pub fn arm_at(label: &'static str) {
        AT_LABEL.set(Some(label));
    }
    /// Whether the armed crash has not happened (and disarms it).
    pub fn disarm() -> bool {
        AT_LABEL.take().is_some() | COUNTDOWN.take().is_some()
    }
    /// Fail (an error, not a crash) at the first point named `label`.
    pub fn fail_at(label: &'static str) {
        FAIL_AT.set(Some(label));
    }
    /// An error where [`fail_at`] named this point.
    pub fn fail(label: &str) -> anyhow::Result<()> {
        if FAIL_AT.get() == Some(label) {
            FAIL_AT.set(None);
            anyhow::bail!("simulated failure at {label}");
        }
        Ok(())
    }
    pub fn point(label: &str) {
        if AT_LABEL.get() == Some(label) {
            AT_LABEL.set(None);
            panic!("simulated crash at {label}");
        }
        match COUNTDOWN.get() {
            Some(0) => {
                COUNTDOWN.set(None);
                panic!("simulated crash at {label}");
            }
            Some(n) => COUNTDOWN.set(Some(n - 1)),
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn move_checks_new_photo_and_sidecar_names_in_the_destination() {
        for (second, conflict) in [("a.dng", "A.dng"), ("a.nef", "A.xmp")] {
            let d = tempfile::tempdir().unwrap();
            let root = d.path().canonical().unwrap();
            let dest = root.join("out");
            fs::create_dir(&dest).unwrap();
            let mut steps = Vec::new();
            for (folder, names) in [("one", ["A.dng", "A.xmp"]), ("two", [second, "a.xmp"])] {
                let source = root.join(folder);
                fs::create_dir(&source).unwrap();
                for name in names {
                    let file = source.join(name);
                    fs::write(&file, name).unwrap();
                    steps.push(Step::moving(file, dest.join(name)).unwrap());
                }
            }
            let err = validate_with(&steps, |dir| {
                assert_eq!(dir, dest);
                Ok(true)
            })
            .unwrap_err()
            .to_string();
            assert!(err.contains(conflict) && err.contains("same name"), "{err}");
            validate_with(&steps, |_| Ok(false)).unwrap();

            // Also exercise the real probe, independently checking the
            // filesystem using a known entry in this very directory.
            let result = validate_move(&steps);
            assert_eq!(fs::read_dir(&dest).unwrap().count(), 0);
            fs::write(dest.join("A.xmp"), b"existing").unwrap();
            let insensitive = dest.join("a.xmp").exists();
            assert_eq!(result.is_err(), insensitive);
            let incoming = validate_move(&steps[2..]);
            if insensitive {
                assert!(incoming.unwrap_err().to_string().contains("already exists"));
            } else {
                incoming.unwrap();
            }
            assert_eq!(fs::read(dest.join("A.xmp")).unwrap(), b"existing");
            assert!(steps.iter().all(|s| s.from.exists()));
        }
    }

    #[test]
    fn trash_refuses_another_registered_hard_link_and_names_it() {
        let d = tempfile::tempdir().unwrap();
        let source = d.path().join("A.RAW");
        let other = d.path().join("B.RAW");
        fs::write(&source, b"photo").unwrap();
        #[cfg(windows)]
        assert_eq!(hard_link_count(&source).unwrap(), 1);
        fs::hard_link(&source, &other).unwrap();
        #[cfg(windows)]
        assert_eq!(hard_link_count(&source).unwrap(), 2);
        let error = refuse_shared_photos(
            std::slice::from_ref(&source),
            &[source.clone(), other.clone()],
        )
        .unwrap_err();
        assert!(error.to_string().contains("B.RAW"));
        assert_eq!(fs::read(&source).unwrap(), b"photo");
        assert_eq!(fs::read(&other).unwrap(), b"photo");
        refuse_shared_photos(std::slice::from_ref(&source), std::slice::from_ref(&source)).unwrap();
        // Both names selected: nothing stays, so nothing is refused (G40).
        let both = [source.clone(), other.clone()];
        refuse_shared_photos(&both, &both).unwrap();
        assert!(shared_photos(&both, &both).unwrap().is_empty());
        // A third name: the two selected ones name it as the one that stays.
        let third = d.path().join("C.RAW");
        fs::hard_link(&source, &third).unwrap();
        let all = [source.clone(), other.clone(), third.clone()];
        assert_eq!(
            shared_photos(&both, &all).unwrap(),
            [
                (source.clone(), third.clone()),
                (other.clone(), third.clone())
            ]
        );
        fs::remove_file(&third).unwrap();
        // Moving just one name keeps the other hard link and its bytes.
        let trash = d.path().join("Trash.RAW");
        rawtonic_fs::rename_no_clobber(&source, &trash).unwrap();
        assert!(!source.exists());
        assert_eq!(fs::read(&other).unwrap(), b"photo");
        assert_eq!(fs::read(&trash).unwrap(), b"photo");
    }

    #[test]
    fn copy_journal_records_keep_their_existing_object_shape() {
        let legacy = serde_json::json!({
            "kind": "otherVolume",
            "path": "destination.RAF",
            "copy": {"folder": true, "kept": true, "trashed": "saved-item"}
        });
        let target: Target = serde_json::from_value(legacy).unwrap();
        let Target::OtherVolume { copy, .. } = &target else {
            panic!("copy target");
        };
        assert!(copy.folder && copy.kept);
        assert_eq!(copy.trashed.as_deref(), Some("saved-item"));
        let saved = serde_json::to_value(target).unwrap();
        assert!(saved["copy"].is_object());
        assert_eq!(saved["copy"]["trashed"], "saved-item");
        // Journals from before copy progress was recorded omit this object.
        let target: Target = serde_json::from_value(serde_json::json!({
            "kind": "otherVolume", "path": "destination.RAF"
        }))
        .unwrap();
        let Target::OtherVolume { copy, .. } = target else {
            panic!("copy target");
        };
        assert_eq!(*copy, CopyState::default());
    }

    /// A volume without an exclusive rename (and, with `links: false`,
    /// without hard links): the rename takes the new name first.
    #[cfg(unix)]
    fn without_exclusive_rename(links: bool) {
        use rawtonic_fs::test_hooks as hook;
        hook::RENAME.set(Some(libc::ENOTSUP));
        hook::LINK.set((!links).then_some(libc::ENOTSUP));
    }

    #[cfg(unix)]
    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| !n.starts_with("journal.sqlite"))
            .collect();
        names.sort();
        names
    }

    /// A crash after a rename claimed its new name (a second link, or an
    /// empty placeholder) but before it renamed: recovery names exactly that
    /// claim and leaves it; the photo keeps its old name.
    #[cfg(unix)]
    #[test]
    fn a_crash_after_a_claim_is_named_by_recovery_and_kept() {
        for links in [true, false] {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path();
            let (a, b) = (root.join("DSC0001.ARW"), root.join("Shoot_0001.ARW"));
            fs::write(&a, "raw").unwrap();
            let journal = Journal::open(&root.join("journal.sqlite")).unwrap();
            without_exclusive_rename(links);
            crash::arm_at("claimed");
            let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                journal.execute(
                    "rename",
                    "Rename",
                    vec![Step::rename(&a, &b)],
                    &NoSystemTrash,
                )
            }));
            assert!(run.is_err() && !crash::disarm(), "crashed at the claim");
            assert!(b.exists(), "the claim is there after the crash");
            let journal = Journal::open(&root.join("journal.sqlite")).unwrap();
            journal.recover(&NoSystemTrash).unwrap();
            let recovered = journal.history(1).unwrap();
            assert_eq!(recovered[0].state, State::RolledBack);
            let note = recovered[0].note.clone().unwrap_or_default();
            let what = if links {
                "a second link"
            } else {
                "an empty placeholder"
            };
            assert!(
                note.contains(what) && note.contains("not removed"),
                "{note}"
            );
            assert_eq!(
                names(root),
                ["DSC0001.ARW", "Shoot_0001.ARW"],
                "links: {links}"
            );
            assert_eq!(fs::read(&a).unwrap(), b"raw");
        }
    }

    /// The same during an undo: recovery names the claim and leaves it; the
    /// photo stays under its renamed name, and the note says the move back
    /// could not finish (its name is taken), as for any occupied original.
    #[cfg(unix)]
    #[test]
    fn a_crash_after_an_undos_claim_is_named_by_recovery_and_kept() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let (a, b) = (root.join("DSC0001.ARW"), root.join("Shoot_0001.ARW"));
        fs::write(&a, "raw").unwrap();
        let journal = Journal::open(&root.join("journal.sqlite")).unwrap();
        let op = journal
            .execute(
                "rename",
                "Rename",
                vec![Step::rename(&a, &b)],
                &NoSystemTrash,
            )
            .unwrap();
        without_exclusive_rename(false);
        crash::arm_at("claimed");
        let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            journal.undo(&op.id, &NoSystemTrash)
        }));
        assert!(run.is_err() && !crash::disarm(), "crashed at the claim");
        let journal = Journal::open(&root.join("journal.sqlite")).unwrap();
        journal.recover(&NoSystemTrash).unwrap();
        let recovered = journal.history(1).unwrap();
        let note = recovered[0].note.clone().unwrap_or_default();
        assert!(note.contains("an empty placeholder file"), "{note}");
        assert!(
            note.contains("Cannot move"),
            "the undo could not finish: {note}"
        );
        assert_eq!(names(root), ["DSC0001.ARW", "Shoot_0001.ARW"]);
        assert_eq!(fs::read(&b).unwrap(), b"raw");
        assert_eq!(fs::read(&a).unwrap(), b"");
    }

    fn journal_with(root: &Path, state: State, steps: Vec<Step>) -> (Journal, String) {
        let journal = Journal::open(&root.join("journal.sqlite")).unwrap();
        let payload = Payload {
            steps,
            ..Payload::default()
        };
        let id = "interrupted".to_string();
        journal
            .conn
            .execute(
                "INSERT INTO operations(id,kind,label,state,payload) VALUES(?,?,?,?,?)",
                params![
                    id,
                    "move",
                    "Move",
                    state.as_str(),
                    serde_json::to_string(&payload).unwrap()
                ],
            )
            .unwrap();
        (journal, id)
    }

    #[test]
    fn failed_undo_reports_a_step_that_could_not_be_reapplied() {
        struct OccupyAfterReverse(PathBuf);
        impl CopyObserver for OccupyAfterReverse {
            fn cancelled(&self) -> bool {
                if !self.0.join("b").exists() {
                    return false;
                }
                fs::write(self.0.join("moved-b"), b"unrelated").unwrap();
                true
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let journal = Journal::open(&root.join("journal.sqlite")).unwrap();
        let steps = ["a", "b"]
            .into_iter()
            .map(|name| {
                fs::write(root.join(name), name).unwrap();
                Step::rename(root.join(name), root.join(format!("moved-{name}")))
            })
            .collect();
        let op = journal
            .execute("move", "Move", steps, &NoSystemTrash)
            .unwrap();
        let error = journal
            .undo_with(&op.id, &NoSystemTrash, &OccupyAfterReverse(root.to_owned()))
            .unwrap_err();
        assert_eq!(fs::read(root.join("b")).unwrap(), b"b");
        assert_eq!(fs::read(root.join("moved-b")).unwrap(), b"unrelated");
        assert_eq!(fs::read(root.join("moved-a")).unwrap(), b"a");
        let message = format!("{error:#}");
        assert!(!message.contains("Nothing was undone"), "{message}");
        assert!(message.contains("moved-b"), "{message}");
    }

    #[test]
    fn recovery_rolls_back_an_operation_a_crash_interrupted() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonical().unwrap();
        for name in ["a", "b"] {
            fs::write(root.join(name), name).unwrap();
        }
        fs::create_dir(root.join("sub")).unwrap();
        let (journal, id) = journal_with(
            &root,
            State::Applying,
            vec![
                Step::rename(root.join("a"), root.join("sub/a")),
                Step::rename(root.join("b"), root.join("sub/b")),
            ],
        );
        // The crash came after the first step.
        fs::rename(root.join("a"), root.join("sub/a")).unwrap();
        let pending = journal.recover(&NoSystemTrash).unwrap();
        assert!(pending.is_empty(), "rolled back ops need no sync");
        assert_eq!(fs::read_to_string(root.join("a")).unwrap(), "a");
        assert_eq!(fs::read_to_string(root.join("b")).unwrap(), "b");
        let op = journal.operation(&id).unwrap();
        assert_eq!(op.state, State::RolledBack);
        assert!(op.synced);
    }

    #[test]
    fn recovery_restores_both_packets_in_an_ordered_rename() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonical().unwrap();
        let raw = root.join("source.xmp");
        let stem = root.join("A.xmp");
        let full = root.join("A.JPG.xmp");
        fs::write(&raw, "raw").unwrap();
        fs::write(&stem, "jpeg").unwrap();
        let (journal, id) = journal_with(
            &root,
            State::Applying,
            vec![Step::rename(&stem, &full), Step::rename(&raw, &stem)],
        );
        // The process was interrupted just after the second rename.
        rawtonic_fs::rename_no_clobber(&stem, &full).unwrap();
        rawtonic_fs::rename_no_clobber(&raw, &stem).unwrap();
        assert!(journal.recover(&NoSystemTrash).unwrap().is_empty());
        assert_eq!(journal.operation(&id).unwrap().state, State::RolledBack);
        assert_eq!(fs::read_to_string(&raw).unwrap(), "raw");
        assert_eq!(fs::read_to_string(&stem).unwrap(), "jpeg");
        assert!(!full.exists());
    }

    #[test]
    fn recovery_finishes_an_interrupted_undo_and_asks_for_a_sync() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonical().unwrap();
        fs::create_dir(root.join("sub")).unwrap();
        // Undo had moved "b" back (it runs in reverse) but not "a".
        fs::write(root.join("sub/a"), "a").unwrap();
        fs::write(root.join("b"), "b").unwrap();
        let (journal, id) = journal_with(
            &root,
            State::Undoing,
            vec![
                Step::rename(root.join("a"), root.join("sub/a")),
                Step::rename(root.join("b"), root.join("sub/b")),
            ],
        );
        let pending = journal.recover(&NoSystemTrash).unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].id, id);
        assert_eq!(pending[0].state, State::Undone);
        assert!(root.join("a").is_file() && root.join("b").is_file());
    }

    #[test]
    fn receipt_recovery_does_not_certify_an_unrelated_existing_original() {
        struct RefuseRestore;
        impl SystemTrash for RefuseRestore {
            fn trash(&self, _: &Path) -> Result<String> {
                unreachable!()
            }
            fn restore(&self, _: &str, _: &Path) -> Result<()> {
                bail!("occupied by another entry")
            }
            fn restore_for_recovery(&self, item: &str, original: &Path) -> Result<()> {
                self.restore(item, original)
            }
            fn contains(&self, _: &str) -> bool {
                true
            }
        }
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("photo.raw");
        fs::write(&source, b"unrelated original").unwrap();
        let mut step = Step::system_trash(source.clone());
        step.to = Target::SystemTrash {
            item: Some("recoverable receipt".into()),
        };
        let (journal, id) = journal_with(temp.path(), State::Undoing, vec![step]);
        let later_source = temp.path().join("later.raw");
        let later_destination = temp.path().join("renamed.raw");
        fs::write(&later_source, b"later operation").unwrap();
        let later = journal
            .execute(
                "rename",
                "Later operation",
                vec![Step::rename(&later_source, &later_destination)],
                &NoSystemTrash,
            )
            .unwrap();
        journal
            .conn
            .execute(
                "UPDATE operations SET state='applying' WHERE id=?",
                [&later.id],
            )
            .unwrap();
        let pending_source = temp.path().join("pending.raw");
        fs::write(&pending_source, b"awaiting catalog sync").unwrap();
        let pending = journal
            .execute(
                "rename",
                "Pending sync",
                vec![Step::rename(
                    &pending_source,
                    temp.path().join("pending-renamed.raw"),
                )],
                &NoSystemTrash,
            )
            .unwrap();
        let mut report = Vec::new();
        let recovered = journal
            .recover_reporting(&RefuseRestore, &mut report)
            .unwrap();
        // The receipt that could not be put back and the later operation.
        assert_eq!(report.len(), 2);
        // Tried again at the next start, but not reported again.
        report.clear();
        journal
            .recover_reporting(&RefuseRestore, &mut report)
            .unwrap();
        assert!(report.is_empty(), "{report:?}");
        assert_eq!(recovered.len(), 1);
        assert_eq!(recovered[0].id, pending.id);
        assert_eq!(
            journal.operation(&later.id).unwrap().state,
            State::RolledBack
        );
        assert_eq!(fs::read(&later_source).unwrap(), b"later operation");
        assert!(!later_destination.exists());
        assert_eq!(journal.operation(&id).unwrap().state, State::Undoing);
        assert!(
            journal
                .operation(&id)
                .unwrap()
                .note
                .unwrap()
                .contains("occupied by another entry")
        );
        assert_eq!(fs::read(source).unwrap(), b"unrelated original");
    }

    #[test]
    fn recovery_reports_an_unrecorded_trash_step() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonical().unwrap();
        // The file went to the system Trash, the crash came before its item
        // was journaled.
        let (journal, id) = journal_with(
            &root,
            State::Applying,
            vec![Step::system_trash(root.join("gone.RAF"))],
        );
        journal.recover(&NoSystemTrash).unwrap();
        let op = journal.operation(&id).unwrap();
        assert_eq!(op.state, State::RolledBack);
        assert!(op.note.unwrap().contains("put it back from there"));
    }

    /// A crash during a redo: the steps it applied go back, the operation
    /// is undone again (and still redoable), the records need no sync.
    #[test]
    fn recovery_puts_an_interrupted_redo_back_to_undone() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonical().unwrap();
        for name in ["a", "b"] {
            fs::write(root.join(name), name).unwrap();
        }
        let journal = Journal::open(&root.join("journal.sqlite")).unwrap();
        let steps = vec![
            Step::rename(root.join("a"), root.join("sub/a")),
            Step::rename(root.join("b"), root.join("sub/b")),
        ];
        let op = journal
            .execute("move", "Move", steps, &NoSystemTrash)
            .unwrap();
        journal.undo(&op.id, &NoSystemTrash).unwrap();
        journal.mark_synced(&op.id).unwrap();
        // The redo journaled its plan, made the folder, moved "a", then
        // the power went.
        let mut payload = journal.payload(&op.id).unwrap();
        payload.created_dirs = create_target_parents(&payload.steps).unwrap();
        journal
            .store_keeping_sync(&op.id, State::Redoing, &payload)
            .unwrap();
        fs::rename(root.join("a"), root.join("sub/a")).unwrap();
        drop(journal);

        let journal = Journal::open(&root.join("journal.sqlite")).unwrap();
        let pending = journal.recover(&NoSystemTrash).unwrap();
        assert!(pending.is_empty(), "records already follow undone");
        assert_eq!(fs::read_to_string(root.join("a")).unwrap(), "a");
        assert_eq!(fs::read_to_string(root.join("b")).unwrap(), "b");
        assert!(!root.join("sub").exists());
        let now = journal.operation(&op.id).unwrap();
        assert_eq!(now.state, State::Undone);
        assert_eq!(journal.last_redoable().unwrap().unwrap().id, op.id);
        // And it can be redone after all.
        journal.redo(&op.id, &NoSystemTrash).unwrap();
        assert!(root.join("sub/a").is_file() && root.join("sub/b").is_file());
    }

    /// A crash while the entries are being set aside: they go back, nothing
    /// is deleted, Undo of earlier operations stays.
    #[test]
    fn recovery_puts_back_an_interrupted_purge_before_its_commit() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonical().unwrap();
        let trash = root.join("Trash");
        fs::create_dir_all(trash.join("Capture")).unwrap();
        fs::write(trash.join("Capture/A.RAF"), "a").unwrap();
        fs::write(trash.join("B.RAF"), "b").unwrap();
        fs::write(root.join("x"), "x").unwrap();
        let journal = Journal::open(&root.join("journal.sqlite")).unwrap();
        let earlier = journal
            .execute(
                "rename",
                "x→y",
                vec![Step::rename(root.join("x"), root.join("y"))],
                &NoSystemTrash,
            )
            .unwrap();
        let plan = plan_purge(&trash).unwrap();
        let staging = trash.join(format!("{PURGE_STAGING_PREFIX}crash"));
        let steps: Vec<Step> = plan
            .entries
            .iter()
            .map(|e| Step::rename(e, staging.join(e.file_name().unwrap())))
            .collect();
        let payload = Payload {
            created_dirs: create_target_parents(&steps).unwrap(),
            steps,
            purge_folder: Some(trash.clone()),
            removed: plan.files.clone(),
            ..Payload::default()
        };
        journal
            .insert(
                "crash",
                "emptyTrash",
                "Empty Trash",
                State::Purging,
                &payload,
            )
            .unwrap();
        fs::rename(trash.join("B.RAF"), staging.join("B.RAF")).unwrap();

        let pending = journal.recover(&NoSystemTrash).unwrap();
        assert!(
            pending.iter().all(|op| op.id != "crash"),
            "nothing to forget"
        );
        assert_eq!(fs::read_to_string(trash.join("B.RAF")).unwrap(), "b");
        assert!(trash.join("Capture/A.RAF").is_file());
        assert!(!staging.exists());
        assert_eq!(journal.operation("crash").unwrap().state, State::RolledBack);
        assert_eq!(journal.last_undoable().unwrap().unwrap().id, earlier.id);
    }

    /// A crash after the commit, with some entries deleted: recovery
    /// deletes the rest and hands the purge to the caller to forget its
    /// records; Undo before it is over.
    #[test]
    fn recovery_finishes_a_committed_purge_a_crash_cut_short() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonical().unwrap();
        let trash = root.join("Trash");
        fs::create_dir_all(trash.join("Capture")).unwrap();
        fs::write(trash.join("Capture/A.RAF"), "a").unwrap();
        fs::write(trash.join("B.RAF"), "b").unwrap();
        fs::write(root.join("keep.RAF"), "keep").unwrap();
        let journal = Journal::open(&root.join("journal.sqlite")).unwrap();
        let plan = plan_purge(&trash).unwrap();
        let staging = trash.join(format!("{PURGE_STAGING_PREFIX}crash"));
        let steps: Vec<Step> = plan
            .entries
            .iter()
            .map(|e| Step::rename(e, staging.join(e.file_name().unwrap())))
            .collect();
        let created_dirs = create_target_parents(&steps).unwrap();
        for step in &steps {
            let Target::Path { path } = &step.to else {
                unreachable!()
            };
            fs::rename(&step.from, path).unwrap();
        }
        let payload = Payload {
            steps,
            created_dirs,
            purge_folder: Some(trash.clone()),
            removed: plan.files.clone(),
            ..Payload::default()
        };
        journal
            .insert(
                "crash",
                "emptyTrash",
                "Empty Trash",
                State::PurgeCommitted,
                &payload,
            )
            .unwrap();
        // One entry was deleted before the crash.
        fs::remove_file(staging.join("B.RAF")).unwrap();

        let pending = journal.recover(&NoSystemTrash).unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].state, State::Purged);
        assert_eq!(pending[0].removed, plan.files);
        assert!(!staging.exists());
        assert!(trash.is_dir());
        assert_eq!(fs::read_dir(&trash).unwrap().count(), 0);
        assert_eq!(fs::read_to_string(root.join("keep.RAF")).unwrap(), "keep");
        // Recovering again is harmless.
        journal.recover(&NoSystemTrash).unwrap();
        assert_eq!(journal.operation("crash").unwrap().state, State::Purged);
    }

    /// A journal whose purge row names paths outside its folder (damaged
    /// or edited) deletes nothing.
    #[test]
    fn a_committed_purge_never_deletes_outside_its_folder() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonical().unwrap();
        let trash = root.join("Trash");
        fs::create_dir_all(&trash).unwrap();
        fs::write(root.join("A.RAF"), "original").unwrap();
        let journal = Journal::open(&root.join("journal.sqlite")).unwrap();
        for target in [
            root.join("A.RAF"),
            trash.join("not-staging/A.RAF"),
            trash.join(format!("{PURGE_STAGING_PREFIX}x/../../A.RAF")),
        ] {
            let payload = Payload {
                steps: vec![Step::rename(trash.join("A.RAF"), &target)],
                purge_folder: Some(trash.clone()),
                ..Payload::default()
            };
            let id = uuid::Uuid::new_v4().to_string();
            journal
                .insert(&id, "emptyTrash", "Empty", State::PurgeCommitted, &payload)
                .unwrap();
            journal.recover(&NoSystemTrash).unwrap();
            let op = journal.operation(&id).unwrap();
            assert_eq!(op.state, State::PurgeCommitted, "{target:?}");
            assert!(op.note.unwrap().contains("not deleted"));
        }
        assert_eq!(fs::read_to_string(root.join("A.RAF")).unwrap(), "original");
    }

    /// A version 1 journal gains the redo stack; its undone operations are
    /// not redoable (nothing offered them).
    #[test]
    fn a_version_1_journal_is_upgraded() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("journal.sqlite");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE operations(
                   seq INTEGER PRIMARY KEY AUTOINCREMENT, id TEXT NOT NULL UNIQUE,
                   kind TEXT NOT NULL, label TEXT NOT NULL, state TEXT NOT NULL,
                   synced INTEGER NOT NULL DEFAULT 0, payload TEXT NOT NULL,
                   created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP);
                 INSERT INTO operations(id,kind,label,state,synced,payload)
                   VALUES('old','rename','Rename','undone',1,'{\"steps\":[]}');
                 PRAGMA user_version=1;",
            )
            .unwrap();
        }
        let journal = Journal::open(&path).unwrap();
        let version: u32 = journal
            .conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, 2);
        // Upgraded, it has a new journal's schema (but for its layout).
        let schema = |conn: &Connection| -> Vec<String> {
            conn.prepare("SELECT ifnull(sql, name) FROM sqlite_schema ORDER BY name")
                .unwrap()
                .query_map([], |r| r.get::<_, String>(0))
                .unwrap()
                .map(|sql| {
                    sql.unwrap()
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .collect()
        };
        let new = Journal::open(&dir.path().join("new.sqlite")).unwrap();
        assert_eq!(schema(&journal.conn), schema(&new.conn));
        assert_eq!(journal.operation("old").unwrap().state, State::Undone);
        assert!(journal.last_redoable().unwrap().is_none());
        drop(journal);
        Journal::open(&path).unwrap();
    }
}
