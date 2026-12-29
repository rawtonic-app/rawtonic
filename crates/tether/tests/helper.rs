//! The real helper process with the scripted mock camera, driven through
//! the client as the app drives it.
use rawtonic_tether::camera::{Storage, VIRTUAL_STORAGE};
use rawtonic_tether::client::{Client, Incoming};
use rawtonic_tether::mock::{MockSpec, QueueState};
use rawtonic_tether::protocol::{Captured, ErrorKind, Event, Reply, Request};
use rawtonic_tether::staging;
use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const HELPER: &str = env!("CARGO_BIN_EXE_rawtonic-tether");
const WAIT: Duration = Duration::from_secs(10);

struct Helper {
    client: Client,
    incoming: mpsc::Receiver<Incoming>,
    staging: PathBuf,
}

fn start_with(spec: &MockSpec, session: &Path, shot_timeout_ms: u64) -> Helper {
    start_with_env(spec, session, shot_timeout_ms, &[])
}

fn start_with_env(
    spec: &MockSpec,
    session: &Path,
    shot_timeout_ms: u64,
    extra: &[(&str, &str)],
) -> Helper {
    let (tx, rx) = mpsc::channel();
    let mut envs: Vec<(OsString, OsString)> = vec![
        (
            "RAWTONIC_TETHER_MOCK".into(),
            serde_json::to_string(spec).unwrap().into(),
        ),
        (
            "RAWTONIC_TETHER_SHOT_TIMEOUT_MS".into(),
            shot_timeout_ms.to_string().into(),
        ),
        ("RAWTONIC_TETHER_ONE_AT_A_TIME_MS".into(), "1500".into()),
    ];
    envs.extend(extra.iter().map(|(k, v)| (k.into(), v.into())));
    let (client, library) = Client::spawn(Path::new(HELPER), &["--mock".into()], &envs, move |i| {
        let _ = tx.send(i);
    })
    .unwrap();
    assert_eq!(library, None);
    Helper {
        client,
        incoming: rx,
        staging: staging::root(session),
    }
}

fn start(spec: &MockSpec, session: &Path) -> Helper {
    start_with(spec, session, 60_000)
}

impl Helper {
    fn connect(&self) -> Result<Reply, rawtonic_tether::protocol::TetherError> {
        self.connect_with(false)
    }

    /// Connects with the user's opt-in to experimental driver paths or not.
    fn connect_with(
        &self,
        experimental: bool,
    ) -> Result<Reply, rawtonic_tether::protocol::TetherError> {
        self.client.request(
            Request::Connect {
                port: None,
                staging: self.staging.clone(),
                serial: None,
                experimental,
            },
            WAIT,
        )
    }

    /// Nothing reached the transfer folder.
    fn nothing_downloaded(&self) -> bool {
        let incoming = self.staging.join(staging::INCOMING);
        !incoming.exists() || std::fs::read_dir(&incoming).unwrap().next().is_none()
    }

    /// Fires; the request's number.
    fn capture(&self) -> u64 {
        match self.client.request(Request::Capture, WAIT).unwrap() {
            Reply::Fired { request } => request,
            other => panic!("{other:?}"),
        }
    }

    /// Events until `n` photos arrived (or `WAIT` passed, or the helper
    /// ended: then `other` ends with `None`).
    fn photos(&self, n: usize) -> (Vec<Captured>, Vec<Option<Event>>) {
        let mut photos = Vec::new();
        let mut other = Vec::new();
        let deadline = Instant::now() + WAIT;
        while photos.len() < n {
            match self
                .incoming
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            {
                Ok(Incoming::Event(Event::Captured { captured })) => photos.push(captured),
                Ok(Incoming::Event(event)) => other.push(Some(event)),
                Ok(Incoming::LiveView(_)) => {}
                Ok(Incoming::Exited(_)) => {
                    other.push(None);
                    break;
                }
                Err(_) => break,
            }
        }
        (photos, other)
    }

    /// The next event that is not a photo or a frame.
    fn next_event(&self, within: Duration) -> Option<Event> {
        let deadline = Instant::now() + within;
        loop {
            match self
                .incoming
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            {
                Ok(Incoming::Event(Event::Captured { .. })) | Ok(Incoming::LiveView(_)) => {}
                Ok(Incoming::Event(event)) => return Some(event),
                Ok(Incoming::Exited(_)) | Err(_) => return None,
            }
        }
    }

    fn exited(&self) -> Option<String> {
        let deadline = Instant::now() + WAIT;
        loop {
            match self
                .incoming
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            {
                Ok(Incoming::Exited(log)) => return Some(log),
                Ok(_) => {}
                Err(_) => return None,
            }
        }
    }
}

#[test]
fn every_shot_arrives_once_under_the_cameras_own_name_even_when_numbering_restarts() {
    let dir = tempfile::tempdir().unwrap();
    let spec = MockSpec {
        restart_numbering_every: Some(3),
        ..MockSpec::default()
    };
    let helper = start(&spec, dir.path());
    assert!(matches!(helper.connect().unwrap(), Reply::Connected { .. }));
    for _ in 0..7 {
        helper.capture();
    }
    let (photos, _) = helper.photos(7);
    assert_eq!(photos.len(), 7);
    let names: Vec<&str> = photos.iter().map(|p| p.camera_name.as_str()).collect();
    assert_eq!(
        names,
        [
            "DSC00001.ARW",
            "DSC00002.ARW",
            "DSC00003.ARW",
            "DSC00001.ARW",
            "DSC00002.ARW",
            "DSC00003.ARW",
            "DSC00001.ARW"
        ]
    );
    let paths: HashSet<&PathBuf> = photos.iter().map(|p| &p.path).collect();
    assert_eq!(paths.len(), 7, "each photo in its own file");
    let contents: HashSet<Vec<u8>> = photos
        .iter()
        .map(|p| std::fs::read(&p.path).unwrap())
        .collect();
    assert_eq!(contents.len(), 7, "no photo replaced another");
    for p in &photos {
        assert!(p.requested);
        assert_eq!(p.path.file_name().unwrap().to_str().unwrap(), p.camera_name);
        assert_eq!(std::fs::metadata(&p.path).unwrap().len(), p.size);
    }
}

#[test]
fn a_photo_the_camera_reports_twice_arrives_once() {
    let dir = tempfile::tempdir().unwrap();
    let spec = MockSpec {
        report_twice: true,
        restart_numbering_every: Some(2),
        ..MockSpec::default()
    };
    let helper = start(&spec, dir.path());
    helper.connect().unwrap();
    // Back to back: a repeat must not take the next shot's place.
    for _ in 0..4 {
        helper.capture();
    }
    let (photos, _) = helper.photos(5);
    let names: Vec<&str> = photos.iter().map(|p| p.camera_name.as_str()).collect();
    // The restarted numbering still brings its shots; the repeats do not.
    assert_eq!(
        names,
        [
            "DSC00001.ARW",
            "DSC00002.ARW",
            "DSC00001.ARW",
            "DSC00002.ARW"
        ]
    );
    assert!(photos.iter().all(|p| p.requested));
}

#[test]
fn a_full_transfer_queue_fires_again_once_photos_are_released() {
    let dir = tempfile::tempdir().unwrap();
    let spec = MockSpec {
        queue_limit: Some(2),
        ..MockSpec::default()
    };
    let helper = start(&spec, dir.path());
    helper.connect().unwrap();
    helper.capture();
    helper.capture();
    let (photos, _) = helper.photos(2);
    let full = helper.client.request(Request::Capture, WAIT).unwrap_err();
    assert_eq!(full.kind, ErrorKind::Other);
    let release = Request::Release {
        connection: photos[0].connection,
        download: photos[0].download,
        camera_folder: photos[0].camera_folder.clone(),
        camera_name: photos[0].camera_name.clone(),
    };
    assert_eq!(
        helper.client.request(release, WAIT).unwrap(),
        Reply::Released { freed: true }
    );
    helper.capture();
    assert_eq!(helper.photos(1).0.len(), 1);
}

#[test]
fn a_shot_refused_as_busy_is_reported_not_fired_again() {
    let dir = tempfile::tempdir().unwrap();
    let spec = MockSpec {
        busy_for_ms: 400,
        ..MockSpec::default()
    };
    let helper = start(&spec, dir.path());
    helper.connect().unwrap();
    // Busy does not prove nothing was exposed: said, never repeated.
    let refused = helper.client.request(Request::Capture, WAIT).unwrap_err();
    assert_eq!(refused.kind, ErrorKind::Busy);
    std::thread::sleep(Duration::from_millis(500));
    helper.capture();
    assert_eq!(helper.photos(1).0.len(), 1);
}

#[test]
fn a_camera_lost_during_a_request_is_reported_like_one_lost_between_them() {
    let dir = tempfile::tempdir().unwrap();
    let spec = MockSpec {
        unplug_after: Some(1),
        quiet_unplug: true,
        ..MockSpec::default()
    };
    let helper = start(&spec, dir.path());
    helper.connect().unwrap();
    helper.capture();
    assert_eq!(helper.photos(1).0.len(), 1);
    let error = helper.client.request(Request::Settings, WAIT).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Disconnected);
    match helper.next_event(WAIT) {
        Some(Event::Disconnected { error }) => assert_eq!(error.kind, ErrorKind::Disconnected),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_release_from_an_earlier_connection_does_not_reach_the_camera_now_open() {
    let dir = tempfile::tempdir().unwrap();
    let spec = MockSpec {
        queue_limit: Some(1),
        ..MockSpec::default()
    };
    let helper = start(&spec, dir.path());
    helper.connect().unwrap();
    helper.capture();
    let first = helper.photos(1).0.remove(0);
    // Connected again (another camera, or the same one replugged).
    helper.connect().unwrap();
    helper.capture();
    let second = helper.photos(1).0.remove(0);
    assert_ne!(first.connection, second.connection);
    let release = |p: &Captured| Request::Release {
        connection: p.connection,
        download: p.download,
        camera_folder: p.camera_folder.clone(),
        camera_name: p.camera_name.clone(),
    };
    // Same camera path, earlier connection: the queue stays full.
    assert_eq!(first.camera_name, second.camera_name);
    assert_eq!(
        helper.client.request(release(&first), WAIT).unwrap(),
        Reply::Released { freed: false }
    );
    assert!(helper.client.request(Request::Capture, WAIT).is_err());
    assert_eq!(
        helper.client.request(release(&second), WAIT).unwrap(),
        Reply::Released { freed: true }
    );
    helper.capture();
    assert_eq!(helper.photos(1).0.len(), 1);
}

#[test]
fn another_body_of_the_model_is_closed_before_anything_of_it_is_read() {
    let dir = tempfile::tempdir().unwrap();
    let spec = MockSpec {
        body_shots_ms: vec![0],
        ..MockSpec::default()
    };
    let helper = start(&spec, dir.path());
    let error = helper
        .client
        .request(
            Request::Connect {
                port: None,
                staging: helper.staging.clone(),
                serial: Some("SOMEONE ELSE".into()),
                experimental: false,
            },
            WAIT,
        )
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::NotFound);
    std::thread::sleep(Duration::from_millis(300));
    let incoming = helper.staging.join(staging::INCOMING);
    assert!(
        !incoming.exists() || std::fs::read_dir(&incoming).unwrap().next().is_none(),
        "nothing of it downloaded"
    );
}

