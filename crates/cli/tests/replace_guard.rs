//! The replace guard reads the app's list of recent libraries when the export
//! starts, before the batch is prepared: a library that is opened, or given
//! the output folder, while the run is still being set up is seen as well.
//!
//! The list is a FIFO here: the test answers every read and notes what the
//! export had already done when it asked the first time. Nothing is rendered
//! (the source is no photo), so this runs without a graphics card.
#![cfg(unix)]

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// The app's data folder under `home`, as the CLI reads it.
fn app_data_dir(home: &Path) -> PathBuf {
    let base = if cfg!(target_os = "macos") {
        home.join("Library/Application Support")
    } else {
        home.join("data")
    };
    base.join("cc.rawtonic.editor")
}

#[test]
fn the_list_of_libraries_is_read_before_the_batch_is_prepared() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let data = app_data_dir(&home);
    fs::create_dir_all(&data).unwrap();
    let settings = data.join("settings.json");
    let path = std::ffi::CString::new(settings.to_str().unwrap()).unwrap();
    // SAFETY: a NUL-terminated path, as `mkfifo` needs.
    assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0, "mkfifo");

    let source = tmp.path().join("photos");
    fs::create_dir_all(&source).unwrap();
    // No photo: the export prepares the batch (and makes its output folder
    // there) and then fails to render it, which needs no graphics card.
    fs::write(source.join("photo.tif"), b"not a photo").unwrap();
    let output = tmp.path().join("out");

    let prepared_before = Arc::new(AtomicBool::new(false));
    let reads = Arc::new(AtomicUsize::new(0));
    let (flag, count, fifo, probe) = (
        Arc::clone(&prepared_before),
        Arc::clone(&reads),
        settings.clone(),
        output.clone(),
    );
    std::thread::spawn(move || {
        loop {
            // Blocks until the export asks for the list.
            let Ok(mut asked) = fs::OpenOptions::new().write(true).open(&fifo) else {
                return;
            };
            if count.fetch_add(1, Ordering::SeqCst) == 0 && probe.exists() {
                // The export prepared the batch before it read the list.
                flag.store(true, Ordering::SeqCst);
            }
            let _ = asked.write_all(b"{\"recentLibraries\": []}");
        }
    });

    let lensfun = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src-tauri/lensfun_db");
    let base = data.parent().unwrap();
    let run = Command::new(env!("CARGO_BIN_EXE_rawtonic"))
        .arg("export")
        .arg(&source)
        .arg("--output")
        .arg(&output)
        .env("RAWTONIC_LENSFUN_DB", &lensfun)
        .env("HOME", &home)
        .env("XDG_DATA_HOME", base)
        .env("APPDATA", base)
        .output()
        .unwrap();

    assert!(
        output.is_dir(),
        "the export never prepared the batch: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(
        reads.load(Ordering::SeqCst) >= 1,
        "the export never read the app's list of libraries"
    );
    assert!(
        !prepared_before.load(Ordering::SeqCst),
        "the export prepared the batch before it read the app's list of libraries"
    );
}
