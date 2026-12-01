//! Shift Capture Time: correct a camera clock for the selected photographs
//! of a session or catalog (`rawtonic_catalog::capture_time`). Three steps,
//! each a command: `capture_time_preview` reads the selection's times
//! (writes nothing), `capture_time_plan` works out one shift's result
//! (writes nothing), `capture_time_apply` writes the planned corrections to
//! the library that owned them when previewed, all or none, then the EXIF
//! map of each photograph's editor state (its `.rrdata`) through the
//! sidecar path every EXIF edit takes. Camera files and file times are
//! never written.
use crate::file_management::parse_virtual_path;
use rawtonic_catalog::Library;
use rawtonic_catalog::capture_time::{
    CaptureChange, CaptureTime, Shift, ShiftField, ShiftParts, TimeError,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// One photograph (base asset) of a selection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewItem {
    pub asset_id: String,
    /// Its path as selected (the first of its virtual copies selected).
    pub path: String,
    /// Make and model as one name; empty when the file says none.
    pub camera: String,
    /// What its file says (`None`: offline so not read, a time this library
    /// cannot use, or none: `dateless`).
    pub source: Option<CaptureTime>,
    /// Its correction, if it has one.
    pub corrected: Option<CaptureTime>,
    /// Its file was read and states no capture time (a date-less scan):
    /// without its correction it has none.
    #[serde(default)]
    pub dateless: bool,
}

impl PreviewItem {
    /// The time it has now: its correction, else its file's.
    fn current(&self) -> Option<&CaptureTime> {
        self.corrected.as_ref().or(self.source.as_ref())
    }
}

/// Why a selected photograph is left out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Excluded {
    /// Not in a session or catalog (v1 corrects managed photographs only).
    NotInLibrary,
    /// In another library than the selection's first photograph.
    OtherLibrary,
    /// Its file is not there to read its time from.
    Offline,
    /// Its file has no capture time (or an unusable one).
    NoCaptureTime,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExcludedPhoto {
    pub path: String,
    pub reason: Excluded,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CapturePreview {
    /// The library that owns the photographs (`None`: none does).
    pub library: Option<String>,
    pub items: Vec<PreviewItem>,
    pub excluded: Vec<ExcludedPhoto>,
}

/// What a file says about its capture time.
enum Stated {
    /// Its date fields as the camera wrote them, and its camera.
    Time(CaptureTime, String),
    /// None: its header was read and states none (a file date or import
    /// time is no capture time).
    Nothing,
    /// One this library cannot use, or none known: the file could not be
    /// read (`read_capture` then falls back to a file date as well).
    Unusable,
}

fn stated_time(path: &Path) -> Stated {
    let capture = rawtonic_ingest::capture::read_capture(path);
    use rawtonic_naming::DateSource;
    if matches!(capture.date_source, DateSource::Modified | DateSource::Now) {
        // Only a header read through says the file has no time: an
        // unreadable file must never lose its correction to a reset.
        let read = rawtonic_ingest::capture::capture_facts(path);
        return match read {
            Some(facts) if facts.captured.is_none() => Stated::Nothing,
            _ => Stated::Unusable,
        };
    }
    let Some(captured) = capture.captured else {
        return Stated::Unusable;
    };
    let local = captured.strftime("%Y-%m-%d %H:%M:%S").to_string();
    match CaptureTime::new(&local, capture.subsec.as_deref(), capture.offset.as_deref()) {
        Ok(time) => Stated::Time(time, capture.camera().unwrap_or_default()),
        Err(_) => Stated::Unusable,
    }
}

/// The selection's photographs: virtual copies of one photograph once, each
/// with what its file says and its correction, in `library` (the first
/// managed photograph's).
fn preview(paths: &[String]) -> CapturePreview {
    let mut result = CapturePreview::default();
    let mut libraries: HashMap<PathBuf, Option<Library>> = HashMap::new();
    let mut seen = std::collections::HashSet::new();
    for path in paths {
        let (source, _) = parse_virtual_path(path);
        let excluded = |reason| ExcludedPhoto {
            path: path.clone(),
            reason,
        };
        let Some(directory) = crate::session_bridge::library_dir_for(&source) else {
            result.excluded.push(excluded(Excluded::NotInLibrary));
            continue;
        };
        let owner = directory.to_string_lossy().into_owned();
        match &result.library {
            Some(library) if *library != owner => {
                result.excluded.push(excluded(Excluded::OtherLibrary));
                continue;
            }
            Some(_) => {}
            None => result.library = Some(owner),
        }
        let lib = libraries
            .entry(directory.clone())
            .or_insert_with(|| Library::open(&directory).ok());
        let Some(asset) = lib
            .as_ref()
            .and_then(|lib| lib.asset_at(&source).ok().flatten())
        else {
            result.excluded.push(excluded(Excluded::NotInLibrary));
            continue;
        };
        if !seen.insert(asset.id.clone()) {
            continue;
        }
        let corrected = lib
            .as_ref()
            .and_then(|lib| lib.capture_override(&asset.id).ok().flatten());
        let online = source.is_file();
        let stated = online.then(|| stated_time(&source));
        let dateless = matches!(stated, Some(Stated::Nothing));
        let read = match stated {
            Some(Stated::Time(time, camera)) => Some((time, camera)),
            _ => None,
        };
        if read.is_none() && corrected.is_none() {
            let reason = if online {
                Excluded::NoCaptureTime
            } else {
                Excluded::Offline
            };
            result.excluded.push(excluded(reason));
            continue;
        }
        let (source_time, camera) = match read {
            Some((time, camera)) => (Some(time), camera),
            None => (None, String::new()),
        };
        result.items.push(PreviewItem {
            asset_id: asset.id,
            path: path.clone(),
            camera,
            source: source_time,
            corrected,
            dateless,
        });
    }
    result
}

#[tauri::command]
pub async fn capture_time_preview(paths: Vec<String>) -> Result<CapturePreview, String> {
    tauri::async_runtime::spawn_blocking(move || preview(&paths))
        .await
        .map_err(|e| format!("Task failed: {e}"))
}

/// What a plan does.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind"
)]
pub enum PlanRequest {
    /// Every photograph by one signed shift.
    Shift { parts: ShiftParts },
    /// The shift that sets photograph `asset_id` to `corrected` (local wall
    /// time, optional fraction), for every photograph.
    Reference { asset_id: String, corrected: String },
    /// Every corrected photograph back to its file's time.
    Reset,
}

