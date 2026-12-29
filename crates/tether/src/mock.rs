//! A scripted camera for tests and for running the app without one
//! (`rawtonic-tether --mock`, its script in `RAWTONIC_TETHER_MOCK` as JSON).
//! It behaves like the cases real bodies show: numbering that restarts,
//! shots fired on the body, a file that arrives late or never, settings
//! fixed on the body, a camera another program holds, an unplugged cable.
use crate::camera::{AbortPoint, Camera, CameraEvent, CameraFile, Driver, Fired};
use crate::protocol::{CameraInfo, CameraStatus, ErrorKind, Setting, TetherError};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MockSpec {
    pub model: String,
    pub port: String,
    /// Bytes per photo.
    pub file_size: usize,
    pub extension: String,
    /// The camera's file numbers start again after this many shots.
    pub restart_numbering_every: Option<u64>,
    /// From the shutter to the camera reporting the file.
    pub event_delay_ms: u64,
    /// Like cameras whose driver has no separate trigger: firing waits for
    /// the file itself.
    pub no_trigger: bool,
    /// Shots (1-based) whose file never arrives.
    pub lost_shots: Vec<u64>,
    /// Shots (1-based) whose file arrives this much later than usual.
    pub late_shots: Vec<u64>,
    pub late_ms: u64,
    /// Shots fired on the body, this many ms after the camera was opened.
    pub body_shots_ms: Vec<u64>,
    /// Another program holds the camera.
    pub busy: bool,
    /// Listing the cameras takes this long (a driver call that hangs).
    pub list_delay_ms: u64,
    /// The cable comes out after this many downloaded files.
    pub unplug_after: Option<u64>,
    /// The unplug shows only in requests, not in the event poll.
    pub quiet_unplug: bool,
    /// Settings fixed on the body.
    pub read_only: Vec<String>,
    /// The helper stops dead here (crash tests).
    pub abort_mid_download: Option<u64>,
    pub abort_before_event: Option<u64>,
    /// The camera refuses to fire as busy for this long after the connect.
    pub busy_for_ms: u64,
    /// The camera keeps each shot in a USB transfer queue of this many
    /// entries until it is released, and refuses to fire when it is full.
    pub queue_limit: Option<usize>,
    /// With `queue_limit`: the photos (file names) in the transfer queue
    /// when the camera is opened, taken while no computer took them.
    pub queued: Vec<String>,
    /// With `queue_limit`: a file that keeps the transfer queue (each
    /// photo's file name and shot, which its bytes come from) between
    /// connections and helper processes, as the camera's memory outlives
    /// both; read when the camera is opened (`queued` when there is none
    /// yet), written on every change.
    pub queue_state: Option<std::path::PathBuf>,
    /// The camera also reports the photos of its transfer queue as new ones
    /// this long after the connect (libgphoto2's Fujifilm event wait reports
    /// every object it has not listed itself).
    pub queued_reported_ms: Option<u64>,
    /// Downloads (1-based, counted per connection) that fail.
    pub failed_downloads: Vec<u64>,
    /// Listing the transfer queue fails.
    pub queue_list_fails: bool,
    /// Each file is reported a second time right after (as libgphoto2 does
    /// for Fujifilm bodies: object-list polling and the camera's event).
    pub report_twice: bool,
    /// Live view is offered.
    pub preview: bool,
    /// An event read that finds nothing takes at least this long, also when
    /// asked to wait less (libgphoto2's Fujifilm event wait ends with an
    /// interrupt read of up to 2 × 150 ms, also for a 1 ms wait).
    pub event_poll_ms: u64,
    /// After each shot this many live-view frames fail before frames come
    /// again (a large number: live view never comes back after a shot).
    pub live_view_gap_after_shot: u32,
    /// The body's serial number.
    pub serial: Option<String>,
    /// Its firmware version.
    pub firmware: Option<String>,
    /// No memory card in (a camera that then keeps photos in its memory).
    pub no_card: bool,
    /// The card is taken out this long after the connect.
    pub card_out_after_ms: Option<u64>,
    /// Save to cannot be read.
    pub target_read_fails: bool,
    /// Firing drops the reports the camera has made but nobody read yet
    /// (as libgphoto2's Canon EOS trigger clears its collected events).
    pub fire_drops_reports: bool,
    /// Each exposure gives a RAW and a JPEG file (same name, .JPG).
    pub raw_and_jpeg: bool,
    /// The JPEG comes this much after its RAW (else right after it): later
    /// exposures' files can come in between.
    pub jpeg_late_ms: u64,
    /// Hold JPEGs through this shutter release (1-based, even if its file
    /// is lost), then report them in order after the pending RAWs.
    pub release_jpegs_after_shot: Option<u64>,
    /// With `raw_and_jpeg`: JPEGs only from this shot on (the format
    /// changed on the body).
    pub jpeg_from_shot: Option<u64>,
    /// Its "Save to" (capturetarget: sdram or card+sdram), if it has one.
    pub capture_target: Option<String>,
    /// Save to's choices, if not sdram, card and card+sdram (a Canon EOS
    /// body: "Internal RAM", "Memory card").
    pub capture_target_choices: Vec<String>,
    /// Driven on a driver path no body was tested on yet, like libgphoto2's
    /// Canon EOS path (`CameraStatus::experimental`).
    pub experimental: bool,
    /// The storages it lists, if not one memory card (none with
    /// `no_card`); on an experimental path a card is looked for in them
    /// (`camera::card_in`) as the libgphoto2 driver does.
    pub storages: Option<Vec<crate::camera::Storage>>,
    /// On an experimental path, where the camera really puts a capture
    /// (`camera::CANON_DESTINATION`, "4" = the computer), if not what Save
    /// to says (empty: the camera does not tell).
    pub capture_destination: Option<String>,
    /// A file a line is appended to at every settings or status read (a
    /// test sees whether the camera was read at all).
    pub config_reads: Option<std::path::PathBuf>,
    /// ISO's value and choices, if not the default 100 of 100–800 (e.g. a
    /// Sony list: "Auto ISO", numbers, "… Multi Frame Noise Reduction").
    pub iso: Option<(String, Vec<String>)>,
    /// Values a set takes without an error while the camera keeps its value
    /// (a Sony body ignores Multi Frame NR ISOs when it shoots RAW).
    pub kept_values: Vec<String>,
    /// A shot fired while the last one has not been reported yet is not
    /// taken, without an error (a Sony a7 III in MF: five triggers within
    /// 0.2 s gave one photo); the helper then fires one shot at a time.
    pub ignores_triggers_while_busy: bool,
    /// A set takes this long (a Sony body steps through its values).
    pub set_delay_ms: u64,
    /// After a set, the settings still report the value before it for this
    /// long (libgphoto2 answers a property from its last reading for 2 s).
    pub stale_readback_ms: u64,
    /// A real photo to hand out (each shot gets its number appended, so no
    /// two are duplicates) instead of generated bytes — for UI checks.
    pub photo: Option<std::path::PathBuf>,
}

