//! Export, import backup and XMP onto a real network share from a Mac. An
//! SMB share refuses `F_FULLFSYNC` (what `File::sync_all` is there) with
//! ENOTSUP, for a folder even where it takes it for a file, and has neither
//! an exclusive rename nor hard links. Also: a connection that drops during
//! an export keeps no part of a file under its final name, and the export
//! queue names the photos and completes the set after. Opt-in, as it needs
//! an empty folder on a mounted share (mounted `soft`, as the Finder does):
//!
//! RAWTONIC_SHARE_DIR=/path/on/the/share RAWTONIC_SHARE_RAW=/path/photo.NEF \
//!   cargo test -p rawtonic-cli --test share -- --ignored --test-threads 1
//!
//! The test of a dropped connection also needs RAWTONIC_SHARE_CUT and
//! RAWTONIC_SHARE_BACK, shell commands that drop the connection and bring
//! it back (e.g. of an SSH tunnel to the server).
#![cfg(target_os = "macos")]

mod common;

use common::{absent_or_whole, find, leftovers, rawtonic, said, succeeds};
use rawtonic_export::queue::{ExportQueue, ItemState, Job, JobState, RunEnd, run_start};
use std::fs::{self, File};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

fn variable(name: &str) -> PathBuf {
    PathBuf::from(std::env::var_os(name).unwrap_or_else(|| panic!("{name} is not set")))
}

/// A new folder of this test on the share, removed when dropped.
struct ShareFolder(tempfile::TempDir);

impl ShareFolder {
    fn new() -> Self {
        let dir = tempfile::Builder::new()
            .prefix("rawtonic-test-")
            .tempdir_in(variable("RAWTONIC_SHARE_DIR"))
            .unwrap();
        // Else the tests here test nothing.
        let folder = File::open(dir.path()).unwrap();
        // SAFETY: `folder` keeps the descriptor open; the call takes no
        // pointer.
        let flushed = unsafe { libc::fcntl(folder.as_raw_fd(), libc::F_FULLFSYNC) };
        assert_eq!(
            (flushed, std::io::Error::last_os_error().raw_os_error()),
            (-1, Some(libc::ENOTSUP)),
            "RAWTONIC_SHARE_DIR is not on a share that refuses F_FULLFSYNC"
        );
        Self(dir)
    }

    fn path(&self) -> &Path {
        self.0.path()
    }
}

#[test]
#[ignore = "needs a network share: RAWTONIC_SHARE_DIR, RAWTONIC_SHARE_RAW"]
fn an_export_is_written_to_a_share_and_replaced_there() {
    let raw = variable("RAWTONIC_SHARE_RAW");
    let work = tempfile::tempdir().unwrap();
    let share = ShareFolder::new();
    let export = |to: &Path, more: &[&Path]| {
        let args = [Path::new("export"), &raw, Path::new("--output"), to];
        rawtonic(&[&args, more].concat())
    };
    let local = |name: &str, more: &[&Path]| {
        let path = work.path().join(name);
        assert!(export(&path, more).status.success());
        fs::read(path).unwrap()
    };

    let output = share.path().join("photo.jpg");
    let records = work.path().join("records.sqlite");
    let replacing = |quality: &'static str| {
        [
            Path::new("--on-conflict"),
            Path::new("replace-if-changed"),
            Path::new("--export-records"),
            records.as_path(),
            Path::new("--quality"),
            Path::new(quality),
        ]
    };
    let written = export(&output, &replacing("90"));
    assert!(written.status.success(), "{}", said(&written));
    let first = local("90.jpg", &[Path::new("--quality"), Path::new("90")]);
    assert!(fs::read(&output).unwrap() == first);

    // Its own previous export is replaced, by the changed one.
    let again = export(&output, &replacing("50"));
    assert!(again.status.success(), "{}", said(&again));
    let second = local("50.jpg", &[Path::new("--quality"), Path::new("50")]);
    assert!(first != second);
    assert!(fs::read(&output).unwrap() == second);

    // Another file is refused, not replaced.
    let clash = share.path().join("taken.jpg");
    fs::write(&clash, b"the user's").unwrap();
    assert!(!export(&clash, &[]).status.success());
    assert_eq!(fs::read(&clash).unwrap(), b"the user's");
    assert_eq!(leftovers(share.path()), Vec::<PathBuf>::new());
    // Without the "._" files macOS keeps attributes in on a plain share.
    let mut names: Vec<_> = fs::read_dir(share.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| !name.starts_with("._"))
        .collect();
    names.sort();
    assert_eq!(names, ["photo.jpg", "taken.jpg"]);
}

