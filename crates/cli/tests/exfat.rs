//! Ingest and export onto a real exFAT volume, which has neither an
//! exclusive rename nor hard links (macOS answers both with ENOTSUP): a
//! disk image made with hdiutil. Also: a drive that fills up meanwhile keeps
//! no part of a file under its final name, and a new XMP is written. Opt-in,
//! as it mounts a volume:
//!
//! RAWTONIC_EXFAT_RAW=/path/photo.NEF cargo test -p rawtonic-cli --test exfat -- --ignored
//!
//! The RAW is any one the decoder reads (e.g. `bayer-nef.NEF` from
//! `scripts/bench/fetch_fixtures.sh`); the lensfun database is the
//! checkout's `src-tauri/lensfun_db` unless RAWTONIC_LENSFUN_DB names one.
#![cfg(target_os = "macos")]

use std::ffi::CString;
use std::fs::{self, File};
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};

/// One image is attached at a time, whatever the test threads.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

/// A mounted exFAT disk image, detached when dropped (by the device it was
/// attached as, never another volume).
struct ExfatVolume {
    mount: PathBuf,
    device: String,
    _turn: MutexGuard<'static, ()>,
}

impl ExfatVolume {
    fn create(dir: &Path) -> Self {
        let turn = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let image = dir.join("exfat.dmg");
        let created = Command::new("hdiutil")
            .args([
                "create", "-quiet", "-size", "400m", "-fs", "ExFAT", "-volname", "RTEXFAT",
            ])
            .arg(&image)
            .status()
            .unwrap();
        assert!(created.success());
        // Mounted where the system puts it: a mount point of our own is
        // refused when the temporary folder is on an external drive.
        let attached = Command::new("hdiutil")
            .args(["attach", "-nobrowse"])
            .arg(&image)
            .output()
            .unwrap();
        assert!(attached.status.success(), "{attached:?}");
        // The first line names the whole disk, the last one the mount point.
        let lines = String::from_utf8(attached.stdout).unwrap();
        let device = lines.split_whitespace().next().unwrap().to_string();
        assert!(device.starts_with("/dev/disk"), "{lines}");
        let mount = lines
            .lines()
            .find_map(|line| line.find("/Volumes/").map(|at| line[at..].trim_end()))
            .expect("hdiutil names the mount point")
            .into();
        let volume = Self {
            mount,
            device,
            _turn: turn,
        };
        volume.lacks_an_exclusive_rename();
        volume
    }

    /// Else the tests here test nothing.
    fn lacks_an_exclusive_rename(&self) {
        let (from, to) = (self.mount.join("probe"), self.mount.join("probe 2"));
        fs::write(&from, b"").unwrap();
        let c = |p: &Path| CString::new(p.as_os_str().as_bytes()).unwrap();
        // SAFETY: both are valid NUL-terminated paths for the call's duration.
        let renamed =
            unsafe { libc::renamex_np(c(&from).as_ptr(), c(&to).as_ptr(), libc::RENAME_EXCL) };
        assert_eq!(renamed, -1);
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::ENOTSUP)
        );
        fs::remove_file(&from).unwrap();
    }

    fn filler(&self) -> PathBuf {
        self.mount.join("filler.bin")
    }

    /// Fills the volume until about `free` bytes are left.
    fn leave_free(&self, free: u64) {
        let now = rawtonic_fs::volume::space(&self.mount).unwrap().free;
        assert!(
            now > free,
            "the image is too small: {now} free, {free} wanted"
        );
        let mut file = File::create(self.filler()).unwrap();
        let block = vec![0x5a; 1 << 20];
        for _ in 0..(now - free) >> 20 {
            file.write_all(&block).unwrap();
        }
        file.sync_all().unwrap();
    }

    /// Runs `work` while another program takes all the room left as soon as
    /// `name` shows up.
    fn filled_up_once_there<T>(&self, name: &Path, work: impl FnOnce() -> T) -> T {
        let over = AtomicBool::new(false);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                while fs::symlink_metadata(name).is_err() {
                    if over.load(Ordering::Acquire) {
                        return;
                    }
                    std::hint::spin_loop();
                }
                let mut file = File::create(self.mount.join("other.bin")).unwrap();
                let block = vec![0xa5; 1 << 20];
                while file.write_all(&block).is_ok() {}
            });
            let result = work();
            over.store(true, Ordering::Release);
            result
        })
    }

    /// Makes room again.
    fn make_room(&self) {
        for name in [self.filler(), self.mount.join("other.bin")] {
            let _ = fs::remove_file(name);
        }
    }
}