impl Default for MockSpec {
    fn default() -> Self {
        Self {
            model: "Mock Camera".into(),
            port: "usb:mock".into(),
            file_size: 64 * 1024,
            extension: "ARW".into(),
            restart_numbering_every: None,
            event_delay_ms: 5,
            no_trigger: false,
            lost_shots: vec![],
            late_shots: vec![],
            late_ms: 0,
            body_shots_ms: vec![],
            busy: false,
            list_delay_ms: 0,
            unplug_after: None,
            quiet_unplug: false,
            read_only: vec![],
            abort_mid_download: None,
            abort_before_event: None,
            busy_for_ms: 0,
            queue_limit: None,
            queued: vec![],
            queue_state: None,
            queued_reported_ms: None,
            failed_downloads: vec![],
            queue_list_fails: false,
            report_twice: false,
            preview: true,
            event_poll_ms: 0,
            live_view_gap_after_shot: 0,
            serial: Some("MOCK0001".into()),
            firmware: Some("1.00".into()),
            capture_target: None,
            capture_target_choices: vec![],
            experimental: false,
            storages: None,
            capture_destination: None,
            config_reads: None,
            raw_and_jpeg: false,
            jpeg_late_ms: 0,
            release_jpegs_after_shot: None,
            jpeg_from_shot: None,
            no_card: false,
            card_out_after_ms: None,
            target_read_fails: false,
            fire_drops_reports: false,
            photo: None,
            iso: None,
            kept_values: vec![],
            ignores_triggers_while_busy: false,
            stale_readback_ms: 0,
            set_delay_ms: 0,
        }
    }
}

pub struct MockDriver {
    pub spec: MockSpec,
}

