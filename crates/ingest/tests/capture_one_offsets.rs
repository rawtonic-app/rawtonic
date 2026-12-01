//! G72Q1: a Capture One catalog's corrected capture time (`ZIMAGE.ZEXP_DATE`)
//! imported for photographs whose files state a UTC offset, and what the
//! synchronous header read of that import costs.
//!
//! The catalog is synthetic (built here, no photograph of anyone's): its
//! numbers follow two measured facts. Capture One 16.6.6 keeps the wall time
//! and fraction of an offset-tagged file and no offset (XMPR1, notes:
//! benchmark-results/xmpr1-2026-11-21), and its "Aufnahmezeit ändern"
//! moves `ZEXP_DATE` by exactly the shift, fraction kept (C1R11/UST2, notes:
//! benchmark-results/c1r11-2026-11-24, ust2-2026-11-24). What was never
//! measured is the two together on one real catalog (no offset-bearing
//! shifted catalog exists); these tests state what Rawtonic does with the
//! combination, not what Capture One writes.

use rawtonic_catalog::{Library, Mode};
use rawtonic_ingest::capture::capture_facts;
use rawtonic_interop::capture_one;
use rusqlite::Connection;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

/// A TIFF (the container of most RAW files) with only the fields the facts
/// read: `Make`/`Model` and an Exif IFD with `DateTimeOriginal` and, when
/// given, `SubSecTimeOriginal` and `OffsetTimeOriginal`.
fn tiff(original: &str, subsec: Option<&str>, offset: Option<&str>) -> Vec<u8> {
    fn ascii(tag: u16, text: &str, data_at: u32, data: &mut Vec<u8>) -> Vec<u8> {
        let mut bytes = text.as_bytes().to_vec();
        bytes.push(0);
        let mut entry = tag.to_le_bytes().to_vec();
        entry.extend(2u16.to_le_bytes());
        entry.extend((bytes.len() as u32).to_le_bytes());
        if bytes.len() <= 4 {
            bytes.resize(4, 0);
            entry.extend(bytes);
        } else {
            entry.extend((data_at + data.len() as u32).to_le_bytes());
            data.extend(&bytes);
            if data.len() % 2 == 1 {
                data.push(0);
            }
        }
        entry
    }
    fn ifd(entries: Vec<(u16, String)>, long: Option<(u16, u32)>, start: u32) -> Vec<u8> {
        let count = entries.len() + usize::from(long.is_some());
        let data_at = start + 2 + 12 * count as u32 + 4;
        let mut data = Vec::new();
        let mut body = Vec::new();
        // Tags must be in order: the Exif pointer (0x8769) comes last here.
        for (tag, text) in &entries {
            body.extend(ascii(*tag, text, data_at, &mut data));
        }
        if let Some((tag, value)) = long {
            body.extend(tag.to_le_bytes());
            body.extend(4u16.to_le_bytes());
            body.extend(1u32.to_le_bytes());
            body.extend(value.to_le_bytes());
        }
        let mut out = (count as u16).to_le_bytes().to_vec();
        out.extend(body);
        out.extend(0u32.to_le_bytes());
        out.extend(data);
        out
    }
    let ifd0_entries = vec![
        (0x010f, "Testmaker".to_string()),
        (0x0110, "Model One".to_string()),
    ];
    let ifd0_len = ifd(ifd0_entries.clone(), Some((0x8769, 0)), 8).len() as u32;
    let exif_at = 8 + ifd0_len;
    let mut exif = vec![(0x9003u16, original.to_string())];
    if let Some(offset) = offset {
        exif.push((0x9011, offset.to_string()));
    }
    if let Some(subsec) = subsec {
        exif.push((0x9291, subsec.to_string()));
    }
    exif.sort_by_key(|(tag, _)| *tag);
    let mut out = b"II*\0".to_vec();
    out.extend(8u32.to_le_bytes());
    out.extend(ifd(ifd0_entries, Some((0x8769, exif_at)), 8));
    out.extend(ifd(exif, None, exif_at));
    out
}