#[test]
fn back_to_back_photos_under_one_reused_name_all_arrive() {
    let dir = tempfile::tempdir().unwrap();
    // Every photo is called DSC00001.ARW.
    let spec = MockSpec {
        restart_numbering_every: Some(1),
        report_twice: true,
        ..MockSpec::default()
    };
    let helper = start(&spec, dir.path());
    helper.connect().unwrap();
    for _ in 0..3 {
        helper.capture();
    }
    let (photos, _) = helper.photos(3);
    assert_eq!(photos.len(), 3, "new photos, not repeats");
    assert!(photos.iter().all(|p| p.camera_name == "DSC00001.ARW"));
    let contents: HashSet<Vec<u8>> = photos
        .iter()
        .map(|p| std::fs::read(&p.path).unwrap())
        .collect();
    assert_eq!(contents.len(), 3);
}

#[test]
fn a_late_release_never_frees_a_newer_photo_under_the_same_name() {
    let dir = tempfile::tempdir().unwrap();
    let spec = MockSpec {
        restart_numbering_every: Some(1),
        queue_limit: Some(2),
        ..MockSpec::default()
    };
    let helper = start(&spec, dir.path());
    helper.connect().unwrap();
    helper.capture();
    helper.capture();
    let photos = helper.photos(2).0;
    assert_eq!(photos[0].camera_name, photos[1].camera_name);
    let release = |p: &Captured| Request::Release {
        connection: p.connection,
        download: p.download,
        camera_folder: p.camera_folder.clone(),
        camera_name: p.camera_name.clone(),
    };
    // The first one's release comes after the second photo took its name.
    assert_eq!(
        helper.client.request(release(&photos[0]), WAIT).unwrap(),
        Reply::Released { freed: false }
    );
    assert!(
        helper.client.request(Request::Capture, WAIT).is_err(),
        "the newer photo was not freed"
    );
    assert_eq!(
        helper.client.request(release(&photos[1]), WAIT).unwrap(),
        Reply::Released { freed: true }
    );
    helper.capture();
}

#[test]
fn a_connection_keeps_a_card_copy_of_every_photo() {
    let dir = tempfile::tempdir().unwrap();
    let spec = MockSpec {
        capture_target: Some("sdram".into()),
        ..MockSpec::default()
    };
    let helper = start(&spec, dir.path());
    // Save to goes to the card at the connect.
    match helper.connect().unwrap() {
        Reply::Connected { .. } => {}
        other => panic!("{other:?}"),
    }
    let Reply::Settings { settings } = helper.client.request(Request::Settings, WAIT).unwrap()
    else {
        panic!()
    };
    let target = settings.iter().find(|s| s.key == "capturetarget").unwrap();
    assert_eq!(target.value, "card+sdram");
    // And stays there.
    let to_memory = Request::SetSetting {
        key: "capturetarget".into(),
        value: "sdram".into(),
    };
    assert_eq!(
        helper.client.request(to_memory, WAIT).unwrap_err().kind,
        ErrorKind::Unsupported
    );
    helper.capture();
    assert_eq!(helper.photos(1).0.len(), 1);
}

#[test]
fn raw_and_jpeg_of_one_exposure_answer_one_request() {
    let dir = tempfile::tempdir().unwrap();
    // RAW + JPEG per exposure; the second exposure never delivers.
    let spec = MockSpec {
        raw_and_jpeg: true,
        lost_shots: vec![2],
        ..MockSpec::default()
    };
    let helper = start_with(&spec, dir.path(), 1500);
    helper.connect().unwrap();
    helper.capture();
    helper.capture();
    let (photos, other) = helper.photos(3);
    let names: Vec<&str> = photos.iter().map(|p| p.camera_name.as_str()).collect();
    assert_eq!(names, ["DSC00001.ARW", "DSC00001.JPG"], "{other:?}");
    assert!(photos.iter().all(|p| p.requested));
    // One exposure: the camera test counts it once.
    assert_eq!(photos[0].exposure, photos[1].exposure);
    // The second request is still open and times out as not delivered.
    assert!(
        other
            .iter()
            .any(|e| matches!(e, Some(Event::CaptureFailed { error, .. }) if error.kind == ErrorKind::Timeout)),
        "{other:?}"
    );
}

#[test]
fn interleaved_raw_and_jpeg_files_keep_their_exposure_and_request() {
    let dir = tempfile::tempdir().unwrap();
    // Ten RAWs, then their JPEGs; requests 11 and 12 never deliver.
    let spec = MockSpec {
        raw_and_jpeg: true,
        release_jpegs_after_shot: Some(12),
        lost_shots: vec![11, 12],
        ..MockSpec::default()
    };
    let helper = start_with(&spec, dir.path(), 3000);
    helper.connect().unwrap();
    let requests: Vec<_> = (0..12).map(|_| helper.capture()).collect();
    let (photos, other) = helper.photos(20);
    assert_eq!(photos.len(), 20, "{other:?}");
    let names: Vec<String> = photos.iter().map(|p| p.camera_name.clone()).collect();
    let expected: Vec<String> = (1..=10)
        .map(|n| format!("DSC{n:05}.ARW"))
        .chain((1..=10).map(|n| format!("DSC{n:05}.JPG")))
        .collect();
    assert_eq!(names, expected, "every RAW before the JPEGs");
    let exposures: Vec<u64> = photos.iter().map(|p| p.exposure).collect();
    let numbers: Vec<u64> = (1..=10).chain(1..=10).collect();
    assert_eq!(exposures, numbers);
    assert_capture_requests(&photos, &requests);
    // Distinct names: never ambiguous.
    assert!(photos.iter().all(|p| p.ambiguous.is_empty()));
    // The JPEGs did not take the open requests: both time out.
    assert_capture_timeouts(&helper, &other, &requests[10..]);
}

#[test]
fn interleaved_raw_and_jpeg_under_one_reused_name_keep_their_exposures() {
    let dir = tempfile::tempdir().unwrap();
    // Every file is DSC00001: three RAWs, then their three JPEGs; requests
    // 4 and 5 never deliver.
    let spec = MockSpec {
        raw_and_jpeg: true,
        restart_numbering_every: Some(1),
        release_jpegs_after_shot: Some(5),
        lost_shots: vec![4, 5],
        ..MockSpec::default()
    };
    let helper = start_with(&spec, dir.path(), 3000);
    helper.connect().unwrap();
    let requests: Vec<_> = (0..5).map(|_| helper.capture()).collect();
    let (photos, other) = helper.photos(6);
    assert_eq!(photos.len(), 6, "{other:?}");
    let names: Vec<&str> = photos.iter().map(|p| p.camera_name.as_str()).collect();
    assert_eq!(
        names,
        [
            "DSC00001.ARW",
            "DSC00001.ARW",
            "DSC00001.ARW",
            "DSC00001.JPG",
            "DSC00001.JPG",
            "DSC00001.JPG"
        ]
    );
    let exposures: Vec<u64> = photos.iter().map(|p| p.exposure).collect();
    // Ambiguous under one name: three exposures, each with one JPEG; each
    // JPEG is marked so.
    assert_eq!(exposures, [1, 2, 3, 3, 2, 1]);
    assert_capture_requests(&photos, &requests);
    let ambiguous: Vec<Vec<u64>> = photos.iter().map(|p| p.ambiguous.clone()).collect();
    assert_eq!(
        ambiguous,
        [vec![], vec![], vec![], vec![1, 2, 3], vec![1, 2], vec![1]]
    );
    assert_capture_timeouts(&helper, &other, &requests[3..]);
}

fn assert_capture_requests(photos: &[Captured], requests: &[u64]) {
    for photo in photos {
        assert_eq!(
            photo.request,
            Some(requests[(photo.exposure - 1) as usize]),
            "{photo:?}"
        );
    }
}

fn assert_capture_timeouts(helper: &Helper, before_last_photo: &[Option<Event>], requests: &[u64]) {
    assert!(
        !before_last_photo
            .iter()
            .any(|event| matches!(event, Some(Event::CaptureFailed { .. }))),
        "both requests must still be open when the JPEGs arrive: {before_last_photo:?}"
    );
    let deadline = Instant::now() + WAIT;
    for expected in requests {
        loop {
            match helper.next_event(deadline.saturating_duration_since(Instant::now())) {
                Some(Event::CaptureFailed { error, request, .. }) => {
                    assert_eq!(error.kind, ErrorKind::Timeout);
                    assert_eq!(request, Some(*expected));
                    break;
                }
                Some(event) => assert!(Instant::now() < deadline, "{event:?}"),
                None => panic!("request {expected} did not time out"),
            }
        }
    }
}