impl Driver for MockDriver {
    fn library(&self) -> Option<String> {
        None
    }

    fn list(&mut self) -> Result<Vec<CameraInfo>, TetherError> {
        std::thread::sleep(Duration::from_millis(self.spec.list_delay_ms));
        Ok(vec![CameraInfo {
            model: self.spec.model.clone(),
            port: self.spec.port.clone(),
        }])
    }

    fn open(&mut self, port: Option<&str>) -> Result<Box<dyn Camera>, TetherError> {
        if port.is_some_and(|p| p != self.spec.port) {
            return Err(TetherError::new(
                ErrorKind::NotFound,
                "No camera on that port.",
            ));
        }
        if self.spec.busy {
            return Err(TetherError::new(
                ErrorKind::Busy,
                "Another program is using the camera.",
            ));
        }
        let now = Instant::now();
        let body = self
            .spec
            .body_shots_ms
            .iter()
            .map(|&ms| now + Duration::from_millis(ms))
            .collect();
        // Each queued photo with its shot: its bytes are the same at every
        // download, also after a reconnect or in another helper.
        let (queue, fired): (Vec<(CameraFile, u64)>, u64) = if self.spec.queue_limit.is_none() {
            (Vec::new(), 0)
        } else {
            let state = match &self.spec.queue_state {
                Some(state) if state.exists() => QueueState::read(state).ok_or_else(|| {
                    TetherError::new(ErrorKind::Other, "The mock queue state is unreadable.")
                })?,
                // Shots taken before: a hash of the name stands for each.
                _ => QueueState {
                    fired: 0,
                    queue: self
                        .spec
                        .queued
                        .iter()
                        .map(|name| {
                            use std::hash::{Hash, Hasher};
                            let mut hasher = std::collections::hash_map::DefaultHasher::new();
                            name.hash(&mut hasher);
                            (name.clone(), hasher.finish() | 1 << 63)
                        })
                        .collect(),
                },
            };
            let queue = state
                .queue
                .into_iter()
                .map(|(name, shot)| {
                    (
                        CameraFile {
                            folder: FOLDER.into(),
                            name,
                        },
                        shot,
                    )
                })
                .collect();
            (queue, state.fired)
        };
        let shots = queue
            .iter()
            .map(|(file, shot)| (file.name.clone(), *shot))
            .collect();
        let due = match self.spec.queued_reported_ms {
            Some(ms) => queue
                .iter()
                .map(|(file, _)| (now + Duration::from_millis(ms), file.clone()))
                .collect(),
            None => VecDeque::new(),
        };
        let camera = MockCamera {
            spec: self.spec.clone(),
            // Shots stay distinct across connections (the file numbering
            // restarts as scripted; the camera's shot counter does not).
            fired,
            numbered: 0,
            downloaded: 0,
            due,
            held_jpegs: Vec::new(),
            body,
            repeat: None,
            queue,
            named: Default::default(),
            shots,
            opened: now,
            stale: None,
            complete: false,
            live_view_failing: 0,
            settings: vec![
                match &self.spec.iso {
                    Some((value, choices)) => {
                        let choices: Vec<&str> = choices.iter().map(String::as_str).collect();
                        setting("iso", "ISO", value, &choices)
                    }
                    None => setting("iso", "ISO", "100", &["100", "200", "400", "800"]),
                },
                setting(
                    "shutterspeed",
                    "Shutter speed",
                    "1/125",
                    &["1/60", "1/125", "1/250"],
                ),
                setting("aperture", "Aperture", "f/8", &["f/4", "f/5.6", "f/8"]),
            ]
            .into_iter()
            .chain(self.spec.capture_target.as_deref().map(|target| {
                let choices = &self.spec.capture_target_choices;
                let choices: Vec<&str> = if choices.is_empty() {
                    vec!["sdram", "card", "card+sdram"]
                } else {
                    choices.iter().map(String::as_str).collect()
                };
                setting("capturetarget", "Save to", target, &choices)
            }))
            .collect(),
        };
        if camera
            .spec
            .queue_state
            .as_ref()
            .is_some_and(|s| !s.exists())
        {
            camera.save_queue();
        }
        Ok(Box::new(camera))
    }
}

/// Where the mock camera keeps its photos.
const FOLDER: &str = "/store_00010001/DCIM/100MOCK";