/// A Capture One 16 session database with one variant per `(file,
/// ZEXP_DATE)`, in the tables and columns the reader uses (as
/// `crates/interop/tests/readers.rs` builds them), files in `Capture/`.
fn session(dir: &Path, name: &str, photos: &[(String, f64)]) -> PathBuf {
    let session = dir.join(name);
    fs::create_dir_all(session.join("Capture")).unwrap();
    let db = session.join(format!("{name}.cosessiondb"));
    let mut conn = Connection::open(&db).unwrap();
    conn.execute_batch(
        "CREATE TABLE ZENTITIES (Z_ENT INTEGER, ZNAME VARCHAR);
         INSERT INTO ZENTITIES VALUES(2,'AlbumCollection'),(5,'SmartCollection'),(7,'ProjectCollection'),
           (16,'VariantLayer'),(20,'VariantCombinedLayer'),(23,'LocalAdjustmentsLayer');
         CREATE TABLE ZPATHLOCATION (Z_ENT INTEGER, Z_PK INTEGER PRIMARY KEY, ZWINROOT VARCHAR, ZMACROOT VARCHAR,
           ZRELATIVEPATH VARCHAR, ZISRELATIVE BOOLEAN, ZVOLUME VARCHAR);
         INSERT INTO ZPATHLOCATION VALUES(38,1,NULL,NULL,'Capture',1,NULL);
         CREATE TABLE ZIMAGE (Z_ENT INTEGER, Z_PK INTEGER PRIMARY KEY, ZIMAGELOCATION INTEGER,
           ZIMAGEFILENAME VARCHAR, ZISTRASHED BOOLEAN, ZEXP_DATE REAL);
         CREATE TABLE ZVARIANT (Z_ENT INTEGER, Z_PK INTEGER PRIMARY KEY, ZINDEX INTEGER, ZIMAGE INTEGER,
           ZCOMBINEDSETTINGS INTEGER, ZISMODIFIED BOOLEAN);
         CREATE TABLE ZVARIANTMETADATA (Z_ENT INTEGER, Z_PK INTEGER PRIMARY KEY, ZLAYER INTEGER, ZBASIC_RATING INTEGER,
           ZCOLOR_TAG_INDEX INTEGER, ZCONTENT_KEYWORDS VARCHAR, ZSTATUS_TITLE VARCHAR, ZCONTENT_DESCRIPTION VARCHAR,
           ZCONTACT_CREATOR VARCHAR, ZSTATUS_COPYRIGHTNOTICE VARCHAR,
           ZCONTENT_HEADLINE VARCHAR, ZIMAGE_LOCATION VARCHAR, ZIMAGE_CITY VARCHAR, ZIMAGE_STATE VARCHAR,
           ZIMAGE_COUNTRY VARCHAR, ZIMAGE_ISOCOUNTRYCODE VARCHAR, ZSTATUS_JOBIDENTIFIER VARCHAR, ZSTATUS_INSTRUCTIONS VARCHAR,
           ZSTATUS_PROVIDER VARCHAR, ZSTATUS_SOURCE VARCHAR, ZSTATUS_USAGETERMS VARCHAR, ZCONTACT_CREATORSTITLE VARCHAR,
           ZCONTACT_EMAILS VARCHAR, ZCONTACT_WEBSITES VARCHAR, ZCONTACT_PHONES VARCHAR, ZCONTACT_ADDRESS VARCHAR,
           ZCONTACT_CITY VARCHAR, ZCONTACT_STATE_PROVINCE VARCHAR, ZCONTACT_POSTALCODE VARCHAR, ZCONTACT_COUNTRY VARCHAR);
         CREATE TABLE ZVARIANTLAYER (Z_ENT INTEGER, Z_PK INTEGER PRIMARY KEY, ZVARIANT INTEGER);
         CREATE TABLE ZCOLLECTION (Z_ENT INTEGER, Z_PK INTEGER PRIMARY KEY, ZNAME VARCHAR, ZPARENT INTEGER,
           ZCOLLECTIONINDEX INTEGER, ZSMARTCRITERIA VARCHAR);
         INSERT INTO ZCOLLECTION VALUES(7,1,'root',NULL,0,NULL);
         CREATE TABLE ZIMAGEINCOLLECTION (Z_ENT INTEGER, Z_PK INTEGER PRIMARY KEY, ZCOLLECTION INTEGER, ZIMAGE INTEGER);
         CREATE TABLE ZVARIANTINCOLLECTION (Z_ENT INTEGER, Z_PK INTEGER PRIMARY KEY, ZCOLLECTION INTEGER, ZVARIANT INTEGER);",
    )
    .unwrap();
    let tx = conn.transaction().unwrap();
    {
        let mut image = tx
            .prepare("INSERT INTO ZIMAGE VALUES(12,?1,1,?2,0,?3)")
            .unwrap();
        let mut variant = tx
            .prepare("INSERT INTO ZVARIANT VALUES(15,?1,0,?1,NULL,0)")
            .unwrap();
        for (index, (file, stamp)) in photos.iter().enumerate() {
            let key = index as i64 + 1;
            image.execute(rusqlite::params![key, file, stamp]).unwrap();
            variant.execute(rusqlite::params![key]).unwrap();
        }
    }
    tx.commit().unwrap();
    db
}