/// A Canon EOS body as libgphoto2 drives it: an experimental path, Save to
/// "Internal RAM" or "Memory card".
fn canon() -> MockSpec {
    MockSpec {
        model: "Canon EOS R6".into(),
        experimental: true,
        capture_target: Some("Internal RAM".into()),
        capture_target_choices: vec!["Internal RAM".into(), "Memory card".into()],
        ..MockSpec::default()
    }
}

#[test]
fn an_experimental_camera_is_not_opened_without_the_opt_in() {
    let dir = tempfile::tempdir().unwrap();
    // Nothing of the camera is read before the refusal (a settings read
    // prepares an EOS body for capture).
    let reads = dir.path().join("config-reads");
    let spec = MockSpec {
        body_shots_ms: vec![0],
        config_reads: Some(reads.clone()),
        ..canon()
    };
    let helper = start(&spec, dir.path());
    let refused = helper.connect().unwrap_err();
    assert!(!reads.exists(), "the camera was read before the refusal");
    assert_eq!(refused.kind, ErrorKind::Unsupported);
    assert!(
        refused.message.contains("Preferences"),
        "{}",
        refused.message
    );
    std::thread::sleep(Duration::from_millis(300));
    assert!(helper.nothing_downloaded());
}

#[test]
fn an_experimental_camera_without_a_card_is_not_opened() {
    let dir = tempfile::tempdir().unwrap();
    let spec = MockSpec {
        no_card: true,
        body_shots_ms: vec![0],
        ..canon()
    };
    let helper = start(&spec, dir.path());
    let refused = helper.connect_with(true).unwrap_err();
    assert_eq!(refused.kind, ErrorKind::Unsupported);
    assert!(
        refused.message.contains("no card in"),
        "{}",
        refused.message
    );
    std::thread::sleep(Duration::from_millis(300));
    assert!(helper.nothing_downloaded());
}

#[test]
fn an_experimental_camera_listing_only_its_virtual_storage_is_not_opened() {
    let dir = tempfile::tempdir().unwrap();
    // A Canon without a card lists its virtual storage; one whose storage
    // says nothing of being a card is no card either.
    for storages in [
        vec![Storage {
            id: Some(VIRTUAL_STORAGE),
            ..Storage::card()
        }],
        vec![Storage {
            removable: None,
            ..Storage::card()
        }],
    ] {
        let spec = MockSpec {
            storages: Some(storages),
            body_shots_ms: vec![0],
            ..canon()
        };
        let helper = start(&spec, dir.path());
        let refused = helper.connect_with(true).unwrap_err();
        assert!(
            refused.message.contains("no card in"),
            "{}",
            refused.message
        );
        assert!(helper.nothing_downloaded());
    }
}

#[test]
fn an_experimental_camera_whose_capture_destination_is_not_the_card_is_not_opened() {
    let dir = tempfile::tempdir().unwrap();
    // Save to set to the card and a card in, but the camera still captures
    // to the computer's side, or does not say where.
    for destination in ["4", ""] {
        let spec = MockSpec {
            capture_destination: Some(destination.into()),
            body_shots_ms: vec![0],
            ..canon()
        };
        let helper = start(&spec, dir.path());
        assert_eq!(
            helper.connect_with(true).unwrap_err().kind,
            ErrorKind::Unsupported
        );
        assert!(helper.nothing_downloaded());
    }
}

#[test]
fn an_experimental_camera_whose_save_to_cannot_take_the_card_is_not_opened() {
    let dir = tempfile::tempdir().unwrap();
    // Already on the card, but the card cannot be chosen: refused all the
    // same (the opt-in needs Save to set by Rawtonic).
    let spec = MockSpec {
        capture_target: Some("Memory card".into()),
        capture_target_choices: vec!["Internal RAM".into()],
        body_shots_ms: vec![0],
        ..canon()
    };
    let helper = start(&spec, dir.path());
    let refused = helper.connect_with(true).unwrap_err();
    assert_eq!(refused.kind, ErrorKind::Unsupported);
    assert!(refused.message.contains("Save to"), "{}", refused.message);
    assert!(helper.nothing_downloaded());
}

#[test]
fn an_experimental_camera_with_a_card_connects_on_the_card_and_frees_nothing() {
    let dir = tempfile::tempdir().unwrap();
    // A transfer queue on the driver side too: the helper must not ask to
    // free even then.
    let spec = MockSpec {
        queue_limit: Some(10),
        ..canon()
    };
    let helper = start(&spec, dir.path());
    let status = match helper.connect_with(true).unwrap() {
        Reply::Connected { status } => status,
        other => panic!("{other:?}"),
    };
    assert!(status.experimental);
    assert_eq!(status.capture_target.as_deref(), Some("Memory card"));
    helper.capture();
    let photo = helper.photos(1).0.remove(0);
    let release = Request::Release {
        connection: photo.connection,
        download: photo.download,
        camera_folder: photo.camera_folder.clone(),
        camera_name: photo.camera_name.clone(),
    };
    assert_eq!(
        helper.client.request(release, WAIT).unwrap(),
        Reply::Released { freed: false }
    );
    // Switching Save to to the camera's memory is refused as anywhere.
    let set = Request::SetSetting {
        key: "capturetarget".into(),
        value: "Internal RAM".into(),
    };
    assert!(helper.client.request(set, WAIT).is_err());
}

#[test]
fn an_experimental_shot_without_its_photo_is_reported_as_kept_on_the_card() {
    let dir = tempfile::tempdir().unwrap();
    let spec = MockSpec {
        lost_shots: vec![1],
        ..canon()
    };
    let helper = start_with(&spec, dir.path(), 500);
    helper.connect_with(true).unwrap();
    let request = helper.capture();
    match helper.next_event(Duration::from_secs(5)) {
        Some(Event::CaptureFailed {
            error, request: r, ..
        }) => {
            assert_eq!(error.kind, ErrorKind::Timeout);
            assert_eq!(r, Some(request));
            assert!(
                error.message.contains(&format!("Shot {request} ")),
                "{}",
                error.message
            );
            assert!(error.message.contains("memory card"), "{}", error.message);
        }
        other => panic!("{other:?}"),
    }
}

/// A known limit, said in the UI and the docs: libgphoto2 gives no exposure
/// identity, so photos answer the app's shots in order. When an app shot's
/// report is lost and a photo taken on the body arrives before its timeout,
/// that photo is taken as the app shot's and no "not received" follows (the
/// camera test reports such steps as not certain on the experimental path).
#[test]
fn an_experimental_lost_shot_is_hidden_by_a_body_photo_arriving_meanwhile() {
    let dir = tempfile::tempdir().unwrap();
    let spec = MockSpec {
        lost_shots: vec![1],
        body_shots_ms: vec![400],
        ..canon()
    };
    let helper = start_with(&spec, dir.path(), 2000);
    helper.connect_with(true).unwrap();
    let request = helper.capture();
    let (photos, _) = helper.photos(1);
    assert_eq!(photos[0].request, Some(request));
    std::thread::sleep(Duration::from_millis(2300));
    assert!(
        helper.next_event(Duration::from_millis(200)).is_none(),
        "no shot reported as not received"
    );
}

#[test]
fn a_camera_without_a_card_is_not_opened() {
    let dir = tempfile::tempdir().unwrap();
    // "Save to" says the card, but none is in: it would keep photos in memory.
    let spec = MockSpec {
        capture_target: Some("card+sdram".into()),
        no_card: true,
        body_shots_ms: vec![0],
        ..MockSpec::default()
    };
    let helper = start(&spec, dir.path());
    assert_eq!(helper.connect().unwrap_err().kind, ErrorKind::Unsupported);
    std::thread::sleep(Duration::from_millis(300));
    let incoming = helper.staging.join(staging::INCOMING);
    assert!(!incoming.exists() || std::fs::read_dir(&incoming).unwrap().next().is_none());
}

#[test]
fn a_card_taken_out_during_the_connection_stops_firing_and_reading() {
    let dir = tempfile::tempdir().unwrap();
    let spec = MockSpec {
        capture_target: Some("card+sdram".into()),
        card_out_after_ms: Some(500),
        // Fired on the body right after the card came out.
        body_shots_ms: vec![600],
        ..MockSpec::default()
    };
    let helper = start(&spec, dir.path());
    helper.connect().unwrap();
    helper.capture();
    assert_eq!(helper.photos(1).0.len(), 1);
    // Found before the camera is read again, and said once.
    match helper.next_event(Duration::from_secs(5)) {
        Some(Event::CaptureFailed { error, .. }) => assert_eq!(error.kind, ErrorKind::Unsupported),
        other => panic!("{other:?}"),
    }
    assert_eq!(
        helper
            .client
            .request(Request::Capture, WAIT)
            .unwrap_err()
            .kind,
        ErrorKind::Unsupported
    );
    // The shot fired on the body afterwards stays in the camera.
    std::thread::sleep(Duration::from_millis(500));
    let incoming = helper.staging.join(staging::INCOMING);
    let files = std::fs::read_dir(&incoming).unwrap().count();
    assert_eq!(files, 1, "only the photo from before");
}

#[test]
fn a_camera_whose_save_to_cannot_be_read_is_not_read_or_fired() {
    let dir = tempfile::tempdir().unwrap();
    let spec = MockSpec {
        capture_target: Some("card+sdram".into()),
        target_read_fails: true,
        body_shots_ms: vec![100],
        ..MockSpec::default()
    };
    let helper = start(&spec, dir.path());
    assert!(
        helper.connect().is_err(),
        "not opened while it cannot be told"
    );
    std::thread::sleep(Duration::from_millis(300));
    let incoming = helper.staging.join(staging::INCOMING);
    assert!(!incoming.exists() || std::fs::read_dir(&incoming).unwrap().next().is_none());
}

