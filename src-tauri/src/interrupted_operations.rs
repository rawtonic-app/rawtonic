// SPDX-License-Identifier: AGPL-3.0-or-later
//! What the start says about file operations that were broken off (quit
//! anyway, crash, power cut): one [`Notice`] each, handed to the frontend
//! once. The journal's operations are described by what
//! [`Journal::recover`](rawtonic_fileops::Journal) did with them. Paste
//! Copies is not journaled: it keeps a small record of itself while it runs
//! ([`CopyRecord`]), and one left at the start is a broken-off paste.
//!
//! Nothing here moves or deletes a photo. The only file removed is a broken
//! off paste's own temporary file, by the exact path it recorded: never by
//! searching a folder, where it could be another computer's running copy.
use rawtonic_fileops::{Recovered, State, Step, Target};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use crate::formats::is_supported_image_file;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum What {
    Move,
    MoveFolder,
    MoveFiles,
    Rename,
    Trash,
    EmptyTrash,
    Undo,
    Redo,
    Copy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Outcome {
    /// Everything is where it was before the operation (or its undo, redo).
    Restored,
    /// Empty Trash, one entry per operation: this one (`name`) is still in
    /// the library's Trash, earlier ones are gone.
    StillInTrash,
    /// Move contents, one part per operation: this part is where it was,
    /// earlier parts stay moved.
    PartRestored,
    /// The undo was completed.
    Undone,
    /// The photos are at the new place; some originals may have stayed.
    Moved,
    /// A paste: `done` of `count` photos were copied.
    Copied,
    Deleted,
    NothingDeleted,
    /// Not everything could be put back (`detail` says what).
    Problems,
}

/// One broken-off operation, for the frontend to put into words.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Notice {
    what: What,
    outcome: Outcome,
    /// Photos the operation was about.
    count: usize,
    /// Photos a paste copied.
    done: usize,
    /// Not all the files that go with the last of them were copied.
    incomplete: bool,
    /// Photos and folders of a finished move that are not found where it
    /// put them.
    missing: usize,
    /// The moved folder, or the folder moved or copied into.
    name: Option<String>,
    /// Where the photos are now (with `Problems`: where to look).
    folder: Option<String>,
    /// Originals (after an undo: copies) that also stayed, photos and other
    /// files, and the folder that holds them.
    left_photos: usize,
    left_files: usize,
    left_folder: Option<String>,
    /// Something in `folder` and in `left_folder` to reveal in the file
    /// manager (which opens the folder holding it).
    show: Option<String>,
    left_show: Option<String>,
    detail: Option<String>,
}

impl Notice {
    fn new(what: What, outcome: Outcome) -> Self {
        Self {
            what,
            outcome,
            count: 0,
            done: 0,
            incomplete: false,
            missing: 0,
            name: None,
            folder: None,
            left_photos: 0,
            left_files: 0,
            left_folder: None,
            show: None,
            left_show: None,
            detail: None,
        }
    }
}

static RECOVERED: Mutex<Vec<Notice>> = Mutex::new(Vec::new());
/// The paste records found at the start.
static BROKEN_COPIES: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// Keeps what recovery did until the frontend asks.
pub(crate) fn recovered(operations: &[Recovered]) {
    RECOVERED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .extend(operations.iter().map(notice));
}

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn name_of(path: &Path) -> String {
    text(Path::new(path.file_name().unwrap_or(path.as_os_str())))
}

/// The folder all `paths` are in or below.
fn common_folder<'a>(paths: impl IntoIterator<Item = &'a Path>) -> Option<PathBuf> {
    let mut common: Option<PathBuf> = None;
    for folder in paths.into_iter().filter_map(Path::parent) {
        common = Some(match common {
            None => folder.to_path_buf(),
            Some(common) => common
                .components()
                .zip(folder.components())
                .take_while(|(a, b)| a == b)
                .map(|(a, _)| a)
                .collect(),
        });
    }
    common.filter(|folder| !folder.as_os_str().is_empty())
}