/// What `MockSpec::queue_state` keeps: the camera's shot counter and its
/// transfer queue (each photo's file name and shot).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct QueueState {
    pub fired: u64,
    pub queue: Vec<(String, u64)>,
}

impl QueueState {
    pub fn read(path: &std::path::Path) -> Option<Self> {
        serde_json::from_slice(&std::fs::read(path).ok()?).ok()
    }

    /// The queued photos' file names, oldest first.
    pub fn names(&self) -> Vec<String> {
        self.queue.iter().map(|(name, _)| name.clone()).collect()
    }
}

fn setting(key: &str, label: &str, value: &str, choices: &[&str]) -> Setting {
    Setting {
        key: key.into(),
        camera_key: key.into(),
        label: label.into(),
        value: value.into(),
        choices: choices.iter().map(|c| c.to_string()).collect(),
        read_only: false,
    }
}

pub struct MockCamera {
    spec: MockSpec,
    /// Shutter releases (app and body).
    fired: u64,
    /// Files numbered so far (the camera's counter).
    numbered: u64,
    downloaded: u64,
    /// Files the camera will report, when.
    due: VecDeque<(Instant, CameraFile)>,
    held_jpegs: Vec<CameraFile>,
    /// Shots still to be fired on the body.
    body: VecDeque<Instant>,
    settings: Vec<Setting>,
    /// A file to report once more (`report_twice`).
    repeat: Option<CameraFile>,
    /// The photos in the transfer queue (`queue_limit`), oldest first, each
    /// with its shot.
    queue: Vec<(CameraFile, u64)>,
    /// Shots fired under each file name, not yet reported (oldest first).
    named: std::collections::HashMap<String, VecDeque<u64>>,
    /// The shot each file name was last reported for: a repeated report of
    /// one photo downloads the same bytes, a reused name a new photo's.
    shots: std::collections::HashMap<String, u64>,
    opened: Instant,
    /// The value a setting had before its last set, reported until then
    /// (`stale_readback_ms`).
    stale: Option<(String, String, Instant)>,
    /// A CaptureComplete to report next (`ignores_triggers_while_busy`).
    complete: bool,
    /// Live-view frames still to fail (`live_view_gap_after_shot`).
    live_view_failing: u32,
}

impl MockCamera {
    fn unplugged(&self) -> bool {
        self.spec.unplug_after.is_some_and(|n| self.downloaded >= n)
    }

    fn gone() -> TetherError {
        TetherError::new(ErrorKind::Disconnected, "The camera was disconnected.")
    }

    /// Puts the current shot's photo into the transfer queue, on a camera
    /// that keeps one.
    fn enqueue(&mut self, file: &CameraFile) {
        if self.spec.queue_limit.is_some() {
            self.queue.push((file.clone(), self.fired));
            self.save_queue();
        }
    }

    /// Writes the transfer queue to `queue_state`, if the script names one.
    fn save_queue(&self) {
        if let Some(state) = &self.spec.queue_state {
            let saved = QueueState {
                fired: self.fired,
                queue: self
                    .queue
                    .iter()
                    .map(|(f, shot)| (f.name.clone(), *shot))
                    .collect(),
            };
            std::fs::write(state, serde_json::to_vec(&saved).unwrap())
                .expect("the mock queue state is written");
        }
    }

    /// The JPEG of an exposure that also gives one (`raw_and_jpeg`).
    fn jpeg_of(&mut self, (at, raw): &(Instant, CameraFile)) -> Option<(Instant, CameraFile)> {
        if !self.spec.raw_and_jpeg
            || self
                .spec
                .jpeg_from_shot
                .is_some_and(|from| self.fired < from)
        {
            return None;
        }
        let stem = raw
            .name
            .rsplit_once('.')
            .map_or(raw.name.as_str(), |(s, _)| s);
        let name = format!("{stem}.JPG");
        self.named
            .entry(name.clone())
            .or_default()
            .push_back(self.fired);
        let file = CameraFile {
            folder: raw.folder.clone(),
            name,
        };
        self.enqueue(&file);
        Some((
            *at + Duration::from_millis(self.spec.jpeg_late_ms.max(1)),
            file,
        ))
    }

