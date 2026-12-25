//! A photo another one was put in place of, after its edits were read and
//! before its turn in the batch, is not exported with those edits.
//!
//! The recipe's LUT is a FIFO here: the export reads it while it prepares
//! the batch, after the recipes, and the test puts the other photo there
//! before it answers.
#![cfg(unix)]

use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::Command;

fn photo(path: &Path, value: u8) {
    image::RgbImage::from_pixel(64, 48, image::Rgb([value; 3]))
        .save_with_format(path, image::ImageFormat::Png)
        .unwrap();
}

#[test]
fn a_photo_replaced_before_its_turn_is_not_exported_with_the_others_edits() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let source = tmp.path().join("photos");
    let output = tmp.path().join("out");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&source).unwrap();
    let original = source.join("photo.png");
    photo(&original, 90);
    let other = tmp.path().join("other.png");
    photo(&other, 180);

    let lut = tmp.path().join("look.cube");
    let path = std::ffi::CString::new(lut.to_str().unwrap()).unwrap();
    // SAFETY: a NUL-terminated path, as `mkfifo` needs.
    assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0, "mkfifo");
    let recipe = tmp.path().join("recipe.json");
    fs::write(
        &recipe,
        serde_json::json!({"exposure": 1.0, "lutPath": lut}).to_string(),
    )
    .unwrap();

    std::thread::spawn(move || {
        loop {
            // Blocks until the export asks for the LUT.
            let Ok(mut asked) = fs::OpenOptions::new().write(true).open(&lut) else {
                return;
            };
            // The first time only: there is one other photo.
            let _ = fs::rename(&other, &original);
            let _ = asked.write_all(
                b"LUT_3D_SIZE 2\n0 0 0\n1 0 0\n0 1 0\n1 1 0\n0 0 1\n1 0 1\n0 1 1\n1 1 1\n",
            );
        }
    });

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
        .arg("--adjustments")
        .arg(&recipe)
        .output()
        .unwrap();
    let text =
        String::from_utf8_lossy(&run.stdout).into_owned() + &String::from_utf8_lossy(&run.stderr);
    assert!(!run.status.success(), "{text}");
    assert!(text.contains("was changed or replaced"), "{text}");
    let written = fs::read_dir(&output).map_or(0, |files| files.count());
    assert_eq!(written, 0, "{text}");
}