/// One of `paths` that is there, directly in `folder` if there is one: what
/// the file manager reveals to show that folder.
fn inside<'a>(
    folder: Option<&str>,
    paths: impl Iterator<Item = &'a Path> + Clone,
) -> Option<String> {
    let folder = Path::new(folder?);
    let there = |path: &&Path| fs::symlink_metadata(path).is_ok();
    paths
        .clone()
        .filter(|path| path.parent() == Some(folder))
        .find(there)
        .or_else(|| paths.filter(|path| path.starts_with(folder)).find(there))
        .map(text)
}

/// Whether a step moves a folder (at whichever end it is now).
fn moves_folder(step: &Step) -> bool {
    matches!(&step.to, Target::OtherVolume { copy, .. } if copy.folder)
        || step.from.is_dir()
        || step.target().is_some_and(Path::is_dir)
}

fn notice(recovered: &Recovered) -> Notice {
    let op = &recovered.operation;
    let steps = &op.steps;
    let folders = steps.iter().any(moves_folder);
    // Operations that are one of several of one user action.
    let trash_entry = op.label.strip_prefix("Empty Trash: ");
    let contents_part = op.kind == "move" && op.label.starts_with("Move contents to ");
    let photos = steps
        .iter()
        .filter(|s| is_supported_image_file(&s.from) && !moves_folder(s))
        .count();
    // Undo and redo are named for what they are, whatever they reverse.
    let what = match recovered.before {
        State::Undoing | State::UndoFinishing => What::Undo,
        State::Redoing => What::Redo,
        _ => match op.kind.as_str() {
            "moveFolder" | "moveSession" => What::MoveFolder,
            "move" if folders || photos == 0 || contents_part => What::MoveFiles,
            "move" => What::Move,
            "rename" | "renameFolder" => What::Rename,
            "emptyTrash" => What::EmptyTrash,
            "trash" if trash_entry.is_some() => What::EmptyTrash,
            _ => What::Trash,
        },
    };
    // Recovery writes these two notes only for what it could not do.
    let problem = op.note.as_deref().filter(|note| {
        note.starts_with("Recovery: ") || note.starts_with("Not everything could be")
    });
    let outcome = match (recovered.before, op.state) {
        _ if problem.is_some() => Outcome::Problems,
        (State::Finishing | State::UndoFinishing, _) => Outcome::Moved,
        (State::Undoing, State::Undone) => Outcome::Undone,
        (State::PurgeCommitted, _) => Outcome::Deleted,
        (State::Purging, _) => Outcome::NothingDeleted,
        _ if trash_entry.is_some() => Outcome::StillInTrash,
        _ if contents_part => Outcome::PartRestored,
        _ => Outcome::Restored,
    };
    let mut notice = Notice::new(what, outcome);
    notice.count = photos;
    let target = steps.iter().find_map(Step::target);
    if let Some(target) = target {
        notice.name = target.parent().map(name_of);
    }
    match what {
        What::MoveFolder => {
            notice.name = steps.first().map(|s| name_of(&s.from));
            notice.folder = target.and_then(Path::parent).map(text);
        }
        _ => {
            notice.folder = common_folder(steps.iter().map(|s| s.from.as_path())).map(|f| text(&f))
        }
    }
    notice.show = inside(
        notice.folder.as_deref(),
        steps
            .iter()
            .flat_map(|s| [Some(s.from.as_path()), s.target()])
            .flatten(),
    );
    if outcome == Outcome::StillInTrash {
        notice.name = trash_entry.map(str::to_string);
    }
    match outcome {
        Outcome::Problems => notice.detail = problem.map(str::to_string),
        Outcome::Moved => {
            let back = recovered.before == State::UndoFinishing;
            let now = |s: &Step| {
                if back {
                    Some(s.from.clone())
                } else {
                    s.target().map(Path::to_path_buf)
                }
            };
            let there: Vec<PathBuf> = steps.iter().filter_map(now).collect();
            notice.folder = common_folder(there.iter().map(PathBuf::as_path)).map(|f| text(&f));
            notice.missing = steps
                .iter()
                .filter(|s| moves_folder(s) || is_supported_image_file(&s.from))
                .filter_map(now)
                .filter(|path| fs::symlink_metadata(path).is_err())
                .count();
            notice.show = inside(notice.folder.as_deref(), there.iter().map(PathBuf::as_path));
            let mut left = Vec::new();
            for step in steps {
                let Target::OtherVolume { path, copy } = &step.to else {
                    continue;
                };
                let old = if back { path } else { &step.from };
                // After an undo `kept` is cleared for what is gone.
                if !copy.kept || fs::symlink_metadata(old).is_err() {
                    continue;
                }
                if is_supported_image_file(old) && !copy.folder {
                    notice.left_photos += 1;
                } else {
                    notice.left_files += 1;
                }
                left.push(old.as_path());
            }
            notice.left_folder = common_folder(left.iter().copied()).map(|f| text(&f));
            notice.left_show = inside(notice.left_folder.as_deref(), left.iter().copied());
        }
        _ => {}
    }
    notice
}

