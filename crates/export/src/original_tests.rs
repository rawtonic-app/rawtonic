//! The original goes away or is replaced while its export runs (EXPSRC1):
//! nothing wrong is published, and the next try writes the right file.
//!
//! The exports render, so they need a GPU:
//!
//! cargo test -p rawtonic-export original_tests -- --include-ignored

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use rawtonic_rawdecode::fingerprint::synthetic;

use crate::export_processing::ExportSettings;
use crate::file_export::{FileExport, FileExporter};
use crate::original::points::{self, Point};
use crate::output::Publish;
use crate::queue::{ExportQueue, ItemState, JobState, RunEnd};

/// The start of the sentence for an original that is gone.
const GONE: &str =
    "cannot be found: the original was moved, renamed or deleted, or its drive is not connected";
const CHANGED: &str = "was changed or replaced while it was exported";

fn lensfun() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src-tauri/lensfun_db")
}

fn settings() -> ExportSettings {
    serde_json::from_value(serde_json::json!({
        "jpegQuality": 90, "keepMetadata": true, "stripGps": false,
        "tiffBitDepth": 16, "preserveTimestamps": true,
    }))
    .unwrap()
}

/// What happens to the original.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Loss {
    Gone,
    /// Another photo under its name, of the same size and time.
    Replaced,
}

struct Shoot {
    dir: tempfile::TempDir,
    exporter: FileExporter,
}

impl Shoot {
    fn new() -> Self {
        let shoot = Self {
            dir: tempfile::tempdir().unwrap(),
            exporter: FileExporter::new(&lensfun()).unwrap(),
        };
        fs::create_dir(shoot.dir.path().join("card")).unwrap();
        fs::create_dir(shoot.dir.path().join("out")).unwrap();
        shoot
    }

    /// A new original of its own name: the engine keeps facts by path.
    fn photo(&self, name: &str) -> PathBuf {
        let path = self.dir.path().join("card").join(format!("{name}.dng"));
        fs::write(&path, synthetic::synthetic_dng()).unwrap();
        path
    }

    fn out(&self) -> PathBuf {
        self.dir.path().join("out")
    }

    fn export(&self, source: &Path, output: &Path) -> Result<(), String> {
        self.exporter.export(&FileExport {
            source,
            output,
            format: "jpg",
            // As imported: a camera profile, diffraction and Kelvin white
            // balance read the original too.
            recipe: Some(serde_json::json!({
                "diffractionCorrection": true, "diffractionVersion": 3,
                "whiteBalance": "custom", "wbTemperature": 4200, "wbTint": 5,
            })),
            settings: settings(),
            base: Default::default(),
            catalog: None,
            capture: None,
            library: None,
            publish: Publish::New,
            source_generated: false,
        })
    }

    fn files(&self) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(self.out())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }
}

/// Takes the original away and puts it back, the same file.
struct Drive {
    source: PathBuf,
    away: PathBuf,
}

impl Drive {
    fn new(source: &Path) -> Self {
        Self {
            source: source.to_path_buf(),
            away: source.with_extension("away"),
        }
    }

    fn lose(&self, loss: Loss) {
        fs::rename(&self.source, &self.away).unwrap();
        if loss == Loss::Replaced {
            let mut other = synthetic::synthetic_dng();
            let at = other.len() - 2000;
            other[at..].fill(3);
            fs::write(&self.source, other).unwrap();
            let time = fs::metadata(&self.away).unwrap().modified().unwrap();
            let file = fs::OpenOptions::new()
                .write(true)
                .open(&self.source)
                .unwrap();
            file.set_modified(time).unwrap();
        }
    }

    fn bring_back(&self) {
        fs::rename(&self.away, &self.source).unwrap();
    }
}

/// One export during which the original is lost at `lost` and, with `back`,
/// is there again at that later point. Checks everything a failed photo
/// owes, then tries again.
fn interrupted(
    shoot: &Shoot,
    extension: &str,
    loss: Loss,
    lost: Point,
    back: Option<Point>,
) -> Result<(), String> {
    let case = format!("{extension}-{loss:?}-{lost:?}-{back:?}");
    let name = case.replace(['(', ')'], "");
    let source = shoot.photo(&name);
    let drive = Rc::new(Drive::new(&source));
    let output = shoot.out().join(format!("{name}.{extension}"));
    let before = shoot.files();
    let reached = Rc::new(RefCell::new(Vec::new()));
    let result = {
        let (drive, reached) = (Rc::clone(&drive), Rc::clone(&reached));
        let _hook = points::on(move |point| {
            if reached.borrow().contains(&point) {
                return;
            }
            reached.borrow_mut().push(point);
            if point == lost {
                drive.lose(loss);
            } else if Some(point) == back {
                drive.bring_back();
            }
        });
        shoot.export(&source, &output)
    };
    // An export may stop before the point the original comes back at.
    if drive.away.exists() {
        drive.bring_back();
    }
    if !reached.borrow().contains(&lost) {
        return Err(format!("{case}: never reached {lost:?}"));
    }
    let error = match result {
        Ok(()) => return Err(format!("{case}: counted as exported")),
        Err(error) => error,
    };
    if !error.contains(GONE) && !(loss == Loss::Replaced && error.contains(CHANGED)) {
        return Err(format!("{case}: another message: {error}"));
    }
    if !error.starts_with(&*source.to_string_lossy()) {
        return Err(format!("{case}: does not start with the photo: {error}"));
    }
    if shoot.files() != before {
        return Err(format!("{case}: left files behind: {:?}", shoot.files()));
    }
    // Try again, with the original back, in the same run of the program:
    // what the failed try could not read must not be remembered.
    shoot
        .export(&source, &output)
        .map_err(|e| format!("{case}: the second try failed: {e}"))?;
    let again = fs::read(&output).unwrap();
    // The reference: the same photo under a name no try ever failed for.
    let untouched = shoot.photo(&format!("ref-{name}"));
    let right = shoot.out().join(format!("ref-{name}.{extension}"));
    shoot.export(&untouched, &right).unwrap();
    if again != fs::read(&right).unwrap() {
        return Err(format!("{case}: the second try wrote another file"));
    }
    Ok(())
}