    fn schedule_shot_files(&mut self, raw: Option<(Instant, CameraFile)>, now: Instant) {
        let release_after = self.spec.release_jpegs_after_shot;
        if let Some(raw) = raw {
            if let Some((at, jpeg)) = self.jpeg_of(&raw) {
                if release_after.is_some_and(|shot| self.fired <= shot) {
                    self.held_jpegs.push(jpeg);
                } else {
                    self.due.push_back((at, jpeg));
                }
            }
            self.due.push_back(raw);
        }
        if release_after == Some(self.fired) {
            // Equal deadlines keep insertion order in the stable sort below.
            let at = self.due.iter().map(|(at, _)| *at).max().unwrap_or(now);
            self.due
                .extend(self.held_jpegs.drain(..).map(|jpeg| (at, jpeg)));
        }
        self.due.make_contiguous().sort_by_key(|(at, _)| *at);
    }

    /// Releases the shutter: the file the camera will report for it.
    fn shutter(&mut self, now: Instant) -> Option<(Instant, CameraFile)> {
        self.fired += 1;
        if self.spec.lost_shots.contains(&self.fired) {
            return None;
        }
        self.numbered += 1;
        let number = match self.spec.restart_numbering_every {
            Some(every) => (self.numbered - 1) % every + 1,
            None => self.numbered,
        };
        let mut delay = self.spec.event_delay_ms;
        if self.spec.late_shots.contains(&self.fired) {
            delay += self.spec.late_ms;
        }
        let name = format!("DSC{number:05}.{}", self.spec.extension);
        self.named
            .entry(name.clone())
            .or_default()
            .push_back(self.fired);
        let file = CameraFile {
            folder: FOLDER.into(),
            name,
        };
        self.enqueue(&file);
        Some((now + Duration::from_millis(delay), file))
    }

    /// The bytes of a file: distinct for every shot (a header with the
    /// shot number, then a pattern, or the script's photo with the number
    /// appended), so no two are duplicates.
    fn bytes(&self, file: &CameraFile, shot: u64) -> Vec<u8> {
        if let Some(photo) = &self.spec.photo
            && let Ok(mut data) = std::fs::read(photo)
        {
            data.extend_from_slice(format!("\nMOCK SHOT {shot}\n").as_bytes());
            return data;
        }
        let mut data = format!("MOCK {shot} {}\n", file.name).into_bytes();
        let mut x = shot.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
        while data.len() < self.spec.file_size {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            data.push(x as u8);
        }
        data.truncate(self.spec.file_size.max(1));
        data
    }
}

impl MockCamera {
    fn note_config_read(&self) {
        if let Some(path) = &self.spec.config_reads {
            use std::io::Write;
            if let Ok(mut file) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
            {
                let _ = writeln!(file, "read");
            }
        }
    }
}

impl Camera for MockCamera {
    fn experimental(&self) -> bool {
        self.spec.experimental
    }

    fn status(&mut self) -> CameraStatus {
        self.note_config_read();
        CameraStatus {
            model: self.spec.model.clone(),
            port: self.spec.port.clone(),
            battery: Some("80%".into()),
            capture_target: self
                .settings
                .iter()
                .find(|s| s.key == "capturetarget")
                .map(|s| s.value.clone()),
            can_capture: true,
            can_preview: self.spec.preview,
            transfer_queue: self.spec.queue_limit.is_some(),
            serial: self.spec.serial.clone(),
            firmware: self.spec.firmware.clone(),
            experimental: self.spec.experimental,
        }
    }

    fn settings(&mut self) -> Result<Vec<Setting>, TetherError> {
        self.note_config_read();
        if self.unplugged() {
            return Err(Self::gone());
        }
        let stale = self
            .stale
            .as_ref()
            .filter(|(_, _, until)| Instant::now() < *until);
        Ok(self
            .settings
            .iter()
            .map(|s| Setting {
                read_only: self.spec.read_only.contains(&s.key),
                value: match stale {
                    Some((key, value, _)) if *key == s.key => value.clone(),
                    _ => s.value.clone(),
                },
                ..s.clone()
            })
            .collect())
    }