#[test]
#[ignore = "needs a network share: RAWTONIC_SHARE_DIR, RAWTONIC_SHARE_RAW"]
fn an_import_keeps_its_backup_on_a_share() {
    let raw = variable("RAWTONIC_SHARE_RAW");
    let original = fs::read(&raw).unwrap();
    let name = raw.file_name().unwrap();
    let work = tempfile::tempdir().unwrap();
    let share = ShareFolder::new();
    let job = work.path().join("Job");
    let (create, ingest) = (Path::new("create"), Path::new("ingest"));
    succeeds(&[create, &job, Path::new("--name"), Path::new("Job")]);
    succeeds(&[ingest, &job, &raw, Path::new("--backup"), share.path()]);
    for folder in [job.as_path(), share.path()] {
        let copies = find(folder, name);
        assert_eq!(copies.len(), 1, "{copies:?}");
        assert!(fs::read(&copies[0]).unwrap() == original);
        assert_eq!(leftovers(folder), Vec::<PathBuf>::new());
    }
}

/// A photograph on the share, in a library on this Mac.
#[test]
#[ignore = "needs a network share: RAWTONIC_SHARE_DIR"]
fn a_new_and_a_changed_xmp_are_written_to_a_share() {
    let work = tempfile::tempdir().unwrap();
    let share = ShareFolder::new();
    let raw = share.path().join("DSC00001.ARW");
    fs::write(&raw, b"synthetic raw").unwrap();
    let library = work.path().join("Library");
    succeeds(&[
        Path::new("create"),
        &library,
        Path::new("--name"),
        Path::new("Library"),
        Path::new("--catalog"),
    ]);
    succeeds(&[Path::new("add"), &library, &raw]);
    let list: serde_json::Value =
        serde_json::from_str(&succeeds(&[Path::new("list"), &library])).unwrap();
    let id = list[0]["id"].as_str().unwrap();
    for rating in ["4", "2"] {
        succeeds(&[
            Path::new("rate"),
            &library,
            Path::new(id),
            Path::new(rating),
        ]);
        succeeds(&[Path::new("sync"), &library]);
        let packet = fs::read_to_string(raw.with_extension("xmp"))
            .unwrap_or_else(|e| panic!("no XMP for rating {rating}: {e}"));
        let (metadata, _) = rawtonic_metadata::read_xmp(&packet).unwrap();
        assert_eq!(metadata.rating.to_string(), rating);
    }
    assert_eq!(fs::read(&raw).unwrap(), b"synthetic raw");
    assert_eq!(leftovers(share.path()), Vec::<PathBuf>::new());
}

/// When the connection drops.
#[derive(Clone, Copy, Debug)]
enum Moment {
    /// The temporary file is there and being written.
    Writing,
    /// The final name is there (claimed, or the finished file).
    Publishing,
}

/// The queue's part in an export as the app runs it: each photo the run
/// starts with is begun, exported by the command line program and settled.
/// A name that is taken gets another one, as there (Keep both). `during`
/// runs beside the export of each photo.
fn run(
    queue: &ExportQueue,
    outputs: &[PathBuf],
    mut during: impl FnMut(usize, &AtomicBool) + Send,
) {
    let job = queue.start_next().unwrap().expect("a queued job");
    let start = run_start(&job, &queue.items(&job.id).unwrap());
    let mut pending: Vec<_> = start.pending.into_iter().collect();
    pending.sort_unstable();
    for index in pending {
        let planned = outputs[index].as_path();
        let numbered = planned.with_extension("again.tif");
        let output = if planned.exists() { &numbered } else { planned };
        queue.item_began(&job.id, index).unwrap();
        queue.item_started(&job.id, index, output).unwrap();
        let over = AtomicBool::new(false);
        let exported = std::thread::scope(|scope| {
            scope.spawn(|| during(index, &over));
            let photo = Path::new(&queue.item(&job.id, index).unwrap().path).to_path_buf();
            let exported = rawtonic(&[Path::new("export"), &photo, Path::new("--output"), output]);
            over.store(true, Ordering::Release);
            exported
        });
        if exported.status.success() {
            queue.item_done(&job.id, index).unwrap();
        } else {
            let error = said(&exported);
            eprintln!("photo {}: {error}", index + 1);
            queue.item_failed(&job.id, index, &error).unwrap();
        }
    }
    queue.finish(&job.id, RunEnd::Completed).unwrap();
}