/// A running paste's record of itself.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Pasting {
    /// Existing partners whose XMP must move aside before publication.
    #[serde(default)]
    partner_renames: Vec<(PathBuf, PathBuf)>,
    folder: PathBuf,
    /// Photos to copy, and those whose own file is copied.
    count: usize,
    done: usize,
    /// The files that go with the last of them are not all copied yet.
    incomplete: bool,
    /// The first file copied.
    first: Option<PathBuf>,
    /// The file being copied: its source, its target, its temporary file, whether it is
    /// a photo's own file, and whether it is the last one of its photo.
    source: Option<PathBuf>,
    target: Option<PathBuf>,
    temp: Option<PathBuf>,
    photo: bool,
    last: bool,
}

/// Records a paste in `records` while it runs; dropping it (the paste ended,
/// well or not) removes the record. A record that cannot be written is
/// logged and the paste goes on.
pub(crate) struct CopyRecord {
    file: Option<PathBuf>,
    pasting: Pasting,
}

impl CopyRecord {
    pub(crate) fn new(records: Option<&Path>, folder: &Path, count: usize) -> Self {
        Self {
            file: records.map(|dir| dir.join(format!("{}.json", uuid::Uuid::new_v4()))),
            pasting: Pasting {
                folder: folder.to_path_buf(),
                count,
                ..Pasting::default()
            },
        }
    }

    fn save(&self) -> anyhow::Result<()> {
        if let Some(file) = &self.file {
            if let Some(parent) = file.parent() {
                fs::create_dir_all(parent)?;
            }
            rawtonic_fs::atomic_write(file, serde_json::to_vec(&self.pasting)?)?;
        }
        Ok(())
    }

    pub(crate) fn renaming(&mut self, from: &Path, to: &Path) -> Result<(), String> {
        self.pasting
            .partner_renames
            .push((from.to_owned(), to.to_owned()));
        self.save()
            .map_err(|e| format!("Cannot record the partner XMP rename: {e:#}"))
    }

    pub(crate) fn keep(&mut self) {
        self.file = None;
    }

    /// `temp` was created to become `target`, a copy of `source`.
    pub(crate) fn copying(
        &mut self,
        source: &Path,
        target: &Path,
        temp: &Path,
        photo: bool,
        last: bool,
    ) {
        self.pasting.source = Some(source.to_path_buf());
        self.pasting.target = Some(target.to_path_buf());
        self.pasting.temp = Some(temp.to_path_buf());
        self.pasting.photo = photo;
        self.pasting.last = last;
        if let Err(e) = self.save() {
            log::warn!("Cannot record the running copy: {e:#}");
        }
    }

    /// The file [`Self::copying`] named is in place.
    pub(crate) fn copied(&mut self) {
        self.pasting.done += usize::from(self.pasting.photo);
        self.pasting.incomplete = !self.pasting.last;
        let target = self.pasting.target.take();
        self.pasting.first = self.pasting.first.take().or(target);
    }
}