    fn set_setting(&mut self, key: &str, value: &str) -> Result<(), TetherError> {
        if self.unplugged() {
            return Err(Self::gone());
        }
        if self.spec.read_only.iter().any(|k| k == key) {
            return Err(TetherError::new(
                ErrorKind::ReadOnly,
                format!("{key} is set on the camera body."),
            ));
        }
        let setting = self
            .settings
            .iter_mut()
            .find(|s| s.key == key)
            .ok_or_else(|| {
                TetherError::new(ErrorKind::Unsupported, format!("No setting {key}."))
            })?;
        if !setting.choices.iter().any(|c| c == value) {
            return Err(TetherError::new(
                ErrorKind::BadValue,
                format!("The camera does not take {value} for {key}."),
            ));
        }
        std::thread::sleep(Duration::from_millis(self.spec.set_delay_ms));
        let before = std::mem::replace(&mut setting.value, value.into());
        if self.spec.kept_values.iter().any(|v| v == value) {
            setting.value = before.clone();
        }
        if self.spec.stale_readback_ms > 0 {
            self.stale = Some((
                key.into(),
                before,
                Instant::now() + Duration::from_millis(self.spec.stale_readback_ms),
            ));
        }
        Ok(())
    }

    fn fire(&mut self) -> Result<Fired, TetherError> {
        if self.unplugged() {
            return Err(Self::gone());
        }
        if self.opened.elapsed() < Duration::from_millis(self.spec.busy_for_ms) {
            return Err(TetherError::new(ErrorKind::Busy, "The camera is busy."));
        }
        if self
            .spec
            .queue_limit
            .is_some_and(|limit| self.queue.len() >= limit)
        {
            // As a Fujifilm body answers (0xa002, no PTP busy code).
            return Err(TetherError::new(
                ErrorKind::Other,
                "The camera's transfer queue is full.",
            ));
        }
        let now = Instant::now();
        if self.spec.ignores_triggers_while_busy && !self.due.is_empty() {
            return Ok(Fired::Pending);
        }
        if self.spec.fire_drops_reports {
            self.due.retain(|(at, _)| *at > now);
        }
        let file = self.shutter(now);
        self.live_view_failing = self.spec.live_view_gap_after_shot;
        if self.spec.no_trigger {
            // The driver waits for the file itself.
            let (at, file) = file.ok_or_else(|| {
                TetherError::new(ErrorKind::Timeout, "The camera did not deliver the photo.")
            })?;
            std::thread::sleep(at.saturating_duration_since(Instant::now()));
            if let Some(shot) = self.named.get_mut(&file.name).and_then(VecDeque::pop_front) {
                self.shots.insert(file.name.clone(), shot);
            }
            return Ok(Fired::File(file));
        }
        self.schedule_shot_files(file, now);
        Ok(Fired::Pending)
    }

    fn prefer_card(&mut self) -> bool {
        let Some(target) = self.settings.iter_mut().find(|s| s.key == "capturetarget") else {
            return false;
        };
        let Some(card) = crate::camera::card_choice(&target.choices).cloned() else {
            return false;
        };
        target.value = card;
        true
    }

    fn memory_only(&mut self) -> Result<bool, TetherError> {
        if self.unplugged() {
            // A quiet unplug shows only in requests.
            if self.spec.quiet_unplug {
                return Ok(false);
            }
            return Err(Self::gone());
        }
        if self.spec.target_read_fails {
            return Err(TetherError::new(
                ErrorKind::Other,
                "Save to could not be read.",
            ));
        }
        let card_out = self
            .spec
            .card_out_after_ms
            .is_some_and(|ms| self.opened.elapsed() >= Duration::from_millis(ms));
        if self.spec.experimental && !card_out {
            let destination = match self.spec.capture_destination.clone() {
                Some(destination) => Some(destination).filter(|d| !d.is_empty()),
                // Else it follows Save to.
                None => {
                    let target = self.status().capture_target;
                    let host = crate::camera::memory_only(target.as_deref());
                    Some(if host { "4" } else { "1" }.to_string())
                }
            };
            if !crate::camera::canon_destination_keeps_card(destination.as_deref()) {
                return Ok(true);
            }
            let card = vec![crate::camera::Storage::card()];
            let storages = match &self.spec.storages {
                Some(storages) => storages,
                None if self.spec.no_card => &Vec::new(),
                None => &card,
            };
            if !crate::camera::card_in(storages) {
                return Ok(true);
            }
        }
        Ok(self.spec.no_card
            || card_out
            || crate::camera::memory_only(self.status().capture_target.as_deref()))
    }

    fn release(&mut self, file: &CameraFile) -> Result<bool, TetherError> {
        if self.spec.queue_limit.is_none() {
            return Ok(false);
        }
        let at = self
            .queue
            .iter()
            .position(|(f, _)| f == file)
            .ok_or_else(|| {
                TetherError::new(
                    ErrorKind::Other,
                    format!("{} is not in the transfer queue.", file.name),
                )
            })?;
        self.queue.remove(at);
        self.save_queue();
        Ok(true)
    }