#[test]
fn a_camera_unplugged_during_the_memory_check_is_reported_disconnected() {
    let dir = tempfile::tempdir().unwrap();
    let spec = MockSpec {
        capture_target: Some("card+sdram".into()),
        unplug_after: Some(1),
        ..MockSpec::default()
    };
    let helper = start(&spec, dir.path());
    helper.connect().unwrap();
    helper.capture();
    assert_eq!(helper.photos(1).0.len(), 1);
    match helper.next_event(WAIT) {
        Some(Event::Disconnected { error }) => assert_eq!(error.kind, ErrorKind::Disconnected),
        other => panic!("{other:?}"),
    }
}

#[test]
fn what_the_camera_reported_before_a_shot_is_taken_in_before_firing() {
    let dir = tempfile::tempdir().unwrap();
    // A shot fired on the body just before the app's, on a driver that
    // drops unread reports when it fires.
    let spec = MockSpec {
        fire_drops_reports: true,
        event_delay_ms: 0,
        ..MockSpec::default()
    };
    let helper = start(&spec, dir.path());
    helper.connect().unwrap();
    helper.capture();
    helper.capture();
    // Both arrive: the second fire would have dropped the first's report.
    assert_eq!(helper.photos(2).0.len(), 2);
}

#[test]
fn raw_and_jpeg_under_reused_names_answer_their_own_requests() {
    let dir = tempfile::tempdir().unwrap();
    // Every exposure is DSC00001.ARW + DSC00001.JPG.
    let spec = MockSpec {
        raw_and_jpeg: true,
        restart_numbering_every: Some(1),
        ..MockSpec::default()
    };
    let helper = start_with(&spec, dir.path(), 1500);
    helper.connect().unwrap();
    helper.capture();
    helper.capture();
    let (photos, other) = helper.photos(4);
    assert_eq!(photos.len(), 4, "{other:?}");
    assert!(photos.iter().all(|p| p.requested));
    let exposures: Vec<u64> = photos.iter().map(|p| p.exposure).collect();
    assert_eq!(exposures, [1, 1, 2, 2]);
    // Both requests answered: none times out.
    std::thread::sleep(Duration::from_millis(1700));
    assert!(
        helper.next_event(Duration::from_millis(100)).is_none(),
        "no request left without its photos"
    );
}

#[test]
fn shots_fired_on_the_body_are_downloaded_too() {
    let dir = tempfile::tempdir().unwrap();
    let spec = MockSpec {
        body_shots_ms: vec![50, 120],
        ..MockSpec::default()
    };
    let helper = start(&spec, dir.path());
    helper.connect().unwrap();
    let (photos, _) = helper.photos(2);
    assert_eq!(photos.len(), 2);
    assert!(
        photos
            .iter()
            .all(|p| !p.requested && p.ms_to_event.is_none())
    );
}

#[test]
fn a_camera_without_a_separate_trigger_is_captured_the_blocking_way() {
    let dir = tempfile::tempdir().unwrap();
    let spec = MockSpec {
        no_trigger: true,
        ..MockSpec::default()
    };
    let helper = start(&spec, dir.path());
    helper.connect().unwrap();
    helper.capture();
    helper.capture();
    let (photos, _) = helper.photos(2);
    assert_eq!(photos.len(), 2);
    assert!(photos.iter().all(|p| p.requested));
}

#[test]
fn a_late_photo_is_not_fired_again_and_a_lost_one_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    let spec = MockSpec {
        lost_shots: vec![2],
        late_shots: vec![1],
        late_ms: 600,
        ..MockSpec::default()
    };
    let helper = start_with(&spec, dir.path(), 300);
    helper.connect().unwrap();
    helper.capture();
    helper.capture();
    // Shot 1 comes after the shot timeout: both requests are reported as
    // failed, the late file still arrives (as a body shot then), and
    // nothing is fired a second time: one photo for two requests, since
    // shot 2 was lost.
    let mut failed = 0;
    let mut photos = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        match helper.incoming.recv_timeout(Duration::from_millis(100)) {
            Ok(Incoming::Event(Event::CaptureFailed {
                error, exposure, ..
            })) => {
                assert_eq!(error.kind, ErrorKind::Timeout);
                assert_eq!(exposure, None, "a shot that never came has no exposure");
                failed += 1;
            }
            Ok(Incoming::Event(Event::Captured { captured })) => photos.push(captured),
            _ => {}
        }
    }
    assert_eq!(failed, 2);
    assert_eq!(photos.len(), 1);
    assert_eq!(photos[0].camera_name, "DSC00001.ARW");
}

#[test]
fn a_camera_another_program_holds_is_reported_as_busy() {
    let dir = tempfile::tempdir().unwrap();
    let spec = MockSpec {
        busy: true,
        ..MockSpec::default()
    };
    let helper = start(&spec, dir.path());
    assert_eq!(helper.connect().unwrap_err().kind, ErrorKind::Busy);
    assert_eq!(
        helper
            .client
            .request(Request::Capture, WAIT)
            .unwrap_err()
            .kind,
        ErrorKind::NotConnected
    );
}

#[test]
fn settings_fixed_on_the_body_are_shown_and_refused() {
    let dir = tempfile::tempdir().unwrap();
    let spec = MockSpec {
        read_only: vec!["aperture".into()],
        ..MockSpec::default()
    };
    let helper = start(&spec, dir.path());
    helper.connect().unwrap();
    let Reply::Settings { settings } = helper.client.request(Request::Settings, WAIT).unwrap()
    else {
        panic!()
    };
    assert!(settings.iter().any(|s| s.key == "aperture" && s.read_only));
    let set = |key: &str, value: &str| {
        helper.client.request(
            Request::SetSetting {
                key: key.into(),
                value: value.into(),
            },
            WAIT,
        )
    };
    assert_eq!(
        set("aperture", "f/4").unwrap_err().kind,
        ErrorKind::ReadOnly
    );
    assert_eq!(set("iso", "12").unwrap_err().kind, ErrorKind::BadValue);
    assert_eq!(
        set("iso", "400").unwrap(),
        Reply::SettingSet {
            value: Some("400".into())
        }
    );
}

fn set_iso(helper: &Helper, value: &str) -> Reply {
    helper
        .client
        .request(
            Request::SetSetting {
                key: "iso".into(),
                value: value.into(),
            },
            WAIT,
        )
        .unwrap()
}

fn iso_now(helper: &Helper) -> String {
    let Reply::Settings { settings } = helper.client.request(Request::Settings, WAIT).unwrap()
    else {
        panic!()
    };
    settings.into_iter().find(|s| s.key == "iso").unwrap().value
}

#[test]
fn a_set_setting_is_read_back_past_the_camera_library_s_stale_reading() {
    // libgphoto2 answers a property from its last reading for 2 s: read
    // right after the set, the camera seemed to keep its value (a7 III,
    // 2026-10-20).
    let dir = tempfile::tempdir().unwrap();
    let spec = MockSpec {
        stale_readback_ms: 1000,
        ..MockSpec::default()
    };
    let helper = start(&spec, dir.path());
    helper.connect().unwrap();
    let started = Instant::now();
    assert_eq!(
        set_iso(&helper, "400"),
        Reply::SettingSet {
            value: Some("400".into())
        }
    );
    assert!(started.elapsed() >= Duration::from_millis(900));
    assert_eq!(iso_now(&helper), "400");
}

#[test]
fn a_value_the_camera_kept_is_reported_with_the_value_it_has() {
    // From Auto ISO a Sony body shooting RAW ignores a Multi Frame NR ISO.
    let dir = tempfile::tempdir().unwrap();
    let auto = "Auto ISO".to_string();
    let mfnr = "100 Multi Frame Noise Reduction".to_string();
    let spec = MockSpec {
        iso: Some((
            auto.clone(),
            vec![auto.clone(), "100".into(), "200".into(), mfnr.clone()],
        )),
        kept_values: vec![mfnr.clone()],
        ..MockSpec::default()
    };
    let helper = start(&spec, dir.path());
    helper.connect().unwrap();
    assert_eq!(
        set_iso(&helper, &mfnr),
        Reply::SettingSet {
            value: Some(auto.clone())
        }
    );
    assert_eq!(
        set_iso(&helper, "200"),
        Reply::SettingSet {
            value: Some("200".into())
        }
    );
}

#[test]
fn photos_keep_coming_while_a_setting_is_read_back() {
    let dir = tempfile::tempdir().unwrap();
    let spec = MockSpec {
        stale_readback_ms: 2000,
        event_delay_ms: 300,
        ..MockSpec::default()
    };
    let helper = start(&spec, dir.path());
    helper.connect().unwrap();
    let request = helper.capture();
    let (photo_at, set_at) = std::thread::scope(|scope| {
        let client = &helper.client;
        let set = scope.spawn(move || {
            let set = Request::SetSetting {
                key: "iso".into(),
                value: "400".into(),
            };
            client.request(set, WAIT).unwrap();
            Instant::now()
        });
        let (photos, _) = helper.photos(1);
        assert_eq!(photos[0].request, Some(request));
        (Instant::now(), set.join().unwrap())
    });
    assert!(photo_at < set_at, "the photo waited for the read-back");
}

#[test]
fn an_unplugged_camera_is_reported_and_closed() {
    let dir = tempfile::tempdir().unwrap();
    let spec = MockSpec {
        unplug_after: Some(1),
        ..MockSpec::default()
    };
    let helper = start(&spec, dir.path());
    helper.connect().unwrap();
    helper.capture();
    let (photos, _) = helper.photos(1);
    assert_eq!(photos.len(), 1);
    match helper.next_event(WAIT) {
        Some(Event::Disconnected { error }) => assert_eq!(error.kind, ErrorKind::Disconnected),
        other => panic!("{other:?}"),
    }
    assert_eq!(
        helper
            .client
            .request(Request::Capture, WAIT)
            .unwrap_err()
            .kind,
        ErrorKind::NotConnected
    );
}

