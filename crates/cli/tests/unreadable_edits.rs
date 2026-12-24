//! A photo whose saved edits are there but cannot be read fails, instead of
//! being exported as if it had none. Decided before anything is decoded or
//! rendered, so this runs without a graphics card.

use std::fs;
use std::path::Path;
use std::process::Command;

#[test]
fn a_photo_is_not_exported_without_its_unreadable_edits() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let source = tmp.path().join("photos");
    let output = tmp.path().join("out");
    fs::create_dir_all(&source).unwrap();
    fs::create_dir_all(&home).unwrap();
    fs::write(source.join("photo.jpg"), b"any").unwrap();
    // A folder in the sidecar's place: it exists, and reading it fails.
    fs::create_dir(source.join("photo.jpg.rrdata")).unwrap();
    let lensfun = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src-tauri/lensfun_db");
    let run = Command::new(env!("CARGO_BIN_EXE_rawtonic"))
        .env("RAWTONIC_LENSFUN_DB", lensfun)
        .env("HOME", &home)
        .env("XDG_DATA_HOME", home.join("data"))
        .env("APPDATA", home.join("data"))
        .arg("export")
        .arg(source.join("photo.jpg"))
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