    fn queued(&mut self) -> Result<Vec<(CameraFile, Option<u64>)>, TetherError> {
        if self.unplugged() {
            return Err(Self::gone());
        }
        if self.spec.queue_list_fails {
            return Err(TetherError::new(
                ErrorKind::Other,
                "The camera refused the object list.",
            ));
        }
        Ok(self
            .queue
            .iter()
            .map(|(file, shot)| (file.clone(), Some(self.bytes(file, *shot).len() as u64)))
            .collect())
    }

    fn autofocus(&mut self) -> Result<(), TetherError> {
        if self.unplugged() {
            return Err(Self::gone());
        }
        Ok(())
    }

    fn preview(&mut self) -> Result<Vec<u8>, TetherError> {
        if !self.spec.preview {
            return Err(TetherError::new(ErrorKind::Unsupported, "No live view."));
        }
        if self.unplugged() {
            return Err(Self::gone());
        }
        std::thread::sleep(Duration::from_millis(20));
        if self.live_view_failing > 0 {
            self.live_view_failing -= 1;
            return Err(TetherError::new(
                ErrorKind::Other,
                "Live view: the camera has no frame (PTP Invalid ObjectHandle).",
            ));
        }
        Ok(vec![0xff, 0xd8, 0xff, 0xd9])
    }

    fn wait_event(&mut self, timeout: Duration) -> Result<CameraEvent, TetherError> {
        if self.unplugged() {
            if self.spec.quiet_unplug {
                std::thread::sleep(timeout);
                return Ok(CameraEvent::Timeout);
            }
            return Err(Self::gone());
        }
        if let Some(file) = self.repeat.take() {
            return Ok(CameraEvent::FileAdded(file));
        }
        if std::mem::take(&mut self.complete) {
            return Ok(CameraEvent::CaptureComplete);
        }
        let now = Instant::now();
        while self.body.front().is_some_and(|&at| at <= now) {
            self.body.pop_front();
            let file = self.shutter(now);
            self.schedule_shot_files(file, now);
        }
        let next = [
            self.due.front().map(|(at, _)| *at),
            self.body.front().copied(),
        ]
        .into_iter()
        .flatten()
        .min();
        match next {
            Some(at) if at <= now + timeout => {
                std::thread::sleep(at.saturating_duration_since(now));
                if self.due.front().is_some_and(|(due, _)| *due <= at) {
                    let (_, file) = self.due.pop_front().unwrap();
                    if let Some(shot) = self.named.get_mut(&file.name).and_then(VecDeque::pop_front)
                    {
                        self.shots.insert(file.name.clone(), shot);
                    }
                    if self.spec.report_twice {
                        self.repeat = Some(file.clone());
                    }
                    // A shot's last file: the camera says its capture is
                    // complete (as libgphoto2's Sony path does).
                    self.complete = self.spec.ignores_triggers_while_busy && self.due.is_empty();
                    return Ok(CameraEvent::FileAdded(file));
                }
                Ok(CameraEvent::Timeout)
            }
            _ => {
                std::thread::sleep(timeout.max(Duration::from_millis(self.spec.event_poll_ms)));
                Ok(CameraEvent::Timeout)
            }
        }
    }

    fn download(&mut self, file: &CameraFile) -> Result<(Vec<u8>, Option<u64>), TetherError> {
        if self.unplugged() {
            return Err(Self::gone());
        }
        self.downloaded += 1;
        if self.spec.failed_downloads.contains(&self.downloaded) {
            return Err(TetherError::new(
                ErrorKind::Other,
                "The camera did not hand the file over.",
            ));
        }
        let shot = self
            .shots
            .get(&file.name)
            .copied()
            .unwrap_or(self.downloaded);
        let data = self.bytes(file, shot);
        let size = data.len() as u64;
        Ok((data, Some(size)))
    }

    fn one_shot_at_a_time(&self) -> bool {
        self.spec.ignores_triggers_while_busy
    }

    fn abort_at(&self, point: AbortPoint, shot: u64) -> bool {
        match point {
            AbortPoint::MidDownload => self.spec.abort_mid_download == Some(shot),
            AbortPoint::BeforeEvent => self.spec.abort_before_event == Some(shot),
        }
    }
}