#[test]
fn a_crash_mid_download_leaves_no_file_to_ingest_and_keeps_the_part() {
    let dir = tempfile::tempdir().unwrap();
    let spec = MockSpec {
        abort_mid_download: Some(2),
        ..MockSpec::default()
    };
    let helper = start(&spec, dir.path());
    helper.connect().unwrap();
    helper.capture();
    helper.capture();
    let (photos, other) = helper.photos(2);
    assert_eq!(photos.len(), 1);
    assert_eq!(other.last(), Some(&None), "the helper ended");
    assert_eq!(
        helper
            .client
            .request(Request::Capture, WAIT)
            .unwrap_err()
            .kind,
        ErrorKind::Disconnected
    );
    let recovered = staging::recover(&helper.staging).unwrap();
    assert_eq!(recovered.complete, vec![photos[0].path.clone()]);
    assert_eq!(recovered.incomplete.len(), 1);
    assert!(recovered.incomplete[0].starts_with(helper.staging.join(staging::INCOMPLETE)));
}

#[test]
fn a_crash_before_the_app_heard_of_a_photo_leaves_it_to_ingest() {
    let dir = tempfile::tempdir().unwrap();
    let spec = MockSpec {
        abort_before_event: Some(1),
        ..MockSpec::default()
    };
    let helper = start(&spec, dir.path());
    helper.connect().unwrap();
    helper.capture();
    let (photos, other) = helper.photos(1);
    assert!(photos.is_empty());
    assert_eq!(other.last(), Some(&None), "the helper ended");
    let recovered = staging::recover(&helper.staging).unwrap();
    assert_eq!(recovered.complete.len(), 1);
    assert_eq!(recovered.complete[0].file_name().unwrap(), "DSC00001.ARW");
    assert!(recovered.incomplete.is_empty());
}

#[test]
fn a_killed_helper_fails_waiting_requests_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let helper = start(&MockSpec::default(), dir.path());
    helper.connect().unwrap();
    helper.client.kill();
    assert!(helper.exited().is_some());
    let started = Instant::now();
    let error = helper.client.request(Request::Settings, WAIT).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Disconnected);
    assert!(started.elapsed() < Duration::from_secs(2));
}

/// A helper that ended is reaped even when the end of its output was heard
/// first (else it stays a zombie while the app keeps its client).
#[cfg(unix)]
#[test]
fn an_ended_helper_is_reaped() {
    let dir = tempfile::tempdir().unwrap();
    let helper = start(&MockSpec::default(), dir.path());
    let pid = helper.client.pid().to_string();
    let _ = helper.client.request(Request::Shutdown, WAIT);
    assert!(helper.exited().is_some());
    let state = || {
        let out = std::process::Command::new("ps")
            .args(["-o", "stat=", "-p", &pid])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    let deadline = Instant::now() + Duration::from_secs(3);
    while !state().is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(state(), "", "the ended helper is still a process (zombie)");
}

#[test]
fn live_view_frames_arrive_while_on() {
    let dir = tempfile::tempdir().unwrap();
    let helper = start(&MockSpec::default(), dir.path());
    helper.connect().unwrap();
    helper
        .client
        .request(Request::LiveView { on: true }, WAIT)
        .unwrap();
    let mut frames = 0;
    let deadline = Instant::now() + WAIT;
    while frames < 3 && Instant::now() < deadline {
        if let Ok(Incoming::LiveView(jpeg)) = helper.incoming.recv_timeout(WAIT) {
            assert_eq!(&jpeg[..2], [0xff, 0xd8]);
            frames += 1;
        }
    }
    assert_eq!(frames, 3);
    helper
        .client
        .request(Request::LiveView { on: false }, WAIT)
        .unwrap();
    // Without live view a camera that has none refuses it.
    let none = start(
        &MockSpec {
            preview: false,
            ..MockSpec::default()
        },
        dir.path(),
    );
    none.connect().unwrap();
    assert_eq!(
        none.client
            .request(Request::LiveView { on: true }, WAIT)
            .unwrap_err()
            .kind,
        ErrorKind::Unsupported
    );
}

/// Live-view frames (and whether live view stopped) for `span`.
fn frames_for(helper: &Helper, span: Duration) -> (usize, bool) {
    let mut frames = 0;
    let mut stopped = false;
    let deadline = Instant::now() + span;
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match helper.incoming.recv_timeout(left) {
            Ok(Incoming::LiveView(_)) => frames += 1,
            Ok(Incoming::Event(Event::LiveViewStopped { .. })) => stopped = true,
            _ => {}
        }
    }
    (frames, stopped)
}

#[test]
fn live_view_event_reads_can_be_spaced_out() {
    // Each event read takes 300 ms, as libgphoto2's Fujifilm event wait does
    // even when asked for 1 ms: a frame per read, about 3 a second.
    let dir = tempfile::tempdir().unwrap();
    let spec = MockSpec {
        event_poll_ms: 300,
        ..MockSpec::default()
    };
    // How fast a frame itself is depends on the machine (a timer sleep of
    // 20 ms takes 100 to 170 ms on a loaded Mac mini), so the test checks no
    // absolute frame count: the one bound is what the mock enforces (a read
    // takes at least 300 ms), the other is the two runs against each other.
    let span = Duration::from_millis(3000);
    let run = |extra: &[(&str, &str)]| {
        let helper = start_with_env(&spec, dir.path(), 60_000, extra);
        helper.connect().unwrap();
        helper
            .client
            .request(Request::LiveView { on: true }, WAIT)
            .unwrap();
        let (frames, stopped) = frames_for(&helper, span);
        assert!(!stopped);
        frames
    };
    let every_frame = run(&[]);
    // One frame per read of at least 300 ms, however fast the machine is.
    let most = span.as_millis() as usize / 300 + 1;
    assert!(every_frame <= most, "{every_frame} frames, at most {most}");
    // The experiment reads them once a second: frames in between, at least
    // half as many again as with a read after every frame (a poll interval
    // that is ignored gives the same count).
    let spaced = run(&[("RAWTONIC_TETHER_LV_EXPERIMENT", "poll-ms=1000")]);
    assert!(
        spaced * 2 >= every_frame * 3 && spaced > every_frame,
        "{spaced} frames (every frame: {every_frame})"
    );
}

#[test]
fn live_view_goes_on_through_tolerated_frame_failures() {
    // After a shot, three frames fail before the camera has frames again.
    let dir = tempfile::tempdir().unwrap();
    let spec = MockSpec {
        live_view_gap_after_shot: 3,
        ..MockSpec::default()
    };
    let run = |extra: &[(&str, &str)]| {
        let helper = start_with_env(&spec, dir.path(), 60_000, extra);
        helper.connect().unwrap();
        helper
            .client
            .request(Request::LiveView { on: true }, WAIT)
            .unwrap();
        helper.capture();
        frames_for(&helper, Duration::from_millis(600))
    };
    // As before: the first failed frame stops live view.
    let (_, stopped) = run(&[]);
    assert!(stopped);
    let (frames, stopped) = run(&[("RAWTONIC_TETHER_LV_EXPERIMENT", "tolerate=5")]);
    assert!(!stopped && frames > 0, "{frames} frames, stopped {stopped}");
}

