//! A photo whose saved edits are there but cannot be read fails, instead of
//! being exported as if it had none. Decided before anything is decoded or
//! rendered, so any file stands for the photo. The export looks for a GPU
//! first all the same: the Windows runner has none, there only the unit test
//! `edits_that_cannot_be_read_are_an_error` in `main.rs` runs.

use std::fs;
use std::path::Path;
use std::process::Command;

#[test]
#[cfg_attr(windows, ignore = "needs a GPU, which the Windows runner lacks")]
fn a_photo_is_not_exported_without_its_unreadable_edits() {
    // A folder in the sidecar's place: it exists, and reading it fails.
    fails_with(|sidecar| fs::create_dir(sidecar).unwrap());
}

#[test]
#[cfg_attr(windows, ignore = "needs a GPU, which the Windows runner lacks")]
fn a_photo_is_not_exported_without_its_damaged_edits() {
    fails_with(|sidecar| fs::write(sidecar, r#"{"adjustments": {"expos"#).unwrap());
}

fn fails_with(sidecar: impl FnOnce(&Path)) {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let source = tmp.path().join("photos");
    let output = tmp.path().join("out");
    fs::create_dir_all(&source).unwrap();
    fs::create_dir_all(&home).unwrap();
    fs::write(source.join("photo.jpg"), b"any").unwrap();
    sidecar(&source.join("photo.jpg.rrdata"));
    let lensfun = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src-tauri/lensfun_db");
    let run = Command::new(env!("CARGO_BIN_EXE_rawtonic"))
        .env("RAWTONIC_LENSFUN_DB", lensfun)
        .env("HOME", &home)
        .env("XDG_DATA_HOME", home.join("data"))
        .env("APPDATA", home.join("data"))
        .arg("export")
        .arg(&source)
        .arg("--output")
        .arg(&output)
        .output()
        .unwrap();
    let text =
        String::from_utf8_lossy(&run.stdout).into_owned() + &String::from_utf8_lossy(&run.stderr);
    assert!(!run.status.success(), "{text}");
    assert!(text.contains("the saved edits cannot be read"), "{text}");
    let written = fs::read_dir(&output).map_or(0, |files| files.count());
    assert_eq!(written, 0, "{text}");
}
