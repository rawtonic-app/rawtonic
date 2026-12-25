//! A photo another one was put in place of, after its edits were read and
//! before its turn in the batch, is not exported with those edits.
//!
//! A file the export reads while it prepares the batch is a FIFO here: the
//! test puts the other photo there before it answers.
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

/// The LUT is read after the recipes.
#[test]
fn a_photo_replaced_before_its_turn_is_not_exported_with_the_others_edits() {
    fails_when_replaced_at("look.cube", 0);
}

/// The app's list of libraries is read once before the photos are listed
/// and once before their library's edits are read.
#[test]
fn a_photo_replaced_before_its_edits_are_read_is_not_exported_either() {
    fails_when_replaced_at("settings.json", 1);
}

/// The app's data folder under `home`, as the CLI reads it.
fn app_data_dir(home: &Path) -> std::path::PathBuf {
    let base = if cfg!(target_os = "macos") {
        home.join("Library/Application Support")
    } else {
        home.join("data")
    };
    base.join("cc.rawtonic.editor")
}

fn make_fifo(path: &Path) {
    let path = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
    // SAFETY: a NUL-terminated path, as `mkfifo` needs.
    assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0, "mkfifo");
}

/// Exports a photo that another one replaces at read number `at` of the
/// file `asked`.
fn fails_when_replaced_at(asked: &str, at: usize) {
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

    let data = app_data_dir(&home);
    fs::create_dir_all(&data).unwrap();
    let lut = tmp.path().join("look.cube");
    let cube = "LUT_3D_SIZE 2\n0 0 0\n1 0 0\n0 1 0\n1 1 0\n0 0 1\n1 0 1\n0 1 1\n1 1 1\n";
    let (fifo, answer) = if asked == "settings.json" {
        fs::write(&lut, cube).unwrap();
        (data.join(asked), r#"{"recentLibraries": []}"#)
    } else {
        (lut.clone(), cube)
    };
    make_fifo(&fifo);
    let recipe = tmp.path().join("recipe.json");
    fs::write(
        &recipe,
        serde_json::json!({"exposure": 1.0, "lutPath": lut}).to_string(),
    )
    .unwrap();

    let next = tmp.path().join("next");
    std::thread::spawn(move || {
        for read in 0..=at {
            // Blocks until the export asks for the file. The next read finds
            // another file there, so each FIFO answers one read only.
            let mut asked = fs::OpenOptions::new().write(true).open(&fifo).unwrap();
            if read == at {
                fs::write(&next, answer).unwrap();
                fs::rename(&other, &original).unwrap();
            } else {
                make_fifo(&next);
            }
            fs::rename(&next, &fifo).unwrap();
            asked.write_all(answer.as_bytes()).unwrap();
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