#[test]
fn the_live_view_sequence_reports_each_phase_and_writes_a_new_trace() {
    let dir = tempfile::tempdir().unwrap();
    // A trace file already there is kept; the helper writes FILE.2.
    let trace = dir.path().join("trace.txt");
    std::fs::write(&trace, b"mine").unwrap();
    let out = dir.path().join("out");
    // Live view never comes back after a shot (the X-H2S's symptom).
    let spec = MockSpec {
        live_view_gap_after_shot: 1000,
        ..MockSpec::default()
    };
    let output = std::process::Command::new(HELPER)
        .args([
            "liveview",
            "--mock",
            "--seconds",
            "2",
            "--shots",
            "1",
            "--out",
        ])
        .arg(&out)
        .env(
            "RAWTONIC_TETHER_MOCK",
            serde_json::to_string(&spec).unwrap(),
        )
        .env("RAWTONIC_TETHER_TRACE", &trace)
        .output()
        .unwrap();
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let phases = report["phases"].as_array().unwrap();
    let names: Vec<&str> = phases
        .iter()
        .map(|p| p["phase"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        ["before shots", "shot 1", "started again"],
        "{report}"
    );
    assert!(phases[0]["frames"].as_u64().unwrap() > 3, "{report}");
    assert!(phases[0]["stopped"].as_array().unwrap().is_empty());
    let shot = &phases[1];
    assert_eq!(shot["framesAfterShot"], 0, "{report}");
    assert!(shot["request"].is_u64(), "{report}");
    let photos = report["photos"].as_array().unwrap();
    assert_eq!(photos.len(), 1, "{report}");
    assert_eq!(photos[0]["shot"], "shot 1", "{report}");
    assert_eq!(photos[0]["request"], shot["request"], "{report}");
    assert!(
        shot["stopped"][0]["error"]["message"]
            .as_str()
            .unwrap()
            .contains("no frame"),
        "{report}"
    );
    assert!(shot["turnedOnAgain"]["result"].is_string(), "{report}");
    assert_eq!(std::fs::read(&trace).unwrap(), b"mine");
    let written = std::fs::read_to_string(dir.path().join("trace.txt.2")).unwrap();
    assert!(
        written.contains("live view frame 1: 4 bytes in"),
        "{written}"
    );
    assert!(written.contains("live view stopped after"), "{written}");
}

#[test]
fn a_photo_that_comes_after_its_phase_still_belongs_to_its_shot() {
    let dir = tempfile::tempdir().unwrap();
    // The photo comes 2.5 s after the shot, fired half a second into a
    // 2 s phase: it arrives in a later phase.
    let spec = MockSpec {
        event_delay_ms: 2500,
        ..MockSpec::default()
    };
    let output = std::process::Command::new(HELPER)
        .args([
            "liveview",
            "--mock",
            "--seconds",
            "2",
            "--shots",
            "1",
            "--out",
        ])
        .arg(dir.path().join("out"))
        .env(
            "RAWTONIC_TETHER_MOCK",
            serde_json::to_string(&spec).unwrap(),
        )
        .output()
        .unwrap();
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let photos = report["photos"].as_array().unwrap();
    assert_eq!(photos.len(), 1, "{report}");
    assert_eq!(photos[0]["shot"], "shot 1", "{report}");
    assert_ne!(photos[0]["arrivedIn"], "shot 1", "{report}");
    assert!(
        photos[0]["msAfterFire"].as_f64().unwrap() >= 2400.0,
        "{report}"
    );
}

/// The `liveview` sequence's photos with `spec`, 1.5 s phases, two shots.
fn sequence_photos(spec: &MockSpec) -> (Vec<serde_json::Value>, serde_json::Value) {
    let dir = tempfile::tempdir().unwrap();
    let output = std::process::Command::new(HELPER)
        .args([
            "liveview",
            "--mock",
            "--seconds",
            "1.5",
            "--shots",
            "2",
            "--out",
        ])
        .arg(dir.path().join("out"))
        .env("RAWTONIC_TETHER_MOCK", serde_json::to_string(spec).unwrap())
        .output()
        .unwrap();
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    (report["photos"].as_array().unwrap().clone(), report)
}

#[test]
fn the_sequence_waits_for_every_shot_and_its_companion_files() {
    // RAW+JPEG; the second shot's files come 4 s late, after the last phase
    // began; the first shot's two files must not count for it.
    let (photos, report) = sequence_photos(&MockSpec {
        raw_and_jpeg: true,
        late_shots: vec![2],
        late_ms: 4000,
        ..MockSpec::default()
    });
    let of = |shot: &str| photos.iter().filter(|p| p["shot"] == shot).count();
    assert_eq!((of("shot 1"), of("shot 2")), (2, 2), "{report}");
    assert!(photos.iter().all(|p| p["certain"] == true), "{report}");
}

#[test]
fn the_sequence_marks_a_photo_whose_shot_cannot_be_told() {
    // A reused name: shot 1 RAW only, shot 2 RAW+JPEG — the JPEG may be
    // either's.
    let (photos, report) = sequence_photos(&MockSpec {
        restart_numbering_every: Some(1),
        raw_and_jpeg: true,
        jpeg_from_shot: Some(2),
        ..MockSpec::default()
    });
    assert_eq!(photos.len(), 3, "{report}");
    let jpeg = photos.iter().find(|p| p["file"] == "DSC00001.JPG").unwrap();
    assert_eq!(jpeg["certain"], false, "{report}");
    assert!(jpeg["msAfterFire"].is_null(), "{report}");
    assert!(
        !jpeg["ambiguous"].as_array().unwrap().is_empty(),
        "{report}"
    );
    assert!(
        photos
            .iter()
            .filter(|p| p["file"] == "DSC00001.ARW")
            .all(|p| p["certain"] == true && p["msAfterFire"].is_number()),
        "{report}"
    );
}

#[test]
fn the_probe_never_writes_over_a_file_in_its_output_folder() {
    let dir = tempfile::tempdir().unwrap();
    let mine = dir.path().join("liveview-first.jpg");
    std::fs::write(&mine, b"mine").unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_rawtonic-tether"))
        .args([
            "probe",
            "--mock",
            "--shots",
            "0",
            "--live-view-frames",
            "2",
            "--out",
        ])
        .arg(dir.path())
        .output()
        .unwrap();
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(
        report["liveView"]["firstFrameFile"]
            .as_str()
            .unwrap()
            .starts_with("not saved"),
        "{report}"
    );
    assert_eq!(std::fs::read(&mine).unwrap(), b"mine");
}

#[test]
fn a_short_request_behind_a_long_capture_is_not_taken_for_a_hung_helper() {
    let dir = tempfile::tempdir().unwrap();
    // A camera that captures the blocking way, taking 1.5 s per photo.
    let spec = MockSpec {
        no_trigger: true,
        event_delay_ms: 1500,
        ..MockSpec::default()
    };
    let helper = start(&spec, dir.path());
    helper.connect().unwrap();
    let client = std::sync::Arc::new(helper.client);
    let capturing = client.clone();
    let capture = std::thread::spawn(move || capturing.request(Request::Capture, WAIT));
    std::thread::sleep(Duration::from_millis(100));
    // Its own answer takes milliseconds; it waits for the capture first.
    let settings = client.request(Request::Settings, Duration::from_millis(1000));
    assert!(
        matches!(settings, Ok(Reply::Settings { .. })),
        "{settings:?}"
    );
    assert!(matches!(
        capture.join().unwrap().unwrap(),
        Reply::Fired { .. }
    ));
    assert!(client.alive());
}

/// The app is gone while the helper cannot read the end of its requests (a
/// camera call that hangs keeps it from reading; here its input is simply
/// kept open by another process): it ends itself after its grace time —
/// also when its stderr pipe was closed with the app (a write there must
/// not stop the watchdog).
#[cfg(unix)]
#[test]
fn a_helper_whose_app_is_gone_ends_itself() {
    let dir = tempfile::tempdir().unwrap();
    // `sh` starts the helper (recording its pid) with an input that stays
    // open and exits a second later, as an app that quit or crashed.
    for stderr in ["2>/dev/null >/dev/null", "2>&1 >/dev/null | true"] {
        let pid_file = dir.path().join("pid");
        let _ = std::fs::remove_file(&pid_file);
        let script = format!(
            r#"sleep 30 </dev/null 2>/dev/null | sh -c 'echo $$ > "$1"; exec "$0" --mock' "$0" "$PID_FILE" {stderr} & sleep 1"#
        );
        std::process::Command::new("sh")
            .arg("-c")
            .arg(script)
            .arg(HELPER)
            .env("PID_FILE", &pid_file)
            .env("RAWTONIC_TETHER_PARENT_GRACE_MS", "200")
            .env("RAWTONIC_TETHER_MOCK", "{}")
            .output()
            .unwrap();
        // `sh` returned after its own second, not when the helper's input ends.
        let started = Instant::now();
        let pid = std::fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .to_string();
        let alive = || {
            std::process::Command::new("kill")
                .args(["-0", &pid])
                .status()
                .unwrap()
                .success()
        };
        while alive() && started.elapsed() < WAIT {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(!alive(), "the helper outlived its app ({stderr})");
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "ended by its grace, not its input ({stderr})"
        );
    }
}

/// A held camera (a library switch or disconnect is under way) delivers
/// nothing more and fires nothing, but still frees what was delivered.
#[test]
fn a_held_camera_delivers_nothing_more_and_still_frees_its_photos() {
    let dir = tempfile::tempdir().unwrap();
    let spec = MockSpec {
        queue_limit: Some(10),
        body_shots_ms: vec![300],
        ..MockSpec::default()
    };
    let helper = start(&spec, dir.path());
    helper.connect().unwrap();
    helper.capture();
    let (photos, _) = helper.photos(1);
    assert_eq!(
        helper.client.request(Request::Hold, WAIT).unwrap(),
        Reply::Ok
    );
    let refused = helper.client.request(Request::Capture, WAIT).unwrap_err();
    assert_eq!(refused.kind, ErrorKind::NotConnected);
    // The body shot after the hold is not downloaded.
    std::thread::sleep(Duration::from_millis(600));
    assert!(helper.photos(1).0.is_empty());
    let release = Request::Release {
        connection: photos[0].connection,
        download: photos[0].download,
        camera_folder: photos[0].camera_folder.clone(),
        camera_name: photos[0].camera_name.clone(),
    };
    assert_eq!(
        helper.client.request(release, WAIT).unwrap(),
        Reply::Released { freed: true }
    );
    assert_eq!(
        helper.client.request(Request::Disconnect, WAIT).unwrap(),
        Reply::Ok
    );
}

/// What the camera test's report and its transfer queue step rest on: the
/// body's firmware comes with the status, and a release says whether a
/// photo was freed — never on a camera without a transfer queue.
#[test]
fn the_status_names_the_firmware_and_a_release_says_whether_it_freed() {
    let dir = tempfile::tempdir().unwrap();
    let helper = start(&MockSpec::default(), dir.path());
    let Reply::Connected { status } = helper.connect().unwrap() else {
        panic!("not connected");
    };
    assert_eq!(status.firmware.as_deref(), Some("1.00"));
    assert!(!status.transfer_queue);
    helper.capture();
    let photo = helper.photos(1).0.remove(0);
    let release = Request::Release {
        connection: photo.connection,
        download: photo.download,
        camera_folder: photo.camera_folder.clone(),
        camera_name: photo.camera_name.clone(),
    };
    assert_eq!(
        helper.client.request(release, WAIT).unwrap(),
        Reply::Released { freed: false }
    );
}

/// A file that cannot be saved names its exposure: the camera test fails
/// the step that took it, also when its other file (RAW or JPEG) is in.
#[test]
fn a_file_that_cannot_be_saved_names_its_exposure() {
    let dir = tempfile::tempdir().unwrap();
    let helper = start(&MockSpec::default(), dir.path());
    helper.connect().unwrap();
    // The transfer folder cannot take files any more.
    let incoming = helper.staging.join(staging::INCOMING);
    let _ = std::fs::remove_dir_all(&incoming);
    std::fs::create_dir_all(incoming.parent().unwrap()).unwrap();
    std::fs::write(&incoming, b"not a folder").unwrap();
    helper.capture();
    match helper.next_event(WAIT) {
        Some(Event::CaptureFailed {
            error,
            exposure,
            ambiguous,
            ..
        }) => {
            assert_eq!(error.kind, ErrorKind::Storage, "{error:?}");
            assert_eq!(exposure.map(|(_, exposure)| exposure), Some(1));
            assert!(ambiguous.is_empty());
        }
        other => panic!("{other:?}"),
    }
}

/// A JPEG later than the shot timeout still belongs to its RAW's exposure:
/// it does not take a newer open request.
#[test]
fn a_companion_later_than_the_shot_timeout_keeps_its_exposure() {
    let dir = tempfile::tempdir().unwrap();
    let spec = MockSpec {
        raw_and_jpeg: true,
        jpeg_late_ms: 800,
        lost_shots: vec![2],
        ..MockSpec::default()
    };
    let helper = start_with(&spec, dir.path(), 600);
    helper.connect().unwrap();
    let first = helper.capture();
    std::thread::sleep(Duration::from_millis(300));
    let second = helper.capture();
    assert_ne!(first, second);
    let (photos, mut other) = helper.photos(2);
    // Both files answer the first request: the camera test matches its
    // shots by it.
    assert!(
        photos.iter().all(|p| p.request == Some(first)),
        "{photos:?}"
    );
    let exposures: Vec<(&str, u64)> = photos
        .iter()
        .map(|p| (p.camera_name.as_str(), p.exposure))
        .collect();
    assert_eq!(
        exposures,
        [("DSC00001.ARW", 1), ("DSC00001.JPG", 1)],
        "{other:?}"
    );
    let deadline = Instant::now() + WAIT;
    let timeouts = |other: &[Option<Event>]| {
        other
            .iter()
            .filter(|e| matches!(e, Some(Event::CaptureFailed { error, .. }) if error.kind == ErrorKind::Timeout))
            .count()
    };
    while Instant::now() < deadline && timeouts(&other) < 1 {
        other.push(helper.next_event(Duration::from_millis(200)));
    }
    assert_eq!(timeouts(&other), 1, "request 2 never came: {other:?}");
    assert!(other.iter().any(
        |e| matches!(e, Some(Event::CaptureFailed { request, .. }) if *request == Some(second))
    ));
}

/// Under a reused name, a RAW-only exposure and then a RAW+JPEG one: the
/// JPEG belongs to the second.
#[test]
fn a_change_from_raw_to_raw_and_jpeg_under_a_reused_name_keeps_the_jpeg_with_its_raw() {
    let dir = tempfile::tempdir().unwrap();
    let spec = MockSpec {
        restart_numbering_every: Some(1),
        raw_and_jpeg: true,
        jpeg_from_shot: Some(2),
        ..MockSpec::default()
    };
    let helper = start(&spec, dir.path());
    helper.connect().unwrap();
    helper.capture();
    helper.capture();
    let photos = helper.photos(3).0;
    let exposures: Vec<(&str, u64)> = photos
        .iter()
        .map(|p| (p.camera_name.as_str(), p.exposure))
        .collect();
    assert_eq!(
        exposures,
        [
            ("DSC00001.ARW", 1),
            ("DSC00001.ARW", 2),
            ("DSC00001.JPG", 2)
        ]
    );
    // Exposure 1 may have been RAW+JPEG with this JPEG: marked.
    let ambiguous: Vec<Vec<u64>> = photos.iter().map(|p| p.ambiguous.clone()).collect();
    assert_eq!(ambiguous, [vec![], vec![], vec![1, 2]]);
}

#[test]
fn a_camera_that_takes_one_shot_at_a_time_gets_every_shot_of_a_burst() {
    // A Sony a7 III in MF took one photo for five shots fired within 0.2 s:
    // fired while busy with the last, it takes no shot and says nothing.
    let dir = tempfile::tempdir().unwrap();
    let spec = MockSpec {
        ignores_triggers_while_busy: true,
        event_delay_ms: 200,
        ..MockSpec::default()
    };
    let helper = start(&spec, dir.path());
    helper.connect().unwrap();
    let requests: Vec<u64> = (0..5).map(|_| helper.capture()).collect();
    let (photos, _) = helper.photos(5);
    assert_eq!(
        photos.iter().map(|p| p.request).collect::<Vec<_>>(),
        requests.into_iter().map(Some).collect::<Vec<_>>()
    );
}

#[test]
fn a_camera_still_busy_with_the_last_shot_is_not_fired_again() {
    // A long exposure: the last shot's photo has not come when the wait
    // ends, so the next is refused as busy, not fired into nothing.
    let dir = tempfile::tempdir().unwrap();
    let spec = MockSpec {
        ignores_triggers_while_busy: true,
        event_delay_ms: 3000,
        ..MockSpec::default()
    };
    let helper = start(&spec, dir.path());
    helper.connect().unwrap();
    let first = helper.capture();
    let refused = helper.client.request(Request::Capture, WAIT).unwrap_err();
    assert_eq!(refused.kind, ErrorKind::Busy);
    let (photos, _) = helper.photos(1);
    assert_eq!(photos[0].request, Some(first));
    // Once it came, the camera is fired again.
    let second = helper.capture();
    let (photos, _) = helper.photos(1);
    assert_eq!(photos[0].request, Some(second));
}

#[test]
fn a_one_at_a_time_camera_is_fired_again_only_after_the_last_shot_s_jpeg() {
    // RAW+JPEG: the camera is still busy until its JPEG is handed over.
    let dir = tempfile::tempdir().unwrap();
    let spec = MockSpec {
        ignores_triggers_while_busy: true,
        raw_and_jpeg: true,
        jpeg_late_ms: 1000,
        ..MockSpec::default()
    };
    let helper = start(&spec, dir.path());
    helper.connect().unwrap();
    let requests: Vec<u64> = (0..3).map(|_| helper.capture()).collect();
    let (photos, _) = helper.photos(6);
    let mut answered: Vec<u64> = photos.iter().filter_map(|p| p.request).collect();
    answered.dedup();
    assert_eq!(answered, requests);
}

#[test]
fn a_one_at_a_time_camera_is_not_fired_between_a_body_shot_s_raw_and_jpeg() {
    let dir = tempfile::tempdir().unwrap();
    let spec = MockSpec {
        ignores_triggers_while_busy: true,
        raw_and_jpeg: true,
        jpeg_late_ms: 800,
        body_shots_ms: vec![100],
        ..MockSpec::default()
    };
    let helper = start(&spec, dir.path());
    helper.connect().unwrap();
    // The body shot's RAW, then a shot from the app before its JPEG.
    let (photos, _) = helper.photos(1);
    assert!(!photos[0].requested);
    let request = helper.capture();
    let (photos, _) = helper.photos(3);
    assert_eq!(
        photos.iter().filter(|p| p.request == Some(request)).count(),
        2,
        "{photos:?}"
    );
}

#[test]
fn a_one_at_a_time_camera_still_transferring_is_not_fired() {
    // The last shot's JPEG later than the wait: refused as busy, never
    // fired into a camera that takes no shot.
    let dir = tempfile::tempdir().unwrap();
    let spec = MockSpec {
        ignores_triggers_while_busy: true,
        raw_and_jpeg: true,
        jpeg_late_ms: 2500,
        ..MockSpec::default()
    };
    let helper = start(&spec, dir.path());
    helper.connect().unwrap();
    helper.capture();
    let (photos, _) = helper.photos(1);
    assert_eq!(photos[0].camera_name, "DSC00001.ARW");
    let refused = helper.client.request(Request::Capture, WAIT).unwrap_err();
    assert_eq!(refused.kind, ErrorKind::Busy);
}

#[test]
fn a_slow_set_is_read_back_after_it_returned() {
    // The read-back window starts when the set returned: a Sony body's set
    // steps for seconds, and the reading after it can still be stale.
    let dir = tempfile::tempdir().unwrap();
    let spec = MockSpec {
        set_delay_ms: 3500,
        stale_readback_ms: 1000,
        ..MockSpec::default()
    };
    let helper = start(&spec, dir.path());
    helper.connect().unwrap();
    assert_eq!(
        set_iso(&helper, "400"),
        Reply::SettingSet {
            value: Some("400".into())
        }
    );
}

fn release(p: &Captured) -> Request {
    Request::Release {
        connection: p.connection,
        download: p.download,
        camera_folder: p.camera_folder.clone(),
        camera_name: p.camera_name.clone(),
    }
}

/// The photos of a transfer queue (`MockSpec::queue_state`).
fn queue_now(state: &Path) -> Vec<String> {
    QueueState::read(state).unwrap().names()
}

/// Photos left in the camera's transfer queue (taken while no computer took
/// them; a GFX 50R keeps no other copy) are fetched at the connect, like
/// photos fired on the body, and stay on the camera until each is released.
#[test]
fn photos_left_in_the_transfer_queue_are_fetched_at_the_connect_and_kept_until_released() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("queue.json");
    let spec = MockSpec {
        queue_limit: Some(10),
        queued: vec!["DSCF0001.RAF".into(), "DSCF0002.RAF".into()],
        queue_state: Some(state.clone()),
        ..MockSpec::default()
    };
    let helper = start(&spec, dir.path());
    helper.connect().unwrap();
    let (photos, other) = helper.photos(2);
    assert!(other.is_empty(), "{other:?}");
    let names: Vec<_> = photos.iter().map(|p| p.camera_name.as_str()).collect();
    assert_eq!(names, ["DSCF0001.RAF", "DSCF0002.RAF"]);
    for photo in &photos {
        assert!(!photo.requested && photo.request.is_none());
        assert_eq!(std::fs::metadata(&photo.path).unwrap().len(), photo.size);
    }
    assert_eq!(photos[0].exposure + 1, photos[1].exposure);
    // Downloaded, not freed: the camera still has both.
    assert_eq!(queue_now(&state).len(), 2);
    assert_eq!(
        helper.client.request(release(&photos[0]), WAIT).unwrap(),
        Reply::Released { freed: true }
    );
    assert_eq!(queue_now(&state), ["DSCF0002.RAF"]);
    // Nothing more arrives (each photo once).
    std::thread::sleep(Duration::from_millis(300));
    assert!(helper.photos(1).0.is_empty());
}