#[test]
#[ignore = "needs a GPU"]
fn an_original_lost_during_its_export_publishes_nothing_wrong() {
    let shoot = Shoot::new();
    let mut wrong = Vec::new();
    for extension in ["jpg", "tif", "png"] {
        for loss in [Loss::Gone, Loss::Replaced] {
            for (lost, back) in [
                // Between the decode and the base look.
                (Point::Decoded, None),
                // Between the base look and the metadata.
                (Point::Developed, None),
                // Between the metadata and publishing.
                (Point::Described, None),
                // Away for the base look or the metadata only.
                (Point::Decoded, Some(Point::Developed)),
                (Point::Developed, Some(Point::Described)),
            ] {
                if let Err(e) = interrupted(&shoot, extension, loss, lost, back) {
                    wrong.push(e);
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}:\n{}", wrong.len(), wrong.join("\n"));
}

/// The job keeps the photo as failed, and its second run exports it.
#[test]
#[ignore = "needs a GPU"]
fn a_job_does_not_count_a_photo_whose_original_went_away() {
    let shoot = Shoot::new();
    let source = shoot.photo("queued");
    let drive = Rc::new(Drive::new(&source));
    let output = shoot.out().join("queued.jpg");
    let queue = ExportQueue::open(&shoot.dir.path().join("queue.sqlite")).unwrap();
    let id = queue
        .enqueue(
            "shoot",
            &serde_json::json!({}),
            &[source.to_string_lossy().into_owned()],
        )
        .unwrap();
    let run = |queue: &ExportQueue| {
        queue.start_next().unwrap().unwrap();
        queue.item_started(&id, 0, &output).unwrap();
        let result = shoot.export(&source, &output);
        match &result {
            Ok(()) => queue.item_done(&id, 0).unwrap(),
            Err(error) => queue.item_failed(&id, 0, error).unwrap(),
        }
        queue.finish(&id, RunEnd::Completed).unwrap()
    };
    let failed = {
        let drive = Rc::clone(&drive);
        let _hook = points::on(move |point| {
            if point == Point::Decoded {
                drive.lose(Loss::Gone);
            }
        });
        run(&queue)
    };
    assert_eq!(failed.state, JobState::Failed);
    assert_eq!(queue.item(&id, 0).unwrap().state, ItemState::Failed);
    assert!(
        queue
            .item(&id, 0)
            .unwrap()
            .error
            .as_deref()
            .unwrap()
            .contains(GONE)
    );
    assert!(shoot.files().is_empty());
    drive.bring_back();
    queue.retry(&id).unwrap();
    let done = run(&queue);
    assert_eq!(done.state, JobState::Done);
    assert_eq!(shoot.files(), ["queued.jpg"]);
}

/// A rendered image whose photo is offline has no original to hold to and is
/// written without it; an export of that photo is not.
#[test]
fn a_file_without_an_original_is_written_though_its_photo_is_missing() {
    use crate::export_processing::{ExportOutput, save_export_image};
    let dir = tempfile::tempdir().unwrap();
    let photo = dir.path().join("offline.jpg");
    fs::write(&photo, b"a photo").unwrap();
    let original = crate::original::Original::begin(&photo).unwrap();
    fs::remove_file(&photo).unwrap();
    let save = |name: &str, original| {
        let path = dir.path().join(name);
        let saved = save_export_image(
            image::DynamicImage::new_rgb8(4, 4),
            &photo.to_string_lossy(),
            &settings(),
            true,
            &ExportOutput {
                path: &path,
                format: "jpg",
                exif_sidecar: &|| None,
                catalog: &|| None,
                write: &|path, _, encoded| crate::output::write_new_export(path, encoded),
                enlarger: None,
                provenance: None,
                source_generated: false,
                original,
            },
        );
        (saved, path.exists())
    };
    assert_eq!(save("rendered.jpg", None), (Ok(()), true));
    let (refused, written) = save("exported.jpg", Some(&original));
    assert!(refused.unwrap_err().contains(GONE));
    assert!(!written);
}