/// Capture One's `ZEXP_DATE` for a wall time `YYYY-MM-DD HH:MM:SS[.f]`:
/// Unix seconds with the wall time read as UTC, the double nearest to the
/// decimal (what the four real C1R11 records are).
fn stamp(wall: &str) -> f64 {
    let (whole, fraction) = wall.split_once('.').unwrap_or((wall, ""));
    let time = jiff::civil::DateTime::strptime("%Y-%m-%d %H:%M:%S", whole).unwrap();
    let seconds = time
        .duration_since(jiff::civil::date(1970, 1, 1).at(0, 0, 0, 0))
        .as_secs();
    if fraction.is_empty() {
        seconds as f64
    } else {
        format!("{seconds}.{fraction}").parse().unwrap()
    }
}

struct Case {
    name: &'static str,
    /// What the file states: DateTimeOriginal, SubSecTimeOriginal, OffsetTimeOriginal.
    camera: (&'static str, Option<&'static str>, Option<&'static str>),
    /// The time Capture One shows for it (after its shift, if any).
    c1: &'static str,
    /// The correction expected: wall time, fraction, offset (`None`: none).
    expected: Option<(&'static str, Option<&'static str>, Option<&'static str>)>,
}

const CASES: &[Case] = &[
    Case {
        name: "plus_two_day_shift",
        camera: ("2016:09:10 18:16:08", Some("042"), Some("+02:00")),
        c1: "2016-09-11 18:16:08.042",
        expected: Some(("2016-09-11 18:16:08", Some("042"), Some("+02:00"))),
    },
    Case {
        name: "minus_six_hours_cross_midnight",
        camera: ("2022:08:19 22:19:28", None, Some("-06:00")),
        c1: "2022-08-20 01:19:28",
        expected: Some(("2022-08-20 01:19:28", None, Some("-06:00"))),
    },
    Case {
        name: "half_hour_zone_back_across_month",
        camera: ("2020:03:01 00:30:00", Some("5"), Some("+05:30")),
        c1: "2020-02-29 00:30:00.5",
        expected: Some(("2020-02-29 00:30:00", Some("5"), Some("+05:30"))),
    },
    Case {
        name: "quarter_hour_zone_year_rollover",
        camera: ("2023:12:31 23:59:59", Some("900"), Some("+12:45")),
        c1: "2024-01-01 00:00:00.9",
        expected: Some(("2024-01-01 00:00:00", Some("9"), Some("+12:45"))),
    },
    Case {
        name: "camera_without_offset_keeps_none",
        camera: ("2013:07:08 09:56:21", Some("5"), None),
        c1: "2013-07-09 09:56:21.5",
        expected: Some(("2013-07-09 09:56:21", Some("5"), None)),
    },
    Case {
        name: "unshifted_offset_photo_is_no_correction",
        camera: ("2018:03:13 16:38:13", Some("66"), Some("-05:00")),
        c1: "2018-03-13 16:38:13.66",
        expected: None,
    },
    Case {
        name: "fraction_digits_differ_but_same_time",
        camera: ("2020:12:29 14:24:45", Some("700"), Some("-05:00")),
        c1: "2020-12-29 14:24:45.7",
        expected: None,
    },
    Case {
        name: "fraction_only_shift_is_a_correction",
        camera: ("2020:12:29 14:24:45", Some("700"), Some("-05:00")),
        c1: "2020-12-29 14:24:45.825",
        expected: Some(("2020-12-29 14:24:45", Some("825"), Some("-05:00"))),
    },
    Case {
        // Plain wall-clock arithmetic, as Shift Capture Time does: the
        // camera's offset stays although the zone's rules changed that night.
        name: "dst_night_keeps_the_cameras_offset",
        camera: ("2016:03:26 12:00:00", None, Some("+01:00")),
        c1: "2016-03-27 12:00:00",
        expected: Some(("2016-03-27 12:00:00", None, Some("+01:00"))),
    },
];

fn write_files(dir: &Path) -> Vec<(String, f64)> {
    CASES
        .iter()
        .map(|case| {
            let file = format!("{}.NEF", case.name);
            let (original, subsec, offset) = case.camera;
            fs::write(dir.join(&file), tiff(original, subsec, offset)).unwrap();
            (file, stamp(case.c1))
        })
        .collect()
}

fn check(lib: &Library, ids: &[String]) {
    for (case, id) in CASES.iter().zip(ids) {
        let got = lib.capture_override(id).unwrap();
        let got = got.map(|c| (c.local, c.subsec, c.offset));
        let want = case
            .expected
            .map(|(l, s, o)| (l.to_string(), s.map(str::to_string), o.map(str::to_string)));
        assert_eq!(got, want, "{}", case.name);
        // The camera's own facts stay as the file states them.
        let facts = lib.facts(id).unwrap().unwrap().0;
        // `YYYY-MM-DD HH:MM:SS` against the file's `YYYY:MM:DD HH:MM:SS`.
        let (date, clock) = case.camera.0.split_once(' ').unwrap();
        assert_eq!(
            facts.captured.as_deref(),
            Some(format!("{} {clock}", date.replace(':', "-")).as_str()),
            "{}: the file's time stays a fact",
            case.name
        );
        assert_eq!(
            facts.captured_offset.as_deref(),
            case.camera.2,
            "{}: the camera's offset is a fact, never a correction",
            case.name
        );
    }
}

fn read_session(dir: &Path) -> (rawtonic_interop::Library, PathBuf) {
    let photos = write_files(&dir.join("Shoot/Capture"));
    let db = session(dir, "Shoot", &photos);
    // `session` made the folder; the files go in after (create_dir_all above).
    (capture_one::read(&db).unwrap(), db)
}

/// The reader's capture time of every case, in order.
#[test]
fn the_reader_gives_each_wall_time_with_its_fraction_and_no_zone() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("Shoot/Capture")).unwrap();
    let (lib, _) = read_session(dir.path());
    assert_eq!(lib.photos.len(), CASES.len());
    for (case, photo) in CASES.iter().zip(&lib.photos) {
        let want = case.c1.replace(' ', "T");
        let rawtonic_metadata::CaptureWrite::Set(value) = &photo.metadata.capture else {
            panic!("{}: no capture time read", case.name);
        };
        assert_eq!(
            value.offset, None,
            "{}: Capture One states no zone",
            case.name
        );
        assert_eq!(value.to_xmp(), want, "{}", case.name);
    }
}