/// A shot fired while the queue is still being fetched gets its own photo;
/// no queued photo is taken for it, also when the camera reports the queued
/// photos as new ones (libgphoto2's Fujifilm event wait), and each queued
/// photo arrives once.
#[test]
fn a_shot_fired_while_the_queue_is_fetched_gets_its_own_photo() {
    let dir = tempfile::tempdir().unwrap();
    let queued: Vec<String> = (1..=30).map(|n| format!("DSCF{n:04}.RAF")).collect();
    let spec = MockSpec {
        queue_limit: Some(100),
        queued: queued.clone(),
        queued_reported_ms: Some(0),
        report_twice: true,
        file_size: 512 * 1024,
        ..MockSpec::default()
    };
    let helper = start(&spec, dir.path());
    helper.connect().unwrap();
    let request = helper.capture();
    let (photos, other) = helper.photos(31);
    assert!(other.is_empty(), "{other:?}");
    let mine: Vec<_> = photos.iter().filter(|p| p.requested).collect();
    assert_eq!(mine.len(), 1);
    assert_eq!(mine[0].request, Some(request));
    assert_eq!(mine[0].camera_name, "DSC00001.ARW");
    let fetched: HashSet<_> = photos
        .iter()
        .filter(|p| !p.requested)
        .map(|p| p.camera_name.clone())
        .collect();
    assert_eq!(fetched.len(), 30);
    assert_eq!(fetched, queued.into_iter().collect());
    std::thread::sleep(Duration::from_millis(300));
    assert!(helper.photos(1).0.is_empty(), "a photo arrived twice");
}