fn shell(command: &str) {
    let command = variable(command);
    let done = Command::new("sh").arg("-c").arg(command).status().unwrap();
    assert!(done.success());
}

fn a_dropped_connection_loses_no_photo(moment: Moment) {
    let raw = variable("RAWTONIC_SHARE_RAW");
    let work = tempfile::tempdir().unwrap();
    // A TIFF: large, so the connection drops while it is written.
    let reference = work.path().join("reference.tif");
    succeeds(&[Path::new("export"), &raw, Path::new("--output"), &reference]);
    let whole = fs::read(&reference).unwrap();

    let share = ShareFolder::new();
    let outputs: Vec<_> = (1..=3)
        .map(|n| share.path().join(format!("photo{n}.tif")))
        .collect();
    let photos = vec![raw.to_str().unwrap().to_string(); outputs.len()];
    let queue = ExportQueue::open(&work.path().join("queue.sqlite")).unwrap();
    let id = queue
        .enqueue("Share", &serde_json::json!({}), &photos)
        .unwrap();
    let job = || -> Job { queue.job(&id).unwrap() };

    // The connection drops during the second photo.
    let folder = share.path().to_path_buf();
    let second = outputs[1].clone();
    run(&queue, &outputs, |index, over| {
        while index == 1 && !over.load(Ordering::Acquire) {
            let now = match moment {
                Moment::Writing => leftovers(&folder)
                    .iter()
                    .any(|temp| fs::metadata(temp).is_ok_and(|meta| meta.len() > 0)),
                Moment::Publishing => fs::symlink_metadata(&second).is_ok(),
            };
            if now {
                shell("RAWTONIC_SHARE_CUT");
                return;
            }
        }
    });
    shell("RAWTONIC_SHARE_BACK");
    // The mount connects again by itself.
    let back = std::time::Instant::now();
    while fs::read_dir(share.path()).is_err() {
        assert!(back.elapsed().as_secs() < 120, "the share stays away");
        std::thread::sleep(std::time::Duration::from_millis(500));
    }

    let ended = job();
    eprintln!("{moment:?}: {} done, {} failed", ended.done, ended.failed);
    assert_eq!(ended.state, JobState::Failed);
    assert_eq!(ended.done + ended.failed, outputs.len());
    assert_eq!(ended.failures.len(), ended.failed);
    assert!(fs::read(&outputs[0]).unwrap() == whole);
    let mut claimed = Vec::new();
    for output in &outputs {
        match fs::metadata(output) {
            // The name was claimed and the file could not follow: empty,
            // which the queue takes for not exported.
            Ok(meta) if meta.len() == 0 => claimed.push(output),
            _ => absent_or_whole(output, &whole),
        }
    }
    // Whole, but the connection dropped before the folder was synced: that
    // photo counts as failed too, and is exported once more.
    let published = queue.item(&id, 1).unwrap().state == ItemState::Failed
        && !claimed.contains(&&outputs[1])
        && outputs[1].exists();
    eprintln!(
        "{moment:?}: photo 2 failed but whole: {published}, empty {claimed:?}, left {:?}",
        leftovers(&folder)
    );
    if matches!(moment, Moment::Writing) {
        assert!(claimed.is_empty() && !published);
    }
    for output in claimed {
        // Never replaced unasked; the photo stays failed until it is gone.
        assert!(queue.retry(&id).unwrap() < ended.failed);
        fs::remove_file(output).unwrap();
        if job().state == JobState::Queued {
            queue.cancel(&id).unwrap();
        }
    }

    // Try again.
    queue.retry(&id).unwrap();
    run(&queue, &outputs, |_, _| {});
    let ended = job();
    assert_eq!((ended.state, ended.done), (JobState::Done, outputs.len()));
    for item in queue.items(&id).unwrap() {
        assert!(fs::read(item.output.unwrap()).unwrap() == whole);
    }
    let names = fs::read_dir(share.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.starts_with("photo"))
        .count();
    assert_eq!(names, outputs.len() + usize::from(published));
}

#[test]
#[ignore = "needs a network share that can be cut: RAWTONIC_SHARE_CUT, RAWTONIC_SHARE_BACK"]
fn a_connection_that_drops_while_a_file_is_written_loses_no_photo() {
    a_dropped_connection_loses_no_photo(Moment::Writing);
}

#[test]
#[ignore = "needs a network share that can be cut: RAWTONIC_SHARE_CUT, RAWTONIC_SHARE_BACK"]
fn a_connection_that_drops_while_a_file_is_published_loses_no_photo() {
    a_dropped_connection_loses_no_photo(Moment::Publishing);
}