/// One photograph's planned change, which `capture_time_apply` writes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlannedChange {
    pub asset_id: String,
    pub path: String,
    /// Its correction now (what the library must still have).
    pub expected: Option<CaptureTime>,
    /// Its correction after (`None`: its file's time).
    pub new: Option<CaptureTime>,
    /// Its time before and after (`new`, else its file's): what its EXIF
    /// map has and takes (`None`: no time, a date-less scan without its
    /// correction).
    pub before: Option<CaptureTime>,
    pub after: Option<CaptureTime>,
}

impl PlannedChange {
    /// The change that takes it back.
    fn reversed(&self) -> Self {
        Self {
            asset_id: self.asset_id.clone(),
            path: self.path.clone(),
            expected: self.new.clone(),
            new: self.expected.clone(),
            before: self.after.clone(),
            after: self.before.clone(),
        }
    }
}

/// Why a plan cannot be applied.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum PlanError {
    /// A part of the shift cannot be read.
    Field { field: ShiftField },
    /// The corrected reference time cannot be read.
    Reference { problem: TimeError },
    /// The reference photograph is not among the selection's.
    NoReference,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    /// The shift every photograph moves by (none for a reset).
    pub shift: Option<ShiftParts>,
    pub error: Option<PlanError>,
    pub changes: Vec<PlannedChange>,
    /// Those the shift would take out of range: Apply is refused while any is.
    pub out_of_range: Vec<String>,
    /// Earliest and latest time of the planned photographs, before and after.
    pub before_range: Option<(CaptureTime, CaptureTime)>,
    pub after_range: Option<(CaptureTime, CaptureTime)>,
}

fn range<'a>(times: impl Iterator<Item = &'a CaptureTime>) -> Option<(CaptureTime, CaptureTime)> {
    // Same-width text: the order of the text is the order of the times.
    let key = |t: &CaptureTime| format!("{}.{:0<9}", t.local, t.subsec.as_deref().unwrap_or(""));
    let mut sorted: Vec<&CaptureTime> = times.collect();
    sorted.sort_by_cached_key(|t| key(t));
    Some(((*sorted.first()?).clone(), (*sorted.last()?).clone()))
}

fn plan(items: &[PreviewItem], request: &PlanRequest) -> Plan {
    let mut plan = Plan::default();
    let shift = match request {
        PlanRequest::Reset => None,
        PlanRequest::Shift { parts } => match Shift::from_parts(parts) {
            Ok(shift) => Some(shift),
            Err(field) => {
                plan.error = Some(PlanError::Field { field });
                return plan;
            }
        },
        PlanRequest::Reference {
            asset_id,
            corrected,
        } => {
            let Some(reference) = items
                .iter()
                .find(|item| item.asset_id == *asset_id)
                .and_then(PreviewItem::current)
            else {
                plan.error = Some(PlanError::NoReference);
                return plan;
            };
            match reference.shift_to(corrected) {
                Ok(shift) => Some(shift),
                Err(problem) => {
                    plan.error = Some(PlanError::Reference { problem });
                    return plan;
                }
            }
        }
    };
    plan.shift = shift.map(|s| s.parts());
    for item in items {
        let Some(current) = item.current() else {
            continue;
        };
        let after = match &shift {
            None if item.corrected.is_none() => continue,
            None => match &item.source {
                Some(source) => Some(source.clone()),
                // A date-less scan goes back to no time at all.
                None if item.dateless => None,
                // Offline: its file's time cannot be read to go back to.
                None => continue,
            },
            Some(shift) if shift.is_zero() => continue,
            Some(shift) => match current.shifted(shift) {
                Ok(after) => Some(after),
                Err(_) => {
                    plan.out_of_range.push(item.path.clone());
                    continue;
                }
            },
        };
        plan.changes.push(PlannedChange {
            asset_id: item.asset_id.clone(),
            path: item.path.clone(),
            expected: item.corrected.clone(),
            // Back on its file's time: no correction left to keep.
            new: after
                .clone()
                .filter(|after| item.source.as_ref() != Some(after)),
            before: Some(current.clone()),
            after,
        });
    }
    if !plan.out_of_range.is_empty() {
        plan.changes.clear();
        return plan;
    }
    plan.before_range = range(plan.changes.iter().filter_map(|c| c.before.as_ref()));
    plan.after_range = range(plan.changes.iter().filter_map(|c| c.after.as_ref()));
    plan
}

