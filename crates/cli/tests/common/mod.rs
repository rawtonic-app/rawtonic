//! Running the command line program for the tests on real volumes
//! (`exfat.rs`, `share.rs`).
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub fn rawtonic(args: &[&Path]) -> std::process::Output {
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

/// What the program printed: an export or import names the reason for each
/// photo that failed in its output, not among the errors.
pub fn said(output: &std::process::Output) -> String {
    [&output.stderr, &output.stdout]
        .map(|text| String::from_utf8_lossy(text).trim().to_string())
        .join("\n")
}

pub fn succeeds(args: &[&Path]) -> String {
    let output = rawtonic(args);
    assert!(
        output.status.success(),
        "rawtonic {args:?} failed: {}",
        said(&output)
    );
    String::from_utf8(output.stdout).unwrap()
}

/// `path` is not there, or it is the whole file: never a part of it.
pub fn absent_or_whole(path: &Path, whole: &[u8]) {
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
pub fn find(dir: &Path, name: &std::ffi::OsStr) -> Vec<PathBuf> {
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
pub fn leftovers(dir: &Path) -> Vec<PathBuf> {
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