impl Drop for CopyRecord {
    fn drop(&mut self) {
        if let Some(file) = &self.file {
            let _ = fs::remove_file(file);
        }
    }
}

/// The records in `records` (at the start, no paste runs yet).
fn records_in(records: &Path) -> Vec<PathBuf> {
    fs::read_dir(records)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|e| e == "json"))
        .collect()
}

/// Whether two plain files are there and hold the same bytes.
fn same_bytes(a: &Path, b: &Path) -> bool {
    let hash = |path: &Path| {
        fs::symlink_metadata(path).ok().filter(|m| m.is_file())?;
        rawtonic_fs::sha256_hex_read(&mut fs::File::open(path).ok()?).ok()
    };
    hash(a).is_some_and(|hashed| hash(b) == Some(hashed))
}

/// Reads and removes a broken-off paste's record, removes the temporary file
/// it names (that very path, a plain file of ours) and describes the paste.
fn broken_copy(record: &Path) -> Option<Notice> {
    let pasting: Option<Pasting> = fs::read(record)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok());
    if let Err(e) = fs::remove_file(record) {
        log::warn!("Cannot remove {}: {e}", record.display());
    }
    let pasting = pasting?;
    for (from, to) in &pasting.partner_renames {
        log::warn!(
            "Interrupted copy planned XMP rename {} to {}",
            from.display(),
            to.display()
        );
    }
    // The last file got its name and then the app ended: only what holds the
    // source's very bytes counts, not whatever is under that name now.
    let published = pasting
        .source
        .as_deref()
        .zip(pasting.target.as_deref())
        .is_some_and(|(source, target)| same_bytes(source, target));
    if let Some(temp) = &pasting.temp
        && temp
            .file_name()
            .is_some_and(rawtonic_fs::temp::is_temp_name)
        && fs::symlink_metadata(temp).is_ok_and(|m| m.is_file())
        && let Err(e) = fs::remove_file(temp)
    {
        log::warn!("Cannot remove {}: {e}", temp.display());
    }
    let mut notice = Notice::new(What::Copy, Outcome::Copied);
    notice.count = pasting.count;
    notice.done = (pasting.done + usize::from(published && pasting.photo)).min(pasting.count);
    notice.incomplete = if published {
        !pasting.last
    } else {
        pasting.incomplete
    };
    notice.show = pasting
        .first
        .iter()
        .chain(pasting.target.iter().filter(|_| published))
        .find(|path| fs::symlink_metadata(path).is_ok())
        .map(|path| text(path));
    notice.name = Some(name_of(&pasting.folder));
    notice.folder = Some(text(&pasting.folder));
    Some(notice)
}

/// Where the paste records are.
pub(crate) fn records_dir(app: &tauri::AppHandle) -> Option<PathBuf> {
    use tauri::Manager;
    app.path()
        .app_data_dir()
        .ok()
        .map(|dir| dir.join("running-copies"))
}

/// Notes the pastes the last run broke off. Call at start-up, before the
/// frontend can paste.
pub(crate) fn start_up(app: &tauri::AppHandle) {
    let Some(dir) = records_dir(app) else {
        return;
    };
    BROKEN_COPIES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .extend(records_in(&dir));
}

/// The operations the last run broke off; each is returned once.
#[tauri::command]
pub(crate) async fn take_interrupted_operations() -> Result<Vec<Notice>, String> {
    crate::file_management::blocking(|| {
        let mut notices =
            std::mem::take(&mut *RECOVERED.lock().unwrap_or_else(PoisonError::into_inner));
        let records =
            std::mem::take(&mut *BROKEN_COPIES.lock().unwrap_or_else(PoisonError::into_inner));
        notices.extend(records.iter().filter_map(|record| broken_copy(record)));
        notices
    })
    .await
}

#[cfg(test)]
#[path = "interrupted_operations_tests.rs"]
mod tests;