impl Drop for ExfatVolume {
    fn drop(&mut self) {
        let _ = Command::new("hdiutil")
            .args(["detach", "-quiet", "-force", &self.device])
            .status();
    }
}

fn rawtonic(args: &[&Path]) -> std::process::Output {
    let lensfun = std::env::var_os("RAWTONIC_LENSFUN_DB")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src-tauri/lensfun_db")
        });
    Command::new(env!("CARGO_BIN_EXE_rawtonic"))
        .args(args)
        .env("RAWTONIC_LENSFUN_DB", lensfun)
        .output()
        .unwrap()
}

fn succeeds(args: &[&Path]) -> String {
    let output = rawtonic(args);
    assert!(
        output.status.success(),
        "rawtonic {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

/// `path` is not there, or it is the whole file: never a part of it.
fn absent_or_whole(path: &Path, whole: &[u8]) {
    if let Ok(bytes) = fs::read(path) {
        assert!(
            bytes == whole,
            "{} is cut off: {} of {} bytes",
            path.display(),
            bytes.len(),
            whole.len()
        );
    }
}

/// Every file under `dir` named `name`.
fn find(dir: &Path, name: &std::ffi::OsStr) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(find(&path, name));
        } else if path.file_name() == Some(name) {
            found.push(path);
        }
    }
    found
}

/// Temporary files a failed write left behind.
fn leftovers(dir: &Path) -> Vec<PathBuf> {
    let mut left = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if path.is_dir() {
            left.extend(leftovers(&path));
        } else if name.contains(rawtonic_fs::temp::TEMP_PREFIX) {
            left.push(path);
        }
    }
    left
}

#[test]
#[ignore = "mounts an exFAT disk image; needs RAWTONIC_EXFAT_RAW"]
fn ingest_and_export_onto_exfat_never_replace_a_file() {
    let raw = PathBuf::from(
        std::env::var_os("RAWTONIC_EXFAT_RAW").expect("RAWTONIC_EXFAT_RAW names a RAW file"),
    );
    let work = tempfile::tempdir().unwrap();
    let volume = ExfatVolume::create(work.path());
    let mount = volume.mount.as_path();

    // Ingest (with a backup) onto the volume: verified copies.
    let job = mount.join("Job");
    succeeds(&[
        Path::new("create"),
        &job,
        Path::new("--name"),
        Path::new("Job"),
    ]);
    let backup = mount.join("Backup");
    fs::create_dir(&backup).unwrap();
    succeeds(&[
        Path::new("ingest"),
        &job,
        &raw,
        Path::new("--backup"),
        &backup,
    ]);
    let original = fs::read(&raw).unwrap();
    let name = raw.file_name().unwrap();
    let copies: Vec<_> = find(&job, name)
        .into_iter()
        .chain(find(&backup, name))
        .collect();
    assert_eq!(copies.len(), 2, "{copies:?}");
    for copy in &copies {
        assert_eq!(fs::read(copy).unwrap(), original, "{}", copy.display());
    }

    // Export onto the volume: the same bytes as an export to the system
    // volume (which renames exclusively).
    let output = mount.join("photo.jpg");
    let reference = work.path().join("photo.jpg");
    succeeds(&[Path::new("export"), &raw, Path::new("--output"), &output]);
    succeeds(&[Path::new("export"), &raw, Path::new("--output"), &reference]);
    let exported = fs::read(&output).unwrap();
    assert_eq!(exported, fs::read(&reference).unwrap());

    // An existing file is refused, not replaced.
    let again = rawtonic(&[Path::new("export"), &raw, Path::new("--output"), &output]);
    assert!(!again.status.success());
    assert_eq!(fs::read(&output).unwrap(), exported);
    let clash = mount.join("taken.jpg");
    fs::write(&clash, b"the user's").unwrap();
    let refused = rawtonic(&[Path::new("export"), &raw, Path::new("--output"), &clash]);
    assert!(!refused.status.success());
    assert_eq!(fs::read(&clash).unwrap(), b"the user's");
    assert_eq!(leftovers(mount), Vec::<PathBuf>::new());
}