#[tauri::command]
pub fn capture_time_plan(items: Vec<PreviewItem>, request: PlanRequest) -> Plan {
    plan(&items, &request)
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Applied {
    /// Photographs whose correction changed since the plan: nothing was
    /// written; plan again.
    pub conflicts: Vec<String>,
    /// Photographs corrected whose `.rrdata` could not be written (the
    /// library has the correction; Try again writes it).
    pub failed: Vec<String>,
    /// What takes the written changes back (the undo step).
    pub undo: Vec<PlannedChange>,
}

/// The EXIF fields `time` sets in a photograph's editor state (an empty
/// value removes one, `update_exif_of`; no time removes all three).
fn exif_updates(time: Option<&CaptureTime>) -> HashMap<String, String> {
    let Some(time) = time else {
        return [
            "DateTimeOriginal",
            "SubSecTimeOriginal",
            "OffsetTimeOriginal",
        ]
        .into_iter()
        .map(|key| (key.to_string(), String::new()))
        .collect();
    };
    time.exif_fields()
        .into_iter()
        .map(|(key, value)| (key.to_string(), value.unwrap_or_default()))
        .collect()
}

/// Brings a photograph's editor-state EXIF (its `.rrdata`, which display
/// and export read) to its capture time after the library's correction
/// changed outside Shift Capture Time (Use XMP and its undo): `now`, or the
/// time its file states when the correction is gone (none for a file read
/// that states none: a date-less scan). Nothing for an offline photograph
/// when the correction is gone or it has no EXIF map, or a file with a
/// time this library cannot use. Written as a photograph of `library`.
pub(crate) fn follow_correction(
    library: &Path,
    source: &Path,
    now: Option<&CaptureTime>,
) -> Result<(), String> {
    if crate::exif_processing::read_rrexif_sidecar(source).is_none() && !source.is_file() {
        return Ok(());
    }
    let time = match now {
        Some(time) => Some(time.clone()),
        None if !source.is_file() => return Ok(()),
        None => match stated_time(source) {
            Stated::Time(time, _) => Some(time),
            Stated::Nothing => None,
            Stated::Unusable => return Ok(()),
        },
    };
    let owner = library.to_string_lossy().into_owned();
    crate::session_bridge::with_culling_owner(Some(&owner), || {
        crate::file_management::update_exif_of(
            &source.to_string_lossy(),
            &exif_updates(time.as_ref()),
        )
    })
}

fn apply(library: &Path, changes: &[PlannedChange]) -> Result<Applied, String> {
    let lib = Library::open(library)
        .map_err(|e| format!("The library {} cannot be read: {e:#}", library.display()))?;
    let written: Vec<CaptureChange> = changes
        .iter()
        .map(|change| CaptureChange {
            asset_id: change.asset_id.clone(),
            expected: change.expected.clone(),
            new: change.new.clone(),
        })
        .collect();
    let conflicts = lib
        .set_capture_times(&written)
        .map_err(|e| format!("{e:#}"))?;
    if !conflicts.is_empty() {
        return Ok(Applied {
            conflicts: changes
                .iter()
                .filter(|c| conflicts.contains(&c.asset_id))
                .map(|c| c.path.clone())
                .collect(),
            ..Applied::default()
        });
    }
    drop(lib);
    let owner = library.to_string_lossy().into_owned();
    let mut failed = Vec::new();
    crate::session_bridge::with_culling_owner(Some(&owner), || {
        for change in changes {
            let (source, _) = parse_virtual_path(&change.path);
            let source = source.to_string_lossy().into_owned();
            // Offline without an EXIF map: there is nothing beside the
            // file to write, and a map of dates alone would hide the
            // camera's other fields. The library's correction holds.
            if crate::exif_processing::read_rrexif_sidecar(Path::new(&source)).is_none()
                && !Path::new(&source).is_file()
            {
                continue;
            }
            if let Err(e) = crate::file_management::update_exif_of(
                &source,
                &exif_updates(change.after.as_ref()),
            ) {
                log::warn!("Capture time corrected in the library; sidecar not written: {e}");
                failed.push(change.path.clone());
            }
        }
    });
    // The XMP sidecars carry the correction too (`capture_time::capture_write`).
    // The editor-sidecar writes above sync them already; the others (no
    // `.rrdata` written) follow here. Offline ones stay pending.
    let sources: Vec<PathBuf> = changes
        .iter()
        .map(|change| parse_virtual_path(&change.path).0)
        .collect();
    match Library::open(library) {
        Ok(lib) => {
            if let Err(e) = lib.write_pending_xmp_of(Some(&sources)) {
                log::warn!("Capture time corrected in the library; XMP pending: {e}");
            }
        }
        Err(e) => log::warn!("Capture time corrected in the library; XMP pending: {e}"),
    }
    Ok(Applied {
        conflicts: Vec::new(),
        failed,
        undo: changes.iter().map(PlannedChange::reversed).collect(),
    })
}

/// Writes `changes` (a plan's, or an undo step's) to `library`, the library
/// that owned the photographs when they were previewed, whichever is open
/// now. Returns the changes that take them back (the undo step).
#[tauri::command]
pub async fn capture_time_apply(
    library: String,
    changes: Vec<PlannedChange>,
) -> Result<Applied, String> {
    tauri::async_runtime::spawn_blocking(move || apply(Path::new(&library), &changes))
        .await
        .map_err(|e| format!("Task failed: {e}"))?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(local: &str, subsec: Option<&str>) -> CaptureTime {
        CaptureTime::new(local, subsec, Some("+01:00")).unwrap()
    }

    fn item(id: &str, source: Option<CaptureTime>, corrected: Option<CaptureTime>) -> PreviewItem {
        PreviewItem {
            asset_id: id.into(),
            path: format!("/job/Capture/{id}.ARW"),
            camera: "Camera".into(),
            source,
            corrected,
            dateless: false,
        }
    }

    fn hours(negative: bool, h: &str) -> PlanRequest {
        PlanRequest::Shift {
            parts: ShiftParts {
                negative,
                hours: h.into(),
                ..Default::default()
            },
        }
    }

    #[test]
    fn a_shift_moves_every_photograph_from_its_current_time() {
        let items = [
            item("a", Some(at("2026-10-30 12:00:00", Some("1"))), None),
            item(
                "b",
                Some(at("2026-10-30 12:00:00", None)),
                Some(at("2026-10-30 13:00:00", None)),
            ),
        ];
        let plan = plan(&items, &hours(false, "1"));
        assert_eq!(plan.error, None);
        assert_eq!(plan.changes.len(), 2);
        assert_eq!(
            plan.changes[0].after,
            Some(at("2026-10-30 13:00:00", Some("1")))
        );
        assert_eq!(plan.changes[0].expected, None);
        // +1 h again from its corrected time, not from the file's.
        assert_eq!(plan.changes[1].after, Some(at("2026-10-30 14:00:00", None)));
        assert_eq!(
            plan.changes[1].expected,
            Some(at("2026-10-30 13:00:00", None))
        );
        assert_eq!(
            plan.before_range,
            Some((
                at("2026-10-30 12:00:00", Some("1")),
                at("2026-10-30 13:00:00", None)
            ))
        );
    }

    #[test]
    fn a_shift_back_to_the_file_s_time_leaves_no_correction() {
        let items = [item(
            "a",
            Some(at("2026-10-30 12:00:00", None)),
            Some(at("2026-10-30 13:00:00", None)),
        )];
        let plan = plan(&items, &hours(true, "1"));
        assert_eq!(plan.changes[0].new, None);
        assert_eq!(plan.changes[0].after, Some(at("2026-10-30 12:00:00", None)));
    }

    #[test]
    fn a_reference_time_shifts_all_by_its_difference() {
        let items = [
            item("a", Some(at("2026-10-30 12:00:00", Some("5"))), None),
            item("b", Some(at("2026-10-30 12:30:00", Some("7"))), None),
        ];
        let request = PlanRequest::Reference {
            asset_id: "b".into(),
            corrected: "2026-10-30 10:30:00".into(),
        };
        let plan = plan(&items, &request);
        assert_eq!(plan.shift.as_ref().unwrap().hours, "2");
        assert!(plan.shift.as_ref().unwrap().negative);
        assert_eq!(
            plan.changes[0].after,
            Some(at("2026-10-30 10:00:00", Some("5")))
        );
        assert_eq!(
            plan.changes[1].after,
            Some(at("2026-10-30 10:30:00", Some("7")))
        );
        let bad = PlanRequest::Reference {
            asset_id: "b".into(),
            corrected: "30.10.2026".into(),
        };
        assert_eq!(
            super::plan(&items, &bad).error,
            Some(PlanError::Reference {
                problem: TimeError::Invalid
            })
        );
    }

    #[test]
    fn a_zero_shift_plans_nothing_and_out_of_range_blocks_all() {
        let items = [
            item("a", Some(at("2026-10-30 12:00:00", None)), None),
            item("b", Some(at("0001-01-01 00:30:00", None)), None),
        ];
        assert!(plan(&items, &hours(false, "0")).changes.is_empty());
        let blocked = plan(&items, &hours(true, "1"));
        assert!(blocked.changes.is_empty());
        assert_eq!(blocked.out_of_range, ["/job/Capture/b.ARW"]);
        let bad = PlanRequest::Shift {
            parts: ShiftParts {
                minutes: "1.5".into(),
                ..Default::default()
            },
        };
        assert_eq!(
            plan(&items, &bad).error,
            Some(PlanError::Field {
                field: ShiftField::Minutes
            })
        );
    }

    #[test]
    fn reset_takes_corrected_photographs_back_unless_offline() {
        let items = [
            item("a", Some(at("2026-10-30 12:00:00", None)), None),
            item(
                "b",
                Some(at("2026-10-30 12:00:00", Some("3"))),
                Some(at("2026-10-30 15:00:00", Some("3"))),
            ),
            item("c", None, Some(at("2026-10-30 15:00:00", None))),
        ];
        let plan = plan(&items, &PlanRequest::Reset);
        assert_eq!(plan.changes.len(), 1);
        assert_eq!(plan.changes[0].asset_id, "b");
        assert_eq!(plan.changes[0].new, None);
        assert_eq!(
            plan.changes[0].after,
            Some(at("2026-10-30 12:00:00", Some("3")))
        );
    }

    /// A scan in a session's Capture folder whose file states no capture
    /// time, its facts read, with the capture time a Capture One import
    /// gave it (`library_import::import_photo`).
    fn imported_scan(lib: &Library, name: &str, imported: &str) -> (PathBuf, String) {
        let path = lib.directory.join("Capture").join(name);
        image::DynamicImage::ImageRgb8(image::RgbImage::new(8, 6))
            .save(&path)
            .unwrap();
        let id = lib.add_asset(&path).unwrap().id;
        let facts = rawtonic_ingest::capture::capture_facts(&path).unwrap();
        assert_eq!(facts.captured, None, "a date-less scan");
        lib.import_wall_capture_time_with_facts(
            &id,
            &rawtonic_metadata::XmpDateTime::parse(imported).unwrap(),
            Some(&facts),
        )
        .unwrap();
        assert!(lib.capture_override(&id).unwrap().is_some());
        (path, id)
    }

    #[test]
    fn reset_takes_a_date_less_scan_back_to_no_time() {
        use rawtonic_catalog::Mode;
        let temp = tempfile::tempdir().unwrap();
        let lib = Library::create(&temp.path().join("Job"), "Job", Mode::Session).unwrap();
        let (scan, scan_id) = imported_scan(&lib, "Scan.jpg", "1987-06-05T04:03:02");
        let camera = camera_jpeg(&lib, "B.jpg", "2026:10:30 23:45:00");
        let camera_id = lib.add_asset(&camera).unwrap().id;
        let hash = sha256(&scan);
        let selection = [&scan, &camera].map(|p| p.to_string_lossy().into_owned());

        // The camera photograph gets a correction too: a mixed selection.
        let found = preview(&selection[1..]);
        let library = PathBuf::from(found.library.clone().unwrap());
        let shifted = plan(&found.items, &hours(false, "1"));
        assert!(
            apply(&library, &shifted.changes)
                .unwrap()
                .conflicts
                .is_empty()
        );
        // The scan's imported time, moved by an hour and back with Shift
        // Capture Time: its `.rrdata` carries it then, as after any edit
        // of its time.
        let found = preview(&selection[..1]);
        assert!(found.items[0].dateless && found.items[0].source.is_none());
        let there = plan(&found.items, &hours(false, "1"));
        assert!(
            apply(&library, &there.changes)
                .unwrap()
                .conflicts
                .is_empty()
        );
        let found = preview(&selection[..1]);
        let back = plan(&found.items, &hours(true, "1"));
        assert_eq!(
            back.changes[0].after.as_ref().unwrap().local,
            "1987-06-05 04:03:02"
        );
        assert!(apply(&library, &back.changes).unwrap().conflicts.is_empty());
        let shown = || crate::exif_processing::read_rrexif_sidecar(&scan).unwrap_or_default();
        assert_eq!(shown()["DateTimeOriginal"], "1987-06-05 04:03:02");

        // Reset on both: Apply has two to write, the scan back to no time.
        let found = preview(&selection);
        assert_eq!(found.items.len(), 2, "{:?}", found.excluded);
        let reset = plan(&found.items, &PlanRequest::Reset);
        assert_eq!(reset.changes.len(), 2);
        let scan_change = reset
            .changes
            .iter()
            .find(|c| c.asset_id == scan_id)
            .unwrap();
        assert_eq!(scan_change.new, None);
        assert_eq!(scan_change.after, None);
        let applied = apply(&library, &reset.changes).unwrap();
        assert!(applied.conflicts.is_empty() && applied.failed.is_empty());
        let lib = Library::open(&library).unwrap();
        assert_eq!(lib.capture_override(&scan_id).unwrap(), None);
        assert_eq!(lib.capture_override(&camera_id).unwrap(), None);
        // What the app shows and exports of the scan has no capture time.
        assert!(!shown().contains_key("DateTimeOriginal"), "{:?}", shown());
        let stated = std::fs::read_to_string(scan.with_extension("xmp"))
            .ok()
            .and_then(|text| rawtonic_metadata::read_capture_time(&text).unwrap());
        assert_eq!(stated, None, "the XMP date written is removed");
        let pinned = crate::export_processing::pin_photos(
            std::slice::from_ref(&selection[0]),
            None,
            None,
            None,
        )
        .unwrap();
        assert!(pinned[0].capture.is_none());
        // Nothing left to reset; Undo brings the imported time back.
        let found = preview(&selection[..1]);
        assert!(found.items.is_empty(), "a scan without a time is left out");
        let undone = apply(&library, &applied.undo).unwrap();
        assert!(undone.conflicts.is_empty());
        assert_eq!(
            lib.capture_override(&scan_id).unwrap().unwrap().local,
            "1987-06-05 04:03:02"
        );
        assert_eq!(shown()["DateTimeOriginal"], "1987-06-05 04:03:02");
        assert_eq!(sha256(&scan), hash, "the scan file is never written");
    }

    #[test]
    fn use_xmp_gives_a_date_less_scan_the_sidecar_s_time() {
        use crate::xmp_review::{XmpChoice, session_xmp_resolve, session_xmp_undo};
        use tauri::async_runtime::block_on;
        let temp = tempfile::tempdir().unwrap();
        let lib = Library::create(
            &temp.path().join("Job"),
            "Job",
            rawtonic_catalog::Mode::Session,
        )
        .unwrap();
        let (scan, id) = imported_scan(&lib, "Scan.jpg", "1987-06-05T04:03:02");
        let imported = lib.capture_override(&id).unwrap();
        lib.sync_xmp(&id).unwrap();
        // Another editor sets another date in the sidecar.
        let xmp = scan.with_extension("xmp");
        let text = std::fs::read_to_string(&xmp).unwrap();
        let other = text.replace("1987-06-05T04:03:02", "1991-02-03T10:20:30");
        assert_ne!(other, text);
        std::fs::write(&xmp, other).unwrap();
        assert!(lib.sync_xmp(&id).is_err(), "a conflict");

        let scan_path = scan.to_string_lossy().into_owned();
        let directory = lib.directory.to_string_lossy().into_owned();
        let report = block_on(session_xmp_resolve(
            directory.clone(),
            vec![scan_path.clone()],
            XmpChoice::Xmp,
        ))
        .unwrap();
        assert_eq!(report.read, std::slice::from_ref(&scan_path));
        // The sidecar's time wins over the imported one, and stays there.
        let chosen = lib.capture_override(&id).unwrap().unwrap();
        assert_eq!(chosen.local, "1991-02-03 10:20:30");
        let stated = |path: &Path| {
            rawtonic_metadata::read_capture_time(&std::fs::read_to_string(path).unwrap())
                .unwrap()
                .unwrap()
                .to_xmp()
        };
        assert!(
            stated(&xmp).starts_with("1991-02-03T10:20:30"),
            "{}",
            stated(&xmp)
        );
        let shown = || crate::exif_processing::read_rrexif_sidecar(&scan).unwrap();
        assert_eq!(shown()["DateTimeOriginal"], "1991-02-03 10:20:30");

        // Its undo brings the imported time back.
        let undone = block_on(session_xmp_undo(directory, report.undo.clone())).unwrap();
        assert!(undone.failed.is_empty(), "{:?}", undone.failed);
        assert_eq!(lib.capture_override(&id).unwrap(), imported);
        assert_eq!(shown()["DateTimeOriginal"], "1987-06-05 04:03:02");
    }

    #[test]
    fn use_xmp_keeps_the_fraction_and_offset_a_sidecar_adds() {
        use crate::xmp_review::{XmpChoice, session_xmp_resolve};
        let temp = tempfile::tempdir().unwrap();
        let lib = Library::create(
            &temp.path().join("Job"),
            "Job",
            rawtonic_catalog::Mode::Session,
        )
        .unwrap();
        let (scan, id) = imported_scan(&lib, "Scan.jpg", "1987-06-05T04:03:02");
        lib.sync_xmp(&id).unwrap();
        // Another editor adds a fraction and an offset to the same second.
        let xmp = scan.with_extension("xmp");
        let text = std::fs::read_to_string(&xmp).unwrap();
        let more = text.replace("1987-06-05T04:03:02", "1987-06-05T04:03:02.5+02:00");
        assert_ne!(more, text);
        std::fs::write(&xmp, more).unwrap();
        assert!(lib.sync_xmp(&id).is_err(), "a conflict");
        let report = tauri::async_runtime::block_on(session_xmp_resolve(
            lib.directory.to_string_lossy().into_owned(),
            vec![scan.to_string_lossy().into_owned()],
            XmpChoice::Xmp,
        ))
        .unwrap();
        assert_eq!(report.read.len(), 1);
        assert_eq!(
            lib.capture_override(&id).unwrap(),
            Some(CaptureTime::new("1987-06-05 04:03:02", Some("5"), Some("+02:00")).unwrap())
        );
        // The sidecar keeps them; so do the app and its exports.
        lib.sync_xmp(&id).unwrap();
        let stated = rawtonic_metadata::read_capture_time(&std::fs::read_to_string(&xmp).unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(stated.to_xmp(), "1987-06-05T04:03:02.5+02:00");
        let shown = crate::exif_processing::read_rrexif_sidecar(&scan).unwrap();
        assert_eq!(shown["SubSecTimeOriginal"], "5");
        assert_eq!(shown["OffsetTimeOriginal"], "+02:00");
    }

    /// The sidecar of `photo` (asset `id`) with `from` replaced by `to`
    /// by another editor, then Use XMP; the correction after.
    fn use_xmp_after_edit(
        lib: &Library,
        photo: &Path,
        id: &str,
        from: &str,
        to: &str,
    ) -> CaptureTime {
        use crate::xmp_review::{XmpChoice, session_xmp_resolve};
        lib.sync_xmp(id).unwrap();
        let xmp = photo.with_extension("xmp");
        let text = std::fs::read_to_string(&xmp).unwrap();
        let edited = text.replace(from, to);
        assert_ne!(edited, text);
        std::fs::write(&xmp, edited).unwrap();
        assert!(lib.sync_xmp(id).is_err(), "a conflict");
        let report = tauri::async_runtime::block_on(session_xmp_resolve(
            lib.directory.to_string_lossy().into_owned(),
            vec![photo.to_string_lossy().into_owned()],
            XmpChoice::Xmp,
        ))
        .unwrap();
        assert_eq!(report.read.len(), 1);
        lib.capture_override(id).unwrap().unwrap()
    }

    #[test]
    fn use_xmp_keeps_a_zero_fraction_and_an_offset_added_to_a_correction() {
        use rawtonic_catalog::CaptureFacts;
        let temp = tempfile::tempdir().unwrap();
        let lib = Library::create(
            &temp.path().join("Job"),
            "Job",
            rawtonic_catalog::Mode::Session,
        )
        .unwrap();
        // `.000` is a fraction stated, not none.
        let (scan, scan_id) = imported_scan(&lib, "Scan.jpg", "1987-06-05T04:03:02");
        let chosen = use_xmp_after_edit(
            &lib,
            &scan,
            &scan_id,
            "1987-06-05T04:03:02",
            "1987-06-05T04:03:02.000",
        );
        assert_eq!(chosen.subsec.as_deref(), Some("000"));

        // A file of whole seconds without an offset, corrected by +0.5 s;
        // another editor adds the offset: a correction with it, not the
        // file's time.
        let photo = camera_jpeg(&lib, "B.jpg", "2026:10:30 23:45:00");
        let id = lib.add_asset(&photo).unwrap().id;
        lib.record_facts(
            &id,
            &CaptureFacts {
                captured: Some("2026-10-30 23:45:00".into()),
                ..CaptureFacts::default()
            },
        )
        .unwrap();
        let half = CaptureTime::new("2026-10-30 23:45:00", Some("5"), None).unwrap();
        lib.set_capture_times(&[rawtonic_catalog::capture_time::CaptureChange {
            asset_id: id.clone(),
            expected: None,
            new: Some(half),
        }])
        .unwrap();
        let chosen = use_xmp_after_edit(
            &lib,
            &photo,
            &id,
            "2026-10-30T23:45:00.5",
            "2026-10-30T23:45:00.5+02:00",
        );
        assert_eq!(
            chosen,
            CaptureTime::new("2026-10-30 23:45:00", Some("5"), Some("+02:00")).unwrap()
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_file_that_cannot_be_read_is_never_date_less() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let lib = Library::create(
            &temp.path().join("Job"),
            "Job",
            rawtonic_catalog::Mode::Session,
        )
        .unwrap();
        let photo = camera_jpeg(&lib, "B.jpg", "2026:10:30 23:45:00");
        lib.add_asset(&photo).unwrap();
        let path = photo.to_string_lossy().into_owned();
        let found = preview(std::slice::from_ref(&path));
        let library = PathBuf::from(found.library.clone().unwrap());
        let shifted = plan(&found.items, &hours(false, "1"));
        assert!(
            apply(&library, &shifted.changes)
                .unwrap()
                .conflicts
                .is_empty()
        );
        // Its contents become unreadable; the folder entry stays.
        std::fs::set_permissions(&photo, std::fs::Permissions::from_mode(0o000)).unwrap();
        if std::fs::File::open(&photo).is_ok() {
            return; // Running as root: nothing is unreadable.
        }
        let found = preview(std::slice::from_ref(&path));
        std::fs::set_permissions(&photo, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(found.items.len(), 1);
        assert!(!found.items[0].dateless);
        // Reset cannot go back to a time it cannot read: nothing to apply.
        assert!(plan(&found.items, &PlanRequest::Reset).changes.is_empty());
    }

    /// A camera JPEG in a session's Capture folder, with its capture time,
    /// fraction and offset.
    fn camera_jpeg(lib: &Library, name: &str, local: &str) -> PathBuf {
        use little_exif::{exif_tag::ExifTag, metadata::Metadata};
        let path = lib.directory.join("Capture").join(name);
        image::DynamicImage::ImageRgb8(image::RgbImage::new(8, 6))
            .save(&path)
            .unwrap();
        let mut exif = Metadata::new();
        exif.set_tag(ExifTag::Make("Maker".into()));
        exif.set_tag(ExifTag::Model("Body".into()));
        exif.set_tag(ExifTag::DateTimeOriginal(local.into()));
        exif.set_tag(ExifTag::SubSecTimeOriginal("05".into()));
        exif.set_tag(ExifTag::OffsetTimeOriginal("+02:00".into()));
        exif.write_to_file(&path).unwrap();
        path
    }

    fn sha256(path: &Path) -> String {
        rawtonic_fs::sha256_hex(std::fs::read(path).unwrap())
    }

    #[test]
    fn applying_corrects_library_sidecar_and_export_but_never_the_file() {
        use rawtonic_catalog::{CaptureFacts, Mode};
        let temp = tempfile::tempdir().unwrap();
        let lib = Library::create(&temp.path().join("Job"), "Job", Mode::Session).unwrap();
        let a = camera_jpeg(&lib, "A.jpg", "2026:10:30 23:30:00");
        let b = camera_jpeg(&lib, "B.jpg", "2026:10:30 23:45:00");
        let ids: Vec<String> = [&a, &b]
            .iter()
            .map(|p| lib.add_asset(p).unwrap().id)
            .collect();
        let hashes = [sha256(&a), sha256(&b)];
        let a_path = a.to_string_lossy().into_owned();
        let selection = vec![
            a_path.clone(),
            format!("{a_path}?vc=copy1"),
            b.to_string_lossy().into_owned(),
            temp.path()
                .join("elsewhere.jpg")
                .to_string_lossy()
                .into_owned(),
        ];

        let found = preview(&selection);
        assert_eq!(found.items.len(), 2, "a virtual copy counts once");
        assert_eq!(found.excluded.len(), 1);
        assert_eq!(found.excluded[0].reason, Excluded::NotInLibrary);
        assert_eq!(found.items[0].camera, "Maker Body");
        assert_eq!(
            found.items[0].source,
            Some(CaptureTime::new("2026-10-30 23:30:00", Some("05"), Some("+02:00")).unwrap())
        );
        let library = PathBuf::from(found.library.clone().unwrap());

        // Only B: A stays as it was.
        let request = hours(false, "1");
        let planned = plan(&found.items[1..], &request);
        let applied = apply(&library, &planned.changes).unwrap();
        assert!(applied.conflicts.is_empty() && applied.failed.is_empty());
        let lib = Library::open(&library).unwrap();
        let corrected = lib.capture_override(&ids[1]).unwrap().unwrap();
        assert_eq!(corrected.local, "2026-10-31 00:45:00");
        assert_eq!(lib.capture_override(&ids[0]).unwrap(), None);

        // The facts pass rereads the file: the correction holds.
        lib.record_facts(
            &ids[1],
            &CaptureFacts {
                captured: Some("2026-10-30 23:45:00".into()),
                ..CaptureFacts::default()
            },
        )
        .unwrap();
        assert_eq!(
            lib.capture_override(&ids[1]).unwrap(),
            Some(corrected.clone())
        );

        // The .rrdata beside B and what the app reads carry it.
        let shown = crate::exif_processing::read_rrexif_sidecar(&b).unwrap();
        assert_eq!(shown["DateTimeOriginal"], "2026-10-31 00:45:00");
        assert_eq!(shown["SubSecTimeOriginal"], "05");
        assert_eq!(shown["OffsetTimeOriginal"], "+02:00");
        assert_eq!(shown["Make"], "Maker", "the camera's other fields stay");
        let written = std::fs::read_to_string(b.with_file_name("B.jpg.rrdata")).unwrap();
        assert!(written.contains("2026-10-31 00:45:00"), "{written}");
        // So does its XMP sidecar, for other editors; A gets none.
        let stated = |photo: &Path| {
            std::fs::read_to_string(photo.with_extension("xmp"))
                .ok()
                .and_then(|text| rawtonic_metadata::read_capture_time(&text).unwrap())
                .map(|time| time.to_xmp())
        };
        assert_eq!(stated(&b).as_deref(), Some("2026-10-31T00:45:00.05+02:00"));
        assert!(!a.with_extension("xmp").exists());

        // A decode keeps the file's EXIF (also cached): what the app shows
        // of it takes the correction.
        let decoded = crate::exif_processing::read_exif_data(
            &b.to_string_lossy(),
            &std::fs::read(&b).unwrap(),
        );
        assert_eq!(
            crate::session_bridge::with_capture_override(&b, decoded.clone())["DateTimeOriginal"],
            "2026-10-31 00:45:00"
        );

        // An export pins the corrected time for its EXIF and its names.
        let pinned = crate::export_processing::pin_photos(
            &[b.to_string_lossy().into_owned()],
            None,
            None,
            None,
        )
        .unwrap();
        let exif = pinned[0].exif(&b).unwrap();
        assert_eq!(exif["DateTimeOriginal"], "2026-10-31 00:45:00");
        assert!(exif.contains_key(crate::exif_processing::CAPTURE_CORRECTED));
        let date = pinned[0]
            .capture_date(&b)
            .to_zoned_datetime(rawtonic_runtime::local_time::zone());
        assert_eq!((date.day(), date.hour(), date.minute()), (31, 0, 45));
        let untouched =
            crate::export_processing::pin_photos(std::slice::from_ref(&a_path), None, None, None)
                .unwrap();
        assert!(untouched[0].capture.is_none());

        // A plan made before the correction conflicts and writes nothing.
        let stale = apply(&library, &planned.changes).unwrap();
        assert_eq!(stale.conflicts, [b.to_string_lossy().into_owned()]);
        assert_eq!(lib.capture_override(&ids[1]).unwrap(), Some(corrected));

        // Undo takes it back to the file's time, sidecar included.
        let undone = apply(&library, &applied.undo).unwrap();
        assert!(undone.conflicts.is_empty());
        assert_eq!(lib.capture_override(&ids[1]).unwrap(), None);
        // The sidecar keeps no capture time then (SCW1): the photograph
        // shows the file's own, as it reads it.
        let shown = crate::exif_processing::read_rrexif_sidecar(&b).unwrap();
        assert_eq!(shown["DateTimeOriginal"], "2026:10:30 23:45:00");
        assert_eq!(shown["SubSecTimeOriginal"], "05");
        let written = std::fs::read_to_string(b.with_file_name("B.jpg.rrdata")).unwrap();
        assert!(!written.contains("DateTimeOriginal"), "{written}");
        assert_eq!(stated(&b), None, "the XMP dates written are removed");

        // A decode cached while it was corrected shows the camera's time again.
        let mut cached = decoded.clone();
        cached.insert("DateTimeOriginal".into(), "2026-10-31 00:45:00".into());
        let shown = crate::session_bridge::with_capture_override(&b, cached);
        assert_eq!(shown["DateTimeOriginal"], "2026:10:30 23:45:00");
        assert_eq!(shown["SubSecTimeOriginal"], "05");
        assert_eq!(shown["OffsetTimeOriginal"], "+02:00");

        // The camera files were never written.
        assert_eq!([sha256(&a), sha256(&b)], hashes);
    }

    #[test]
    fn use_xmp_brings_what_the_photograph_shows_to_the_sidecar_s_time() {
        use crate::xmp_review::{XmpChoice, session_xmp_resolve, session_xmp_undo};
        use tauri::async_runtime::block_on;
        let temp = tempfile::tempdir().unwrap();
        let lib = Library::create(
            &temp.path().join("Job"),
            "Job",
            rawtonic_catalog::Mode::Session,
        )
        .unwrap();
        let b = camera_jpeg(&lib, "B.jpg", "2026:10:30 23:45:00");
        let id = lib.add_asset(&b).unwrap().id;
        // The facts pass reads the file's time (fraction and offset too).
        let facts = rawtonic_ingest::capture::capture_facts(&b).unwrap();
        assert_eq!(facts.captured_subsec.as_deref(), Some("05"));
        lib.record_facts(&id, &facts).unwrap();
        let hash = sha256(&b);
        let b_path = b.to_string_lossy().into_owned();
        let found = preview(std::slice::from_ref(&b_path));
        let library = PathBuf::from(found.library.clone().unwrap());
        let planned = plan(&found.items, &hours(false, "1"));
        assert!(
            apply(&library, &planned.changes)
                .unwrap()
                .conflicts
                .is_empty()
        );
        let corrected = lib.capture_override(&id).unwrap().unwrap();
        let shown = || crate::exif_processing::read_rrexif_sidecar(&b).unwrap();
        assert_eq!(shown()["DateTimeOriginal"], "2026-10-31 00:45:00");

        // Another editor puts the camera's time back into the sidecar.
        let xmp = b.with_extension("xmp");
        let text = std::fs::read_to_string(&xmp).unwrap();
        let back = text.replace(
            "2026-10-31T00:45:00.05+02:00",
            "2026-10-30T23:45:00.05+02:00",
        );
        assert_ne!(back, text);
        std::fs::write(&xmp, back).unwrap();
        assert!(lib.sync_xmp(&id).is_err(), "a conflict");

        // Use XMP: no correction, and the photograph shows (and exports)
        // the file's own time again.
        // Through the commands, as the session bar runs them (the library's
        // write lock held while the catalog works, not while the editor
        // sidecar is written).
        let directory = library.to_string_lossy().into_owned();
        let report = block_on(session_xmp_resolve(
            directory.clone(),
            vec![b_path.clone()],
            XmpChoice::Xmp,
        ))
        .unwrap();
        assert_eq!(report.read, std::slice::from_ref(&b_path));
        assert_eq!(lib.capture_override(&id).unwrap(), None);
        // The file's own time, as it reads it (the sidecar keeps none, SCW1).
        assert_eq!(shown()["DateTimeOriginal"], "2026:10:30 23:45:00");
        assert_eq!(shown()["SubSecTimeOriginal"], "05");
        assert_eq!(shown()["OffsetTimeOriginal"], "+02:00");
        let pinned =
            crate::export_processing::pin_photos(std::slice::from_ref(&b_path), None, None, None)
                .unwrap();
        assert!(pinned[0].capture.is_none());
        // No correction: the export reads the file's own time.
        assert_eq!(pinned[0].exif(&b), None);
        assert_eq!(
            pinned[0].capture_date(&b),
            crate::exif_processing::capture_date_with(&b, &|| None)
        );

        // Its undo brings the correction back, there too.
        let undone = block_on(session_xmp_undo(directory, report.undo.clone())).unwrap();
        assert!(undone.failed.is_empty(), "{:?}", undone.failed);
        assert_eq!(lib.capture_override(&id).unwrap(), Some(corrected));
        assert_eq!(shown()["DateTimeOriginal"], "2026-10-31 00:45:00");
        assert_eq!(sha256(&b), hash, "the camera file is never written");
    }

    #[test]
    fn use_xmp_compares_with_the_file_s_whole_time_also_in_an_older_library() {
        use crate::xmp_review::{XmpChoice, session_xmp_resolve};
        use rawtonic_metadata::{CaptureWrite, XmpDateTime};
        let temp = tempfile::tempdir().unwrap();
        let lib = Library::create(
            &temp.path().join("Job"),
            "Job",
            rawtonic_catalog::Mode::Session,
        )
        .unwrap();
        let b = camera_jpeg(&lib, "B.jpg", "2026:10:30 23:45:00");
        let id = lib.add_asset(&b).unwrap().id;
        // Facts read before schema 28: whole seconds only.
        let mut facts = rawtonic_ingest::capture::capture_facts(&b).unwrap();
        facts.captured_subsec = None;
        facts.captured_offset = None;
        lib.record_facts(&id, &facts).unwrap();
        lib.sync_xmp(&id).unwrap();
        // Another editor moves the frame by .30 s within its second.
        let xmp = b.with_extension("xmp");
        let text = std::fs::read_to_string(&xmp).unwrap();
        let moved = rawtonic_metadata::merge_xmp(
            Some(&text),
            &rawtonic_metadata::Metadata {
                capture: CaptureWrite::Set(
                    XmpDateTime::parse("2026-10-30T23:45:00.35+02:00").unwrap(),
                ),
                ..rawtonic_metadata::read_xmp(&text).unwrap().0
            },
            None,
        )
        .unwrap();
        std::fs::write(&xmp, moved).unwrap();
        assert!(lib.sync_xmp(&id).is_err(), "a conflict");
        let report = tauri::async_runtime::block_on(session_xmp_resolve(
            lib.directory.to_string_lossy().into_owned(),
            vec![b.to_string_lossy().into_owned()],
            XmpChoice::Xmp,
        ))
        .unwrap();
        assert_eq!(report.read.len(), 1);
        // The file says .05: .35 is a correction.
        assert_eq!(
            lib.capture_override(&id).unwrap(),
            Some(CaptureTime::new("2026-10-30 23:45:00", Some("35"), Some("+02:00")).unwrap())
        );
        let shown = crate::exif_processing::read_rrexif_sidecar(&b).unwrap();
        assert_eq!(shown["SubSecTimeOriginal"], "35");
    }

    #[test]
    fn requests_read_as_the_dialog_sends_them() {
        let read = |json: serde_json::Value| serde_json::from_value::<PlanRequest>(json).unwrap();
        assert_eq!(
            read(
                serde_json::json!({"kind": "reference", "assetId": "a", "corrected": "2026-10-30 12:00:00"})
            ),
            PlanRequest::Reference {
                asset_id: "a".into(),
                corrected: "2026-10-30 12:00:00".into()
            }
        );
        assert_eq!(
            read(serde_json::json!({"kind": "reset"})),
            PlanRequest::Reset
        );
        assert_eq!(
            read(
                serde_json::json!({"kind": "shift", "parts": {"negative": true, "days": "", "hours": "2", "minutes": "", "seconds": ""}})
            ),
            hours(true, "2")
        );
        let error = serde_json::to_value(PlanError::Field {
            field: ShiftField::Hours,
        })
        .unwrap();
        assert_eq!(
            error,
            serde_json::json!({"kind": "field", "field": "hours"})
        );
    }

    #[test]
    fn exif_updates_remove_absent_fields() {
        let updates = exif_updates(Some(
            &CaptureTime::new("2026-10-30 12:00:00", None, None).unwrap(),
        ));
        assert_eq!(updates["DateTimeOriginal"], "2026-10-30 12:00:00");
        assert_eq!(updates["SubSecTimeOriginal"], "");
        assert_eq!(updates["OffsetTimeOriginal"], "");
    }
}