fn import(
    lib: &Library,
    photos: &[rawtonic_interop::Photo],
    dir: &Path,
    read_first: bool,
) -> Vec<String> {
    let ids: Vec<String> = photos
        .iter()
        .map(|photo| {
            let name = photo.path.file_name().unwrap();
            let copy = lib.directory.join("Capture").join(name);
            fs::copy(dir.join("Shoot/Capture").join(name), &copy).unwrap();
            lib.add_asset(&copy).unwrap().id
        })
        .collect();
    for (photo, id) in photos.iter().zip(&ids) {
        let rawtonic_metadata::CaptureWrite::Set(value) = &photo.metadata.capture else {
            panic!("no capture time");
        };
        // As the app's import does: the photograph's header is read first
        // when it can be, then the wall time is handed over.
        if read_first {
            let lib_path = lib
                .directory
                .join("Capture")
                .join(photo.path.file_name().unwrap());
            if let Some(facts) = capture_facts(&lib_path) {
                lib.record_facts(id, &facts).unwrap();
            }
        }
        lib.import_wall_capture_time(id, value).unwrap();
    }
    ids
}

#[test]
fn an_offset_bearing_catalog_imports_as_corrections_with_the_cameras_offset() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("Shoot/Capture")).unwrap();
    let (c1, _) = read_session(dir.path());
    let lib = Library::create(&dir.path().join("Job"), "Job", Mode::Session).unwrap();
    let ids = import(&lib, &c1.photos, dir.path(), true);
    check(&lib, &ids);
    // Exported and written as the XMP sidecar states it: wall time, fraction
    // and the camera's own offset; an offset is never invented.
    let shifted = lib.capture_override(&ids[0]).unwrap().unwrap().to_xmp();
    assert_eq!(shifted.to_xmp(), "2016-09-11T18:16:08.042+02:00");
    let none = lib.capture_override(&ids[4]).unwrap().unwrap().to_xmp();
    assert_eq!(none.to_xmp(), "2013-07-09T09:56:21.5");
}