/// A drive that fills up while an export is written keeps no cut-off file
/// under the final name, and the export after making room gets that name.
#[test]
#[ignore = "mounts an exFAT disk image; needs RAWTONIC_EXFAT_RAW"]
fn a_drive_that_fills_up_during_an_export_keeps_no_part_of_it() {
    let raw = PathBuf::from(
        std::env::var_os("RAWTONIC_EXFAT_RAW").expect("RAWTONIC_EXFAT_RAW names a RAW file"),
    );
    let work = tempfile::tempdir().unwrap();
    let export = |to: &Path| rawtonic(&[Path::new("export"), &raw, Path::new("--output"), to]);
    // A TIFF: large, so there is time to fill the drive while it is written.
    let reference = work.path().join("photo.tif");
    assert!(export(&reference).status.success());
    let whole = fs::read(&reference).unwrap();
    let size = whole.len() as u64;

    let volume = ExfatVolume::create(work.path());
    let output = volume.mount.join("photo.tif");
    volume.leave_free(size / 2);
    assert!(!export(&output).status.success());
    assert!(!output.exists(), "nothing under the final name");
    assert_eq!(leftovers(&volume.mount), Vec::<PathBuf>::new());
    volume.make_room();

    // Room for the file twice when it starts, taken by another program as
    // soon as the final name shows up.
    volume.leave_free(2 * size + (4 << 20));
    let ended = volume.filled_up_once_there(&output, || export(&output));
    eprintln!("export on the filling drive: {}", ended.status);
    absent_or_whole(&output, &whole);
    assert_eq!(leftovers(&volume.mount), Vec::<PathBuf>::new());
    volume.make_room();
    if !ended.status.success() {
        assert!(export(&output).status.success());
    }
    assert!(fs::read(&output).unwrap() == whole);
}

/// The same for an import: the photograph is in the library folder whole
/// or not at all, and importing it again after making room keeps one copy
/// under its own name.
#[test]
#[ignore = "mounts an exFAT disk image"]
fn a_drive_that_fills_up_during_an_import_keeps_no_part_of_it() {
    let work = tempfile::tempdir().unwrap();
    let raw = work.path().join("DSC00001.ARW");
    let whole: Vec<u8> = (0..64u32 << 20)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8)
        .collect();
    fs::write(&raw, &whole).unwrap();
    let size = whole.len() as u64;
    let volume = ExfatVolume::create(work.path());
    let job = volume.mount.join("Job");
    succeeds(&[
        Path::new("create"),
        &job,
        Path::new("--name"),
        Path::new("Job"),
    ]);
    let copy = job.join("Capture/DSC00001.ARW");
    let ingest = || rawtonic(&[Path::new("ingest"), &job, &raw]);

    volume.leave_free(size / 2);
    assert!(!ingest().status.success());
    assert!(!copy.exists(), "nothing under the final name");
    assert_eq!(leftovers(&volume.mount), Vec::<PathBuf>::new());
    volume.make_room();

    volume.leave_free(2 * size + (4 << 20));
    let ended = volume.filled_up_once_there(&copy, ingest);
    eprintln!("import on the filling drive: {}", ended.status);
    absent_or_whole(&copy, &whole);
    assert_eq!(leftovers(&volume.mount), Vec::<PathBuf>::new());
    volume.make_room();
    let _ = ingest();
    let photos: Vec<_> = fs::read_dir(job.join("Capture"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| !name.starts_with("._") && name.ends_with(".ARW"))
        .collect();
    assert_eq!(photos, ["DSC00001.ARW"]);
    assert!(fs::read(&copy).unwrap() == whole);
    assert!(
        fs::read(&raw).unwrap() == whole,
        "the original is untouched"
    );
}

/// A photograph without an XMP file gets one, and it is updated after.
#[test]
#[ignore = "mounts an exFAT disk image"]
fn a_new_xmp_is_written_onto_exfat() {
    let work = tempfile::tempdir().unwrap();
    let raw = work.path().join("DSC00001.ARW");
    fs::write(&raw, b"synthetic raw").unwrap();
    let volume = ExfatVolume::create(work.path());
    let job = volume.mount.join("Job");
    let (create, ingest, name) = (
        Path::new("create"),
        Path::new("ingest"),
        Path::new("--name"),
    );
    succeeds(&[create, &job, name, Path::new("Job")]);
    succeeds(&[ingest, &job, &raw]);
    let list: serde_json::Value =
        serde_json::from_str(&succeeds(&[Path::new("list"), &job])).unwrap();
    let id = list[0]["id"].as_str().unwrap();
    let xmp = job.join("Capture/DSC00001.xmp");
    for rating in ["4", "2"] {
        succeeds(&[Path::new("rate"), &job, Path::new(id), Path::new(rating)]);
        succeeds(&[Path::new("sync"), &job]);
        let packet = fs::read_to_string(&xmp).unwrap();
        let (metadata, _) = rawtonic_metadata::read_xmp(&packet).unwrap();
        assert_eq!(metadata.rating.to_string(), rating);
    }
    assert_eq!(leftovers(&volume.mount), Vec::<PathBuf>::new());
}
