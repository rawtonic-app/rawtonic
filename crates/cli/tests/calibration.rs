//! `rawtonic calibration`: the colour-study readout of a photo's calibration
//! blend. Reads only; unusable paths fail with a message, never a panic.

use std::path::Path;
use std::process::Command;

fn rawtonic(args: &[&std::ffi::OsStr]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_rawtonic"))
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn reads_a_dng_and_reports_its_balance() {
    let dng = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../third_party/rawler/src/decoders/dng_lossy_jpeg_test.dng");
    let run = rawtonic(&["calibration".as_ref(), dng.as_os_str()]);
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let out: serde_json::Value = serde_json::from_slice(&run.stdout).unwrap();
    assert_eq!(out["wb"].as_array().unwrap().len(), 3);
    assert!(out["forward_matrix"].is_boolean());
    // Either the calibration pair or the note that forward matrices hide it.
    assert!(
        out["calibrations"].is_object() || out["note"].is_string(),
        "{out}"
    );
}

#[cfg(unix)]
#[test]
fn a_path_that_is_not_utf8_fails_cleanly() {
    use std::os::unix::ffi::OsStrExt;
    let dir = tempfile::tempdir().unwrap();
    let source = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../third_party/rawler/src/decoders/dng_lossy_jpeg_test.dng");
    let odd = dir.path().join(std::ffi::OsStr::from_bytes(b"caf\xe9.dng"));
    if std::fs::copy(&source, &odd).is_err() {
        return; // the file system refuses such names (e.g. macOS APFS)
    }
    let run = rawtonic(&["calibration".as_ref(), odd.as_os_str()]);
    assert_eq!(
        run.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(String::from_utf8_lossy(&run.stderr).contains("UTF-8"));
}