/// A crash while the queue is fetched leaves the partial download as
/// incomplete (never ingested) and every photo on the camera: the next
/// helper fetches them all again.
#[test]
fn a_crash_while_the_queue_is_fetched_keeps_every_photo_on_the_camera() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("queue.json");
    let spec = MockSpec {
        queue_limit: Some(10),
        queued: vec!["Q1.RAF".into(), "Q2.RAF".into(), "Q3.RAF".into()],
        queue_state: Some(state.clone()),
        abort_mid_download: Some(2),
        ..MockSpec::default()
    };
    let helper = start(&spec, dir.path());
    helper.connect().unwrap();
    let (photos, other) = helper.photos(3);
    assert_eq!(photos.len(), 1);
    assert_eq!(other.last(), Some(&None), "the helper ended");
    assert_eq!(queue_now(&state).len(), 3, "nothing freed");
    let recovered = staging::recover(&helper.staging).unwrap();
    assert_eq!(recovered.complete, vec![photos[0].path.clone()]);
    assert_eq!(recovered.incomplete.len(), 1);
    // The next helper (the app starts one) fetches all three again; the
    // one fetched before is the same photo (the library takes it once).
    let again = start(
        &MockSpec {
            abort_mid_download: None,
            ..spec
        },
        dir.path(),
    );
    again.connect().unwrap();
    let (photos_again, _) = again.photos(3);
    let names: Vec<_> = photos_again
        .iter()
        .map(|p| p.camera_name.as_str())
        .collect();
    assert_eq!(names, ["Q1.RAF", "Q2.RAF", "Q3.RAF"]);
    assert_eq!(
        std::fs::read(&photos_again[0].path).unwrap(),
        std::fs::read(&recovered.complete[0]).unwrap()
    );
    assert_eq!(queue_now(&state).len(), 3);
}

/// A queue that cannot be listed does not stop the connect; it is
/// reported, and its photos stay on the camera.
#[test]
fn a_transfer_queue_that_cannot_be_listed_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    let spec = MockSpec {
        queue_limit: Some(10),
        queued: vec!["Q1.RAF".into()],
        queue_list_fails: true,
        queued_reported_ms: Some(100),
        ..MockSpec::default()
    };
    let helper = start(&spec, dir.path());
    helper.connect().unwrap();
    match helper.next_event(WAIT) {
        Some(Event::CaptureFailed {
            error,
            request: None,
            exposure: None,
            ..
        }) => assert!(error.message.contains("stay on the camera"), "{error:?}"),
        other => panic!("{other:?}"),
    }
    // A photo reported later could be one of the queue's: no shot is fired
    // whose photo could not be told from them.
    let refused = helper.client.request(Request::Capture, WAIT).unwrap_err();
    assert!(
        refused.message.contains("Connect the camera again"),
        "{refused:?}"
    );
    // What the camera reports still comes in (here the queued photo).
    std::thread::sleep(Duration::from_millis(300));
    let (photos, _) = helper.photos(1);
    assert!(!photos.is_empty() && !photos[0].requested, "{photos:?}");
}

/// A held camera fetches nothing more from its queue either.
#[test]
fn a_held_camera_fetches_nothing_more_from_its_queue() {
    let dir = tempfile::tempdir().unwrap();
    let spec = MockSpec {
        queue_limit: Some(100),
        queued: (1..=40).map(|n| format!("Q{n}.RAF")).collect(),
        ..MockSpec::default()
    };
    let helper = start(&spec, dir.path());
    helper.connect().unwrap();
    helper.client.request(Request::Hold, WAIT).unwrap();
    // One per turn of 20 ms: a few came before the hold, never all.
    std::thread::sleep(Duration::from_millis(500));
    let (photos, _) = helper.photos(40);
    assert!(photos.len() < 40, "{}", photos.len());
}

/// A queued photo and a new shot under one file name are different
/// exposures: the new shot's file keeps its request.
#[test]
fn a_new_shot_never_pairs_with_a_queued_photo_of_its_name() {
    let dir = tempfile::tempdir().unwrap();
    let spec = MockSpec {
        queue_limit: Some(10),
        queued: vec!["DSC00001.JPG".into()],
        ..MockSpec::default()
    };
    let helper = start(&spec, dir.path());
    helper.connect().unwrap();
    let queued = helper.photos(1).0.remove(0);
    assert_eq!(queued.camera_name, "DSC00001.JPG");
    let request = helper.capture();
    let shot = helper.photos(1).0.remove(0);
    assert_eq!(shot.camera_name, "DSC00001.ARW");
    assert_eq!(shot.request, Some(request));
    assert!(shot.requested && shot.ambiguous.is_empty());
    assert_ne!(shot.exposure, queued.exposure);
}

/// A photo left on the camera (freeing off) is the same photo when the next
/// connection fetches it from the queue: byte for byte, so the library
/// recognises it.
#[test]
fn a_photo_kept_on_the_camera_is_fetched_again_unchanged_after_a_reconnect() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("queue.json");
    let spec = MockSpec {
        queue_limit: Some(10),
        queue_state: Some(state.clone()),
        ..MockSpec::default()
    };
    let helper = start(&spec, dir.path());
    helper.connect().unwrap();
    helper.capture();
    let first = helper.photos(1).0.remove(0);
    let bytes = std::fs::read(&first.path).unwrap();
    assert_eq!(queue_now(&state), ["DSC00001.ARW"]);
    // The next helper (an app restart) finds it in the queue.
    drop(helper);
    let again = start(&spec, dir.path());
    again.connect().unwrap();
    let fetched = again.photos(1).0.remove(0);
    assert_eq!(fetched.camera_name, "DSC00001.ARW");
    assert!(!fetched.requested);
    assert_eq!(std::fs::read(&fetched.path).unwrap(), bytes);
}

/// A queued photo whose download failed stays a queued photo: reported
/// again later by the camera, it is fetched without taking the request of
/// a shot fired meanwhile.
#[test]
fn a_queued_photo_reported_after_a_failed_download_takes_no_shot_s_request() {
    let dir = tempfile::tempdir().unwrap();
    let spec = MockSpec {
        queue_limit: Some(10),
        queued: vec!["Q1.RAF".into()],
        failed_downloads: vec![1],
        queued_reported_ms: Some(400),
        event_delay_ms: 900,
        ..MockSpec::default()
    };
    let helper = start(&spec, dir.path());
    helper.connect().unwrap();
    match helper.next_event(WAIT) {
        Some(Event::CaptureFailed {
            request: None,
            exposure: Some(_),
            ..
        }) => {}
        other => panic!("{other:?}"),
    }
    let request = helper.capture();
    let (photos, other) = helper.photos(2);
    assert!(other.is_empty(), "{other:?}");
    let names: Vec<_> = photos.iter().map(|p| p.camera_name.as_str()).collect();
    assert_eq!(names, ["Q1.RAF", "DSC00001.ARW"]);
    assert!(!photos[0].requested && photos[0].request.is_none());
    assert_eq!(photos[1].request, Some(request));
}

/// After a reconnect that fetched a kept photo, a new shot under the same
/// (restarted) file name is a new photo with its own request.
#[test]
fn a_new_shot_after_a_reconnect_is_not_taken_for_the_kept_photo_of_its_name() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("queue.json");
    let spec = MockSpec {
        queue_limit: Some(10),
        queue_state: Some(state.clone()),
        ..MockSpec::default()
    };
    let helper = start(&spec, dir.path());
    helper.connect().unwrap();
    helper.capture();
    let kept = helper.photos(1).0.remove(0);
    drop(helper);
    let again = start(&spec, dir.path());
    again.connect().unwrap();
    let fetched = again.photos(1).0.remove(0);
    assert_eq!(fetched.camera_name, kept.camera_name);
    let request = again.capture();
    let new = again.photos(1).0.remove(0);
    assert_eq!(new.camera_name, kept.camera_name);
    assert_eq!(new.request, Some(request));
    assert_ne!(
        std::fs::read(&new.path).unwrap(),
        std::fs::read(&fetched.path).unwrap()
    );
}

/// After a queued photo was fetched, a file of its name the camera reports
/// again that cannot be downloaded (that photo again, or a new one) takes
/// no request: the shot fired meanwhile keeps its own.
#[test]
fn a_failed_report_under_a_queued_photo_s_name_takes_no_shot_s_request() {
    let dir = tempfile::tempdir().unwrap();
    let spec = MockSpec {
        queue_limit: Some(10),
        queued: vec!["Q1.RAF".into()],
        queued_reported_ms: Some(400),
        failed_downloads: vec![2],
        event_delay_ms: 900,
        ..MockSpec::default()
    };
    let helper = start(&spec, dir.path());
    helper.connect().unwrap();
    let queued = helper.photos(1).0.remove(0);
    assert_eq!(queued.camera_name, "Q1.RAF");
    let request = helper.capture();
    let (photos, other) = helper.photos(1);
    match other.as_slice() {
        [Some(Event::CaptureFailed { request: None, .. })] => {}
        other => panic!("{other:?}"),
    }
    assert_eq!(photos[0].camera_name, "DSC00001.ARW");
    assert_eq!(photos[0].request, Some(request));
}