#[test]
fn the_same_catalog_imported_before_the_files_are_read_gives_the_same_corrections() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("Shoot/Capture")).unwrap();
    let (c1, _) = read_session(dir.path());
    let root = dir.path().join("Job");
    let lib = Library::create(&root, "Job", Mode::Session).unwrap();
    let ids = import(&lib, &c1.photos, dir.path(), false);
    for id in &ids {
        assert!(
            lib.capture_override(id).unwrap().is_none(),
            "waits for the facts"
        );
    }
    // The library is closed and reopened: the wait is kept (schema 33).
    drop(lib);
    let lib = Library::open(&root).unwrap();
    let read = |path: &Path| capture_facts(path);
    let done = lib.fill_all_facts(&AtomicBool::new(false), &read).unwrap();
    assert_eq!(done, CASES.len());
    check(&lib, &ids);
}

/// Timing of a large import, run by hand (`--ignored --nocapture`):
/// `G72_N` photographs (default 10 000, files of 24 MiB with the header in
/// front, sparse), in `G72_DIR` (default a temporary folder: a network or
/// external volume to time that one). It times the reader, the synchronous
/// header read of the import (facts, then the wall time), and the
/// background facts pass of an import made before the files were read.
/// What it does not time: the rest of the app's import (registration,
/// recipes), a cold file cache and the network itself.
#[test]
#[ignore = "timing run by hand: G72_N, G72_DIR"]
fn timing_of_the_synchronous_header_read_and_the_facts_pass() {
    let count: usize = std::env::var("G72_N")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(10_000);
    assert!(count > 0, "G72_N must be at least 1");
    let holder = std::env::var("G72_DIR").ok().map(PathBuf::from);
    let temporary = tempfile::tempdir().unwrap();
    let base = holder.unwrap_or_else(|| temporary.path().to_path_buf());
    let work = tempfile::tempdir_in(&base).unwrap();
    let capture = work.path().join("Shoot/Capture");
    fs::create_dir_all(&capture).unwrap();
    // Fail fast before `count` × 24 MiB are written: probe the three things
    // the run needs of `base` (hard links, a sparse extension), on one small
    // file, instead of discovering they are missing only after the fixtures
    // already filled the volume (G72Q1 should_fix).
    let probe = capture.join("__g72_probe");
    fs::write(&probe, b"probe").unwrap();
    let link = capture.join("__g72_probe_link");
    fs::hard_link(&probe, &link).expect("G72_DIR must support hard links");
    fs::OpenOptions::new()
        .write(true)
        .open(&probe)
        .unwrap()
        .set_len(24 << 20)
        .expect("G72_DIR must extend files sparsely");
    // `set_len` also succeeds where the volume allocates the extension:
    // only fewer allocated blocks than the length show it is sparse. That
    // is checked on Unix; elsewhere the run is skipped rather than risk
    // filling the volume.
    if cfg!(not(unix)) {
        eprintln!("SKIP: sparse files are checked on Unix only");
        return;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let allocated = fs::metadata(&probe).unwrap().blocks() * 512;
        assert!(
            allocated < 1 << 20,
            "G72_DIR allocated {allocated} bytes for a 24 MiB sparse file: it would fill the volume"
        );
    }
    assert!(link.is_file(), "hard link must be a real link on G72_DIR");
    fs::remove_file(&probe).unwrap();
    fs::remove_file(&link).unwrap();
    let started = std::time::Instant::now();
    let offsets = [Some("+02:00"), Some("-06:00"), None, Some("+05:30")];
    let mut rows = Vec::new();
    for index in 0..count {
        let second = index % 60;
        let minute = (index / 60) % 60;
        let original = format!("2016:09:10 18:{minute:02}:{second:02}");
        let file = format!("IMG_{index:06}.NEF");
        let path = capture.join(&file);
        let mut data = tiff(&original, Some("042"), offsets[index % offsets.len()]);
        fs::write(&path, &data).unwrap();
        data.clear();
        fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_len(24 << 20)
            .unwrap();
        // Every other photograph carries Capture One's +1 day.
        let day = if index % 2 == 0 { 11 } else { 10 };
        rows.push((
            file,
            stamp(&format!("2016-09-{day} 18:{minute:02}:{second:02}.042")),
        ));
    }
    println!("G72Q1 build {count} files {:?}", started.elapsed());
    let db = session(work.path(), "Shoot", &rows);

    let t = std::time::Instant::now();
    let c1 = capture_one::read(&db).unwrap();
    let reader = t.elapsed();
    assert_eq!(c1.photos.len(), count);

    let lib = Library::create(&work.path().join("A"), "A", Mode::Session).unwrap();
    let t = std::time::Instant::now();
    let ids: Vec<String> = c1
        .photos
        .iter()
        .map(|p| {
            let copy = lib
                .directory
                .join("Capture")
                .join(p.path.file_name().unwrap());
            fs::hard_link(&p.path, &copy).expect("the timing run needs a volume with hard links");
            lib.add_asset(&copy).unwrap().id
        })
        .collect();
    let registered = t.elapsed();

    let mut each = Vec::with_capacity(count);
    let (mut read_time, mut wall_time) = (std::time::Duration::ZERO, std::time::Duration::ZERO);
    let t = std::time::Instant::now();
    for (photo, id) in c1.photos.iter().zip(&ids) {
        let one = std::time::Instant::now();
        let rawtonic_metadata::CaptureWrite::Set(value) = &photo.metadata.capture else {
            panic!("no capture time");
        };
        let path = lib
            .directory
            .join("Capture")
            .join(photo.path.file_name().unwrap());
        let t_read = std::time::Instant::now();
        let facts = capture_facts(&path);
        read_time += t_read.elapsed();
        // As `library_import::import_photo`: facts and wall time in one
        // transaction.
        let t_wall = std::time::Instant::now();
        lib.import_wall_capture_time_with_facts(id, value, facts.as_ref())
            .unwrap();
        wall_time += t_wall.elapsed();
        each.push(one.elapsed());
    }
    let synchronous = t.elapsed();
    each.sort();
    let corrected = ids
        .iter()
        .filter(|id| lib.capture_override(id).unwrap().is_some())
        .count();

    // The same import before the files are read, then the background pass.
    let lib = Library::create(&work.path().join("B"), "B", Mode::Session).unwrap();
    let ids: Vec<String> = c1
        .photos
        .iter()
        .map(|p| {
            let copy = lib
                .directory
                .join("Capture")
                .join(p.path.file_name().unwrap());
            fs::hard_link(&p.path, &copy).expect("the timing run needs a volume with hard links");
            lib.add_asset(&copy).unwrap().id
        })
        .collect();
    let t = std::time::Instant::now();
    for (photo, id) in c1.photos.iter().zip(&ids) {
        let rawtonic_metadata::CaptureWrite::Set(value) = &photo.metadata.capture else {
            panic!("no capture time");
        };
        lib.import_wall_capture_time(id, value).unwrap();
    }
    let deferred = t.elapsed();
    let t = std::time::Instant::now();
    lib.fill_all_facts(&AtomicBool::new(false), &|p| capture_facts(p))
        .unwrap();
    let pass = t.elapsed();
    let corrected_b = ids
        .iter()
        .filter(|id| lib.capture_override(id).unwrap().is_some())
        .count();

    let per = |d: std::time::Duration| d.as_secs_f64() * 1000.0 / count as f64;
    let q = |p: f64| each[((count as f64 - 1.0) * p) as usize].as_secs_f64() * 1000.0;
    println!("G72Q1 split header_read={read_time:?} import_with_facts={wall_time:?}");
    println!(
        "G72Q1 n={count} dir={} reader={:?} ({:.3} ms/photo) registration={:?} \
         sync_total={:?} ({:.3} ms/photo; p50 {:.3} p95 {:.3} p99 {:.3} max {:.3} ms) corrected={corrected} \
         deferred_import={:?} background_pass={:?} ({:.3} ms/photo) corrected={corrected_b}",
        base.display(),
        reader,
        per(reader),
        registered,
        synchronous,
        per(synchronous),
        q(0.5),
        q(0.95),
        q(0.99),
        q(1.0),
        deferred,
        pass,
        per(pass),
    );
    // Photograph 0 is shifted, so an odd count has one more than half.
    assert_eq!(corrected, count.div_ceil(2));
    assert_eq!(corrected_b, count.div_ceil(2));

    // FTSR1: `G72_IMPORT` more photographs (default 1 000) imported into
    // the read library: registration, then the import's header read and
    // facts, one photograph after another.
    let more: usize = std::env::var("G72_IMPORT")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(1_000);
    let mut paths = Vec::with_capacity(more);
    for index in 0..more {
        let file = format!("NEW_{index:06}.NEF");
        let path = capture.join(&file);
        fs::write(
            &path,
            tiff("2016:09:12 10:00:00", Some("042"), Some("+02:00")),
        )
        .unwrap();
        fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_len(24 << 20)
            .unwrap();
        let copy = lib.directory.join("Capture").join(&file);
        fs::hard_link(&path, &copy).unwrap();
        paths.push(copy);
    }
    let t = std::time::Instant::now();
    for path in &paths {
        let id = lib.add_asset(path).unwrap().id;
        if let Some(facts) = capture_facts(path) {
            lib.record_facts(&id, &facts).unwrap();
        }
    }
    let imported = t.elapsed();
    println!(
        "FTSR1 import {more} into {count}: {imported:?} ({:.3} ms/photo)",
        imported.as_secs_f64() * 1000.0 / more.max(1) as f64
    );
}
