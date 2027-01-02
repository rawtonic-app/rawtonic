//! The export queue of the desktop app (G44/G66): every export is a job in
//! `export-queue.sqlite` (`rawtonic_export::queue`), run one after another.
//! An export started while another runs waits behind it; a job the app quit
//! or crashed in is offered for resuming; failed photos can be retried.
//! Cancel in the Export dialog stops the running export and holds the queue
//! until the next export or resume; the queue panel pauses, cancels and
//! resumes single jobs and follows each photo (`export-item-progress`).
use crate::export_processing::{
    ExportPhotos, ExportSettings, ExportTarget, PinnedPhoto, denoise_models, export_images_impl,
    pin_photos,
};
use crate::state::export::ExportState;
use crate::state::lock::lock_recover;
use rawtonic_export::queue::{ExportQueue, Item, ItemState, Job, JobState, RunEnd, run_start};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeSet, HashSet},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use tauri::{AppHandle, Emitter, Manager};

/// What a photo in progress is doing, for the queue panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Stage {
    /// Reading and developing the RAW.
    Loading,
    /// AI Denoise (reports how many of its tiles are done).
    Denoising,
    /// Computing Sky and Subject selections of a photo never opened.
    Selecting,
    /// Rendering, encoding and writing the file.
    Rendering,
    /// Writing the photo's separate mask files.
    Masks,
}

/// One photo's change, sent as `export-item-progress`.
#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct ItemProgress<'a> {
    job: &'a str,
    item: Item,
    stage: Option<Stage>,
    /// How far the stage is (0 … 1), when it can tell.
    fraction: Option<f32>,
}

/// The queue for the interface: its jobs and whether it is held.
#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub jobs: Vec<Job>,
    /// The jobs that render for Edit With: never resumed.
    pub edit_with: Vec<String>,
    /// Waiting jobs do not start (after Cancel in the Export dialog or
    /// Hold queue) until an export, a resume or Start queue.
    pub held: bool,
}

/// Finished jobs kept for the queue list.
const KEEP_DONE: usize = 20;

/// What `export_images` was asked, stored with the job.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportRequest {
    pub paths: Vec<String>,
    #[serde(default)]
    pub display_label: Option<String>,
    pub output_folder_or_file: String,
    pub is_explicit_file_path: bool,
    /// Save As: the file named was chosen in the system's save panel, which
    /// asks before naming an existing file, so one there was confirmed to
    /// be replaced (`confirmed_file`).
    #[serde(default)]
    pub replace_confirmed: bool,
    /// The file at `output_folder_or_file` the user confirmed replacing,
    /// as it was when the save panel returned and still when the export was
    /// submitted: only that file is replaced (`export_images_batch` sets
    /// it, never the interface).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmed_file: Option<rawtonic_fs::ConfirmedFile>,
    /// The file's stamp as the interface read it the moment the save panel
    /// returned (`save_as_target_stamp`); None when the name was free then.
    /// Only a stamp that still matches the file confirms it
    /// (`confirm_replace`); never stored.
    #[serde(default, skip_serializing)]
    pub panel_stamp: Option<String>,
    pub base_origin_folders: Vec<String>,
    pub export_settings: ExportSettings,
    pub output_format: String,
    pub current_edit_path: Option<String>,
    pub current_edit_adjustments: Option<Value>,
    /// The session or catalog the export was submitted from; it owns the
    /// photos outside any session (`culling_library_for`).
    pub library: SubmittedFrom,
    /// Set once each photo's recipe and metadata were read (`pin`); they
    /// are kept with the job's photos in the queue (`item_snapshot`), and
    /// the job renders only them, whichever library is open when it runs.
    /// None only before it is queued, and in jobs an older version queued,
    /// which are not run (`runnable`).
    #[serde(default)]
    pub pinned: Option<Pinned>,
    /// Set on an Edit With render's job (`open_with.rs`). Such a job is
    /// never resumed: its hand-off to the program lives only in the run
    /// that queued it, so a resumed render would be a file nobody opens.
    /// A quit ends it as cancelled and the next start offers Edit With
    /// again (`take_interrupted_edits`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edit_with: Option<EditWithRun>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// Pinned library/metadata/output for crash recovery; removed after handoff.
    pub edit_target: Option<crate::open_with::EditTarget>,
    /// Set on a proof sheet's job (`proof_sheet.rs`): its photos render into
    /// the app's cache, and once all are rendered the sheet is written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proof_sheet: Option<crate::proof_sheet::ProofJob>,
}

/// What an interrupted Edit With is tried again with: the program chosen
/// and all photographs of that Edit With (a click's jobs share it).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditWithRun {
    /// Identity of one click, independent of repeated edits of the same photos.
    #[serde(default)]
    pub id: String,
    pub program: String,
    pub photos: Vec<String>,
}

/// An interrupted click, including finished renders to hand off without
/// rendering those photographs a second time.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InterruptedEditWith {
    #[serde(flatten)]
    pub run: EditWithRun,
    pub completed: Vec<crate::open_with::EditTarget>,
}

/// The folder a stored proof sheet job renders its photos into.
fn proof_staging(stored: &Value) -> Option<PathBuf> {
    stored.get("proofSheet").filter(|sheet| !sheet.is_null())?;
    stored
        .get("outputFolderOrFile")
        .and_then(Value::as_str)
        .map(PathBuf::from)
}

/// The Edit With run of a stored request, if it is one.
fn edit_with_of(stored: &Value) -> Option<EditWithRun> {
    serde_json::from_value(stored.get("editWith")?.clone()).ok()
}

/// The library an export was submitted from, always stated by the
/// interface: an export from no library never takes one opened later.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SubmittedFrom {
    /// The session or catalog folder.
    Library(String),
    NoLibrary,
}

impl SubmittedFrom {
    pub fn directory(&self) -> Option<&Path> {
        match self {
            SubmittedFrom::Library(dir) => Some(Path::new(dir)),
            SubmittedFrom::NoLibrary => None,
        }
    }
}

/// What a request's pinned photos amount to, kept in the request itself.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pinned {
    /// Of all the photos' snapshots: jobs with equal ones share a develop.
    pub digest: String,
    /// Model requirements from the sensor probe. Older requests only
    /// stored a Bayer guess for unreadable sources, so re-probe their
    /// pending photos from the pinned recipes.
    #[serde(default)]
    sensor_denoise_models: Option<BTreeSet<usize>>,
}

/// Photos pinned and written to the queue together: pinning a batch holds
/// only this many recipes (with their patch and mask data) at a time.
const PIN_CHUNK: usize = 32;

/// Runs `f` on `queue`; an error when it is not open or `f` fails.
fn on_queue<T>(
    queue: &Mutex<Option<ExportQueue>>,
    f: impl FnOnce(&ExportQueue) -> anyhow::Result<T>,
) -> Result<T, String> {
    let guard = queue.lock().unwrap_or_else(|e| e.into_inner());
    let queue = guard.as_ref().ok_or("The export queue is not available.")?;
    f(queue).map_err(|e| format!("{e:#}"))
}

impl ExportRequest {
    /// What of a photo's library metadata `metadata` this request's files
    /// embed (`embedded_library_metadata`): the most a library may register
    /// for one of them (Edit With's render), so an excluded field never
    /// reaches the library or, through it, the file's sidecar.
    pub(crate) fn embedded_library_metadata(
        &self,
        metadata: Option<rawtonic_metadata::Metadata>,
    ) -> Option<rawtonic_metadata::Metadata> {
        metadata.and_then(|metadata| {
            rawtonic_export::exif_processing::embedded_library_metadata(
                &self.output_format,
                self.export_settings.keep_metadata,
                self.export_settings.keep_creator_contact,
                metadata,
            )
        })
    }

    /// Reads what each photo is exported with, once, through the library
    /// the export was submitted from (`pin_photos`), a chunk at a time, and
    /// keeps it with the photo in each of `jobs` (requests that read their
    /// photos alike). Returns what the snapshots amount to; their digest
    /// covers their JSON, which has a fixed order, so equal snapshots read
    /// independently digest alike. `inspect` sees each photo's snapshot
    /// as it is pinned; what it makes of them comes back in their order.
    fn pin_into<T>(
        &self,
        queue: &Mutex<Option<ExportQueue>>,
        jobs: &[String],
        inspect: &dyn Fn(&PinnedPhoto) -> T,
    ) -> Result<(Pinned, Vec<T>), String> {
        let mut seen = Vec::with_capacity(self.paths.len());
        let mut digest = blake3::Hasher::new();
        let mut models = BTreeSet::new();
        for (chunk, paths) in self.paths.chunks(PIN_CHUNK).enumerate() {
            let photos = pin_photos(
                paths,
                self.current_edit_path.as_deref(),
                self.current_edit_adjustments.as_ref(),
                self.library.directory(),
            )?;
            models.extend(denoise_models(
                photos.iter().map(|photo| &photo.adjustments).zip(paths),
            ));
            seen.extend(photos.iter().map(inspect));
            let snapshots = photos
                .into_iter()
                .map(|photo| serde_json::to_string(&photo).map_err(|e| e.to_string()))
                .collect::<Result<Vec<_>, _>>()?;
            for snapshot in &snapshots {
                digest.update(snapshot.as_bytes());
            }
            for job in jobs {
                on_queue(queue, |q| {
                    q.stage_snapshots(job, chunk * PIN_CHUNK, &snapshots)
                })?;
            }
        }
        Ok((
            Pinned {
                digest: digest.finalize().to_hex().to_string(),
                sensor_denoise_models: Some(models),
            },
            seen,
        ))
    }

    /// Whether `other` reads its photos as this one does (`pin_into`).
    pub(crate) fn pins_like(&self, other: &ExportRequest) -> bool {
        self.paths == other.paths
            && self.current_edit_path == other.current_edit_path
            && self.current_edit_adjustments == other.current_edit_adjustments
            && self.library == other.library
    }
}

/// Queues `requests` together, pinned (`pin_into`; once for requests that
/// read their photos alike, a photo set's recipes): their jobs are staged,
/// their photos' snapshots written a chunk at a time, and then all of them
/// are queued at once, or on an error none. Blocking.
fn queue_pinned(
    queue: &Mutex<Option<ExportQueue>>,
    requests: Vec<ExportRequest>,
) -> Result<Vec<String>, String> {
    queue_inspected(queue, requests, &|_| (), &|_| Ok(())).map(|(ids, _)| ids)
}

/// Checks what `queue_inspected`'s `inspect` made of each request's photos.
pub(crate) type CheckInspected<'a, T> = &'a dyn Fn(&[Vec<T>]) -> Result<(), String>;

/// `queue_pinned`, showing each photo's snapshot to `inspect` as it is
/// pinned: what it makes of each request's photos is returned in their
/// order, and an error from `check` on all of it queues none of them.
/// What is checked is exactly what the jobs render.
pub(crate) fn queue_inspected<T: Clone>(
    queue: &Mutex<Option<ExportQueue>>,
    mut requests: Vec<ExportRequest>,
    inspect: &dyn Fn(&PinnedPhoto) -> T,
    check: CheckInspected<'_, T>,
) -> Result<(Vec<String>, Vec<Vec<T>>), String> {
    let labels: Vec<String> = requests.iter().map(label_for).collect();
    let staged: Vec<(&str, &[String])> = labels
        .iter()
        .zip(&requests)
        .map(|(label, request)| (label.as_str(), request.paths.as_slice()))
        .collect();
    let ids = on_queue(queue, |q| q.stage_all(&staged))?;
    let mut seen: Vec<Vec<T>> = Vec::with_capacity(requests.len());
    let queued = (|| {
        for i in 0..requests.len() {
            if let Some(earlier) = (0..i).find(|&j| requests[j].pins_like(&requests[i])) {
                requests[i].pinned = requests[earlier].pinned.clone();
                seen.push(seen[earlier].clone());
                continue;
            }
            let alike: Vec<String> = (i..requests.len())
                .filter(|&k| requests[i].pins_like(&requests[k]))
                .map(|k| ids[k].clone())
                .collect();
            let (pinned, photos) = requests[i].pin_into(queue, &alike, inspect)?;
            requests[i].pinned = Some(pinned);
            seen.push(photos);
        }
        check(&seen)?;
        for (request, id) in requests.iter_mut().zip(&ids) {
            if request.edit_with.is_some() {
                let photo: Option<PinnedPhoto> = on_queue(queue, |q| q.item_snapshot(id, 0))?
                    .map(|snapshot| serde_json::from_str(&snapshot))
                    .transpose()
                    .map_err(|e| format!("Unreadable edit snapshot: {e}"))?;
                if let Some(photo) = photo {
                    request.edit_target = Some(crate::open_with::EditTarget {
                        source: request.paths[0].clone(),
                        target: request.output_folder_or_file.clone(),
                        generated: photo.marks_generated(&request.export_settings),
                        library: photo.owner,
                        metadata: request.embedded_library_metadata(photo.metadata),
                    });
                }
            }
        }
        let values = requests
            .iter()
            .map(serde_json::to_value)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        let jobs: Vec<(&str, &Value)> = ids.iter().map(String::as_str).zip(&values).collect();
        on_queue(queue, |q| q.commit_staged(&jobs))
    })();
    if let Err(e) = queued {
        let _ = on_queue(queue, |q| q.discard_staged(&ids));
        return Err(e);
    }
    Ok((ids, seen))
}

/// A queued job's request, if it can run: pinned when it was queued. One
/// an older version queued holds no snapshot of its photos, and reading
/// them now could take another library's: it is not run.
fn runnable(stored: &Value) -> Result<ExportRequest, String> {
    if stored.get("pinned").is_none_or(Value::is_null) {
        return Err(
            "This export was queued by an older version of Rawtonic: export it again.".into(),
        );
    }
    serde_json::from_value(stored.clone()).map_err(|e| format!("Unreadable export request: {e}"))
}

/// The photos of a run of `jobs` (a group sharing its develop): each read
/// from the snapshot it was queued with (`read`: a job's photo's snapshot,
/// None once exported there), of the first job still to export it.
fn queued_photos(
    request: &ExportRequest,
    jobs: Vec<String>,
    read: impl Fn(&str, usize) -> Option<String> + Send + Sync + 'static,
) -> ExportPhotos {
    ExportPhotos {
        open_path: request.current_edit_path.clone(),
        denoise_models: request
            .pinned
            .as_ref()
            .and_then(|pinned| pinned.sensor_denoise_models.clone())
            .unwrap_or_default(),
        read: Arc::new(move |index| {
            let snapshot = jobs
                .iter()
                .find_map(|job| read(job, index))
                .ok_or("This photo's recipe was not kept with the export")?;
            serde_json::from_str(&snapshot).map_err(|e| e.to_string())
        }),
    }
}

/// Which photos of a queued job to render and where their state goes.
#[derive(Clone)]
pub struct Tracking {
    pub job: String,
    /// Indices still to export; the others finished in an earlier run or
    /// are `blocked`.
    pub pending: Arc<HashSet<usize>>,
    pub already_done: usize,
    /// Why each photo this run leaves out is not exported (`run_start`).
    pub blocked: Arc<Vec<String>>,
    /// Set when the job was cancelled (on its own, or with its run).
    pub cancelled: Arc<AtomicBool>,
    /// Set by Pause: no further photo starts, those in progress finish.
    pub paused: Arc<AtomicBool>,
    /// Its photos in progress, so a job stopped on its own settles once
    /// they are done while the other jobs of its run go on.
    run: Arc<RunCount>,
    app: AppHandle,
}

/// Photos of a job in progress, and whether the job was settled. One lock
/// for both, so a photo is admitted only into a job that has not settled,
/// and a job never settles while a photo admitted into it is still to come.
#[derive(Default)]
struct RunCount(Mutex<RunState>);

#[derive(Default)]
struct RunState {
    in_flight: usize,
    settled: bool,
}

impl RunCount {
    fn state(&self) -> std::sync::MutexGuard<'_, RunState> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// Reserves a photo for a job that goes on and has not settled.
    fn admit(&self, paused: &AtomicBool, cancelled: &AtomicBool) -> bool {
        let mut state = self.state();
        if state.settled || paused.load(Ordering::SeqCst) || cancelled.load(Ordering::SeqCst) {
            return false;
        }
        state.in_flight += 1;
        true
    }
    /// An admitted photo is done.
    fn release(&self) {
        let mut state = self.state();
        state.in_flight = state.in_flight.saturating_sub(1);
    }
    /// Marks the job settled; false if it was already.
    fn claim_settlement(&self) -> bool {
        !std::mem::replace(&mut self.state().settled, true)
    }
}

/// How a job stopped on its own ends, once its last photo in progress is
/// done; `None` while it goes on, has photos in progress or was settled.
fn settle_now(paused: &AtomicBool, cancelled: &AtomicBool, run: &RunCount) -> Option<RunEnd> {
    let mut state = run.state();
    let cancelled = cancelled.load(Ordering::SeqCst);
    if !(cancelled || paused.load(Ordering::SeqCst)) || state.in_flight != 0 || state.settled {
        return None;
    }
    state.settled = true;
    Some(if cancelled {
        RunEnd::Cancelled
    } else {
        RunEnd::Paused
    })
}

/// Ends a job stopped on its own (see `settle_now`): it leaves the running
/// jobs and can be resumed while the others of its run go on.
fn settle(app: &AppHandle, job: &str, paused: &AtomicBool, cancelled: &AtomicBool, run: &RunCount) {
    let exports = app.state::<ExportState>();
    if let Some(end) = settle_now(paused, cancelled, run) {
        with_queue(&exports, |q| q.finish(job, end));
        lock_recover(&exports.running_jobs).retain(|running| running.id != job);
        notify(app);
    }
}

impl Tracking {
    pub fn wants(&self, index: usize) -> bool {
        self.pending.contains(&index)
    }
    /// Whether further photos are exported for this job (not paused or
    /// cancelled on its own while other jobs of its run go on).
    pub fn goes_on(&self) -> bool {
        !self.paused.load(Ordering::SeqCst) && !self.cancelled.load(Ordering::SeqCst)
    }
    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::SeqCst)
    }
    /// Reserves photo export for this job: false once it is paused,
    /// cancelled on its own or settled. An admitted photo must end with
    /// `finished` (or with the run being cancelled as a whole).
    pub fn admit(&self) -> bool {
        self.run.admit(&self.paused, &self.cancelled)
    }
    /// An admitted photo's attempt begins: its source is read next.
    pub fn began(&self, index: usize) {
        let exports = self.app.state::<ExportState>();
        with_queue(&exports, |q| q.item_began(&self.job, index));
        self.report(index, Some(Stage::Loading), None);
    }
    pub fn partial_export(
        &self,
        index: usize,
    ) -> Result<Option<rawtonic_export::queue::PartialExport>, String> {
        let exports = self.app.state::<ExportState>();
        with_queue(&exports, |q| q.partial_export(&self.job, index))
            .ok_or_else(|| "Cannot read the export's file records".to_string())
    }

    pub fn plan_family(
        &self,
        index: usize,
        family: &[std::path::PathBuf],
        slot: &Path,
        outcome: rawtonic_export::existing_files::Outcome,
        previous: Option<&rawtonic_export::existing_files::Recorded>,
    ) -> Result<(), String> {
        let exports = self.app.state::<ExportState>();
        with_queue(&exports, |q| {
            q.plan_family(&self.job, index, family, slot, outcome, previous)
        })
        .ok_or_else(|| "Cannot record the export plan before writing".to_string())
    }

    pub fn note_part(
        &self,
        index: usize,
        output: &Path,
        slot: &Path,
        outcome: rawtonic_export::existing_files::Outcome,
        file: &Path,
        digest: &str,
    ) -> std::io::Result<()> {
        let exports = self.app.state::<ExportState>();
        with_queue(&exports, |q| {
            q.note_part(&self.job, index, output, slot, outcome, file, digest)
        })
        .ok_or_else(|| std::io::Error::other("Cannot record the export file before publishing"))
    }

    pub fn started(&self, index: usize, output: &Path) {
        let exports = self.app.state::<ExportState>();
        with_queue(&exports, |q| q.item_started(&self.job, index, output));
        self.report(index, Some(Stage::Rendering), None);
    }
    /// How a photo's file ended when it was not simply written ("If a file
    /// exists": skipped, replaced, kept both), and the file it concerns.
    pub fn outcome(
        &self,
        index: usize,
        outcome: rawtonic_export::existing_files::Outcome,
        output: &Path,
    ) {
        let exports = self.app.state::<ExportState>();
        with_queue(&exports, |q| {
            q.item_outcome(&self.job, index, outcome, output)
        });
    }
    /// A file of a photo stayed above its JPEG size limit at the lowest
    /// quality: the smallest file was written.
    pub fn size_limit_miss(
        &self,
        index: usize,
        notice: rawtonic_export::size_limit::SizeLimitNotice,
    ) {
        let exports = self.app.state::<ExportState>();
        with_queue(&exports, |q| {
            q.item_size_limit_miss(&self.job, index, notice)
        });
    }
    /// A photo in progress moved on to `stage`.
    pub fn stage(&self, index: usize, stage: Stage, fraction: Option<f32>) {
        self.report(index, Some(stage), fraction);
    }
    pub fn finished(&self, index: usize, result: &Result<(), String>) {
        let exports = self.app.state::<ExportState>();
        match result {
            Ok(()) => with_queue(&exports, |q| q.item_done(&self.job, index)),
            Err(e) => with_queue(&exports, |q| q.item_failed(&self.job, index, e)),
        };
        self.report(index, None, None);
        self.run.release();
        settle(
            &self.app,
            &self.job,
            &self.paused,
            &self.cancelled,
            &self.run,
        );
    }
    fn report(&self, index: usize, stage: Option<Stage>, fraction: Option<f32>) {
        let exports = self.app.state::<ExportState>();
        if let Some(item) = with_queue(&exports, |q| q.item(&self.job, index)) {
            let _ = self.app.emit(
                "export-item-progress",
                ItemProgress {
                    job: &self.job,
                    item,
                    stage,
                    fraction,
                },
            );
        }
    }
}

/// AI Denoise progress of photo `index` for every job exporting it, sent
/// when the whole percent changes (a photo has a few hundred tiles at most).
pub fn denoise_progress(
    trackings: Vec<Tracking>,
    index: usize,
) -> rawtonic_rawdecode::mosaic_denoise::DenoiseProgress {
    let last = Mutex::new(None);
    Arc::new(move |done, total| {
        let percent = done * 100 / total.max(1);
        let mut last = last.lock().unwrap_or_else(|e| e.into_inner());
        if *last != Some(percent) {
            *last = Some(percent);
            for tracking in &trackings {
                tracking.stage(
                    index,
                    Stage::Denoising,
                    Some(done as f32 / total.max(1) as f32),
                );
            }
        }
    })
}

/// A job of the running export and its switches.
pub(crate) struct RunningJob {
    id: String,
    paused: Arc<AtomicBool>,
    cancelled: Arc<AtomicBool>,
    run: Arc<RunCount>,
}

/// The jobs of the running export (`ExportState::running_jobs`).
type Running = Mutex<Vec<RunningJob>>;

/// Runs `act` with `job`'s switches and whether it runs alone, if it is
/// running, holding `running` throughout so the runner cannot move on.
fn with_running<T>(
    running: &Running,
    job: &str,
    act: impl FnOnce(&RunningJob, bool) -> T,
) -> Option<T> {
    let current = lock_recover(running);
    let alone = current.len() == 1;
    current.iter().find(|j| j.id == job).map(|j| act(j, alone))
}

/// Runs `f` on the open queue; logs and returns `None` on errors.
fn with_queue<T>(
    exports: &ExportState,
    f: impl FnOnce(&ExportQueue) -> anyhow::Result<T>,
) -> Option<T> {
    let guard = lock_recover(&exports.queue);
    let queue = guard.as_ref()?;
    match f(queue) {
        Ok(value) => Some(value),
        Err(e) => {
            log::warn!("Export queue: {e:#}");
            None
        }
    }
}

/// Opens the queue at start-up and marks jobs a quit or crash cut short as
/// interrupted (photos already written count as finished; a job with every photo written is done).
pub fn open(app: &AppHandle) {
    let exports = app.state::<ExportState>();
    let path = match app.path().app_data_dir() {
        Ok(dir) => dir.join("export-queue.sqlite"),
        Err(e) => {
            log::error!("Export queue: no app data folder: {e}");
            return;
        }
    };
    match ExportQueue::open(&path) {
        Ok(queue) => {
            match queue.recover() {
                Ok(jobs) => {
                    for job in jobs {
                        log::warn!(
                            "Export '{}' was interrupted: {} of {} photos exported",
                            job.label,
                            job.done,
                            job.total
                        );
                    }
                }
                Err(e) => log::error!("Export queue recovery failed: {e:#}"),
            }
            match end_interrupted_edits(&queue) {
                Ok(runs) => *lock_recover(&exports.interrupted_edits) = runs,
                Err(e) => log::error!("Export queue: Edit With jobs not ended: {e:#}"),
            }
            // Exports left waiting do not start by themselves after a
            // restart: the queue comes up held and offers Start.
            if queue
                .jobs()
                .is_ok_and(|jobs| jobs.iter().any(|j| j.state == JobState::Queued))
            {
                exports.set_held(true);
            }
            let staged: Vec<PathBuf> = queue
                .jobs()
                .unwrap_or_default()
                .iter()
                .filter_map(|job| proof_staging(&job.request))
                .collect();
            crate::proof_sheet::prune_staging(app, &staged);
            *lock_recover(&exports.queue) = Some(queue);
        }
        Err(e) => log::error!("Export queue unavailable: {e:#}"),
    }
}

/// At start-up: the Edit With jobs a quit or crash left unfinished
/// (interrupted, waiting or paused) end as cancelled, never resumed; the
/// files they already rendered stay. Returns their Edit With runs, each
/// once.
fn end_interrupted_edits(queue: &ExportQueue) -> anyhow::Result<Vec<InterruptedEditWith>> {
    let jobs = queue.jobs()?;
    let mut runs: Vec<InterruptedEditWith> = Vec::new();
    let mut groups: Vec<EditWithRun> = Vec::new();
    for job in &jobs {
        if !matches!(
            job.state,
            JobState::Interrupted | JobState::Queued | JobState::Paused | JobState::Done
        ) {
            continue;
        }
        let Some(run) = edit_with_of(&job.request) else {
            continue;
        };
        let paths: Vec<String> = queue
            .items(&job.id)?
            .into_iter()
            .filter(|item| item.state != ItemState::Done)
            .map(|item| item.path)
            .collect();
        if matches!(
            job.state,
            JobState::Interrupted | JobState::Queued | JobState::Paused
        ) {
            queue.cancel(&job.id)?;
        }
        let index = groups
            .iter()
            .position(|group| group == &run)
            .unwrap_or_else(|| {
                groups.push(run.clone());
                runs.push(InterruptedEditWith {
                    run: EditWithRun {
                        id: run.id.clone(),
                        program: run.program.clone(),
                        photos: Vec::new(),
                    },
                    completed: Vec::new(),
                });
                runs.len() - 1
            });
        for path in paths {
            if !runs[index].run.photos.contains(&path) {
                runs[index].run.photos.push(path);
            }
        }
        for other in &jobs {
            if other.done == other.total
                && other.total > 0
                && edit_with_of(&other.request).as_ref() == Some(&run)
                && let Some(target) = completed_target(&other.request)
                && !runs[index].completed.contains(&target)
            {
                runs[index].completed.push(target);
            }
        }
    }
    // Repair completed renders before the Library lists them, even when the
    // user does not choose Try again. Linking is idempotent after a partial quit.
    for run in &runs {
        let result = crate::open_with::link_renders(&run.completed);
        for problem in result.problems {
            log::warn!("Recovering Edit With: {problem}");
        }
    }
    // A render an earlier build registered with the photo's full metadata
    // loses what its file does not embed (later edits of it stay).
    for job in &jobs {
        if job.done == job.total
            && job.total > 0
            && edit_with_of(&job.request).is_some()
            && let Some((target, snapshot)) = registered_before_the_rule(&job.request)
            && let Err(e) = crate::open_with::repair_render_metadata(&target, &snapshot)
        {
            log::warn!("Recovering Edit With: {}: {e}", target.target);
        }
    }
    // Targets have been copied into the one-shot recovery notice. Old edit
    // rows, including fully completed orphan clicks, must not hold history forever.
    for job in jobs {
        if edit_with_of(&job.request)
            .is_some_and(|run| job.state == JobState::Cancelled || groups.contains(&run))
        {
            queue.remove(&job.id)?;
        }
    }
    Ok(runs)
}

/// The render target an Edit With job pinned, with only the
/// metadata its file embeds: jobs from builds before that rule kept the
/// photo's full library metadata.
fn completed_target(request: &Value) -> Option<crate::open_with::EditTarget> {
    let mut target: crate::open_with::EditTarget =
        serde_json::from_value(request.get("editTarget")?.clone()).ok()?;
    let flag = |key| request["exportSettings"][key].as_bool().unwrap_or(false);
    // A setting it lacks counts as the stricter one.
    target.metadata = target.metadata.take().and_then(|metadata| {
        rawtonic_export::exif_processing::embedded_library_metadata(
            request["outputFormat"].as_str().unwrap_or_default(),
            flag("keepMetadata"),
            flag("keepCreatorContact"),
            metadata,
        )
    });
    Some(target)
}

/// An Edit With job of a build that pinned the photo's full library
/// metadata with its target: the target as [`completed_target`] reads it
/// and the metadata that build registered.
fn registered_before_the_rule(
    request: &Value,
) -> Option<(crate::open_with::EditTarget, rawtonic_metadata::Metadata)> {
    let stored: Option<rawtonic_metadata::Metadata> =
        serde_json::from_value(request.get("editTarget")?.get("metadata")?.clone()).ok()?;
    let target = completed_target(request)?;
    let stored = stored?;
    (target.metadata.as_ref() != Some(&stored)).then_some((target, stored))
}

/// The Edit With runs the last quit cut short (each handed out once).
pub(crate) fn take_interrupted_edits(exports: &ExportState) -> Vec<InterruptedEditWith> {
    exports.take_interrupted_edits()
}

/// Keep finished edit jobs until their handoff succeeds: they carry the
/// pinned target needed to recover a partial batch, including batches >50.
fn prune_finished(queue: &ExportQueue) -> anyhow::Result<()> {
    let protected: Vec<String> = queue
        .jobs()?
        .into_iter()
        .filter(|job| job.state == JobState::Done && edit_with_of(&job.request).is_some())
        .map(|job| job.id)
        .collect();
    queue.prune_done_except(KEEP_DONE, &protected)
}

pub(crate) fn handed_off(exports: &ExportState, targets: &[crate::open_with::EditTarget]) {
    with_queue(exports, |q| {
        for job in q.jobs()? {
            if matches!(job.state, JobState::Done | JobState::Cancelled)
                && completed_target(&job.request).is_some_and(|target| targets.contains(&target))
            {
                q.remove(&job.id)?;
            }
        }
        prune_finished(q)
    });
}

fn label_for(request: &ExportRequest) -> String {
    let n = request.paths.len();
    let format = request.output_format.to_uppercase();
    let source = if n == 1 {
        let name = Path::new(rawtonic_metadata::photo_ref::source_of(&request.paths[0]))
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        format!("{name} as {format}")
    } else {
        format!("{n} photos as {format}")
    };
    match &request.display_label {
        Some(label) if !label.is_empty() => label.clone(),
        _ => source,
    }
}

/// Adds an export to the queue and starts the queue if it is idle.
pub async fn enqueue(app: &AppHandle, request: ExportRequest) -> Result<String, String> {
    enqueue_all(app, vec![request])
        .await
        .map(|mut ids| ids.remove(0))
}

/// Adds exports to the queue together (a photo set's ticked recipes, which
/// then run as one: each photo is developed once for all of them) and
/// starts the queue if it is idle. Each is pinned first: from here on the
/// export depends on no library being open.
pub async fn enqueue_all(
    app: &AppHandle,
    mut requests: Vec<ExportRequest>,
) -> Result<Vec<String>, String> {
    crate::provenance::pin_signers(app, &mut requests)?;
    let exports_app = app.clone();
    let ids = tauri::async_runtime::spawn_blocking(move || {
        queue_pinned(&exports_app.state::<ExportState>().queue, requests)
    })
    .await
    .map_err(|e| e.to_string())??;
    started(app);
    Ok(ids)
}

/// The app's queue, for `queue_inspected` (`started` follows once it
/// queued).
pub(crate) fn app_queue(exports: &ExportState) -> &Mutex<Option<ExportQueue>> {
    &exports.queue
}

/// After jobs were queued: the queue starts if it is idle.
pub(crate) fn started(app: &AppHandle) {
    let exports = app.state::<ExportState>();
    exports.set_held(false);
    notify(app);
    kick(app);
}

/// Whether two queued exports render the same photos with the same recipes
/// (develop settings) and so can share each photo's develop.
fn same_photos(a: &Value, b: &Value) -> bool {
    [
        "paths",
        "currentEditPath",
        "currentEditAdjustments",
        "library",
        "pinned",
    ]
    .iter()
    .all(|key| a.get(key) == b.get(key))
}

/// Requeues what a failed, cancelled or interrupted job did not export; a
/// paused job continues in its place. A waiting job held by a cancel just
/// starts the queue again.
pub fn resume(app: &AppHandle, job: &str) -> Result<usize, String> {
    let exports = app.state::<ExportState>();
    let current = with_queue(&exports, |q| q.job(job));
    if current
        .as_ref()
        .is_some_and(|j| edit_with_of(&j.request).is_some())
    {
        return Err(
            "An Edit With render is not resumed: choose Edit With for the photos again.".into(),
        );
    }
    let state = current.map(|j| j.state);
    let count = match state {
        Some(JobState::Queued) => 0,
        Some(JobState::Paused) => {
            with_queue(&exports, |q| q.unpause(job)).ok_or("This export cannot be continued.")?;
            0
        }
        _ => with_queue(&exports, |q| q.retry(job)).ok_or("This export cannot be resumed.")?,
    };
    exports.set_held(false);
    notify(app);
    kick(app);
    Ok(count)
}

pub fn remove(app: &AppHandle, job: &str) -> Result<(), String> {
    let exports = app.state::<ExportState>();
    let staging = with_queue(&exports, |q| q.job(job)).and_then(|j| proof_staging(&j.request));
    with_queue(&exports, |q| q.remove(job)).ok_or("This export cannot be removed.")?;
    if let Some(staging) = staging {
        crate::proof_sheet::remove_staging(app, &staging);
    }
    notify(app);
    Ok(())
}

/// Pauses a job: a running one after its photos in progress (the queue
/// then goes on), a waiting one at once.
pub fn pause(app: &AppHandle, job: &str) -> Result<(), String> {
    let exports = app.state::<ExportState>();
    // A paused Edit With render could never be resumed (`resume`), and its
    // Edit With waits for every render: it is cancelled instead.
    if with_queue(&exports, |q| q.job(job)).is_some_and(|j| edit_with_of(&j.request).is_some()) {
        return Err("An Edit With render is not paused: cancel it instead.".into());
    }
    // Told under the lock: the job's last queue snapshot cannot come first.
    let pausing = with_running(&exports.running_jobs, job, |running, _| {
        running.paused.store(true, Ordering::SeqCst);
        let _ = app.emit("export-job-pausing", job);
        (
            Arc::clone(&running.paused),
            Arc::clone(&running.cancelled),
            Arc::clone(&running.run),
        )
    });
    if let Some((paused, cancelled, run)) = pausing {
        // No photo of it in progress: it ends now (outside the lock).
        settle(app, job, &paused, &cancelled, &run);
        return Ok(());
    }
    with_queue(&exports, |q| q.pause(job)).ok_or("This export cannot be paused.")?;
    notify(app);
    Ok(())
}

/// Cancels one job and lets the queue go on. A running job that runs alone
/// stops at the next checkpoint; one sharing its photos' develop with other
/// recipes starts no further photo. A waiting or paused job is cancelled at
/// once. Its photos that did not export stay for a resume.
pub fn cancel(app: &AppHandle, job: &str) -> Result<(), String> {
    let exports = app.state::<ExportState>();
    // Under the lock: the runner cannot move on to another export
    // meanwhile, which the cancel would otherwise stop.
    let cancelled = with_running(&exports.running_jobs, job, |running, alone| {
        // Recorded first: also a run that stops before its first photo
        // ends the job as cancelled.
        running.cancelled.store(true, Ordering::SeqCst);
        let switches = (
            Arc::clone(&running.paused),
            Arc::clone(&running.cancelled),
            Arc::clone(&running.run),
        );
        if alone {
            // Before its export task starts (the photos are still read) there
            // is no task to stop: the job ends as the others do.
            crate::export_processing::cancel_running_export(app)
                .err()
                .map(|_| switches)
        } else {
            Some(switches)
        }
    });
    if let Some(stopped) = cancelled {
        if let Some((paused, cancelled, run)) = stopped {
            settle(app, job, &paused, &cancelled, &run);
        }
        return Ok(());
    }
    with_queue(&exports, |q| q.cancel(job)).ok_or("This export cannot be cancelled.")?;
    notify(app);
    Ok(())
}

/// Called by Cancel: the queue waits until the next export or resume.
pub fn hold(exports: &ExportState) {
    exports.set_held(true);
}

/// Hold queue / Start queue: whether waiting jobs start; running ones are
/// left alone.
pub fn set_held(app: &AppHandle, held: bool) {
    let exports = app.state::<ExportState>();
    exports.set_held(held);
    notify(app);
    if !held {
        kick(app);
    }
}

/// Whether a waiting, running or paused job reads photographs in, writes
/// into or was submitted from the folder `dir` (a session about to move:
/// such a job would find its photographs gone). Finished, failed, cancelled
/// and interrupted jobs do not count.
pub fn has_unfinished_job_in(exports: &ExportState, dir: &Path) -> bool {
    unfinished_job_in(&exports.queue, dir)
}

fn unfinished_job_in(queue: &Mutex<Option<ExportQueue>>, dir: &Path) -> bool {
    let jobs = on_queue(queue, |q| q.jobs()).unwrap_or_default();
    jobs.iter()
        .filter(|job| {
            matches!(
                job.state,
                JobState::Queued | JobState::Running | JobState::Paused
            )
        })
        .any(|job| request_uses(&job.request, dir))
}

/// Whether the stored request (`ExportRequest` as JSON) names a photograph,
/// its output or its library in or at `dir`.
fn request_uses(request: &Value, dir: &Path) -> bool {
    let text = |key: &str| request.get(key).and_then(Value::as_str);
    let photos = request
        .get("paths")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str);
    let library = request
        .get("library")
        .and_then(|library| library.get("library"))
        .and_then(Value::as_str);
    let sheet = request
        .get("proofSheet")
        .and_then(|sheet| sheet.get("destination"))
        .and_then(Value::as_str);
    photos
        .chain(text("outputFolderOrFile"))
        .chain(sheet)
        .chain(library)
        .any(|path| Path::new(path).starts_with(dir))
}

pub fn snapshot(exports: &ExportState) -> Snapshot {
    let jobs = with_queue(exports, |q| q.jobs()).unwrap_or_default();
    Snapshot {
        edit_with: jobs
            .iter()
            .filter(|job| edit_with_of(&job.request).is_some())
            .map(|job| job.id.clone())
            .collect(),
        jobs,
        held: exports.is_held(),
    }
}

fn notify(app: &AppHandle) {
    let _ = app.emit(
        "export-queue-changed",
        snapshot(&app.state::<ExportState>()),
    );
}

/// Starts the runner unless it is already working through the queue.
fn kick(app: &AppHandle) {
    if app
        .state::<ExportState>()
        .runner_active
        .swap(true, Ordering::SeqCst)
    {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        #[cfg(target_os = "macos")]
        let _activity = crate::photo_activity::PhotoActivity::export();
        let handle = &app;
        if drain_queue(
            &app.state::<ExportState>(),
            |jobs| async move { run_jobs(handle, &jobs).await },
            || notify(&app),
        )
        .await
        {
            kick(&app);
        }
    });
}

/// Runs admitted groups, returning whether to start another pass.
async fn drain_queue<F: Future<Output = ()>>(
    exports: &ExportState,
    run: impl Fn(Vec<Job>) -> F,
    refresh: impl Fn(),
) -> bool {
    while !exports.is_held() {
        let Some(jobs) = with_queue(exports, |q| {
            q.start_next_with(|a, b| same_photos(&a.request, &b.request))
        }) else {
            // A queue-wide failure can leave all jobs queued. Avoid a tight
            // restart loop until a new export or resume starts the runner.
            exports.runner_active.store(false, Ordering::SeqCst);
            return false;
        };
        if jobs.is_empty() {
            // Admission can fail the last queued job without a render.
            refresh();
            break;
        }
        run(jobs).await;
        with_queue(exports, prune_finished);
        refresh();
    }
    exports.runner_active.store(false, Ordering::SeqCst);
    // An export queued while the runner was finishing.
    !exports.is_held() && with_queue(exports, ExportQueue::has_queued_jobs) == Some(true)
}

fn runnable_or_fail(exports: &ExportState, job: &Job) -> Option<ExportRequest> {
    match runnable(&job.request) {
        Ok(request) => Some(request),
        Err(e) => {
            log::error!("Export '{}' cannot run: {e}", job.label);
            with_queue(exports, |q| q.fail(&job.id, &e));
            None
        }
    }
}

/// The AI Denoise models a run loads at its start: those of the photos it
/// still exports (`pending`, indices of the `total` photos of the request;
/// `photo_models` the models one photo needs). `stored`, the set read when
/// the request was queued, is that of all `total` photos and serves only a
/// run that still exports all of them (G74/MEMUNL2). Reading the photos
/// can take long (a slow drive): it ends empty when `stopped`.
fn start_denoise_models(
    stored: Option<&BTreeSet<usize>>,
    pending: &HashSet<usize>,
    total: usize,
    stopped: impl Fn() -> bool,
    photo_models: impl Fn(usize) -> BTreeSet<usize>,
) -> BTreeSet<usize> {
    match stored {
        Some(stored) if pending.len() >= total => stored.clone(),
        _ => {
            let mut models = BTreeSet::new();
            for &index in pending {
                // `stopped` (every job paused or cancelled while the photos
                // are read): no model is needed any more.
                if stopped() {
                    return BTreeSet::new();
                }
                models.extend(photo_models(index));
            }
            models
        }
    }
}

/// The event that ends a run whose jobs were all paused or cancelled before
/// its export task started (`jobs_going_on`: whether each goes on): the one
/// a run that stopped short ends with (`export-paused`, the Export dialog
/// back to idle), so the dialog agrees with the queue (G74/MEMUNL2 review
/// r2). None while a job goes on.
fn stopped_run_event(jobs_going_on: impl IntoIterator<Item = bool>) -> Option<&'static str> {
    let mut any = false;
    for goes_on in jobs_going_on {
        if goes_on {
            return None;
        }
        any = true;
    }
    any.then_some("export-paused")
}

/// Runs queued jobs over the same photos as one export (`same_photos`).
async fn run_jobs(app: &AppHandle, jobs: &[Job]) {
    let exports = app.state::<ExportState>();
    let mut targets = Vec::with_capacity(jobs.len());
    let mut trackings: Vec<(&str, Tracking)> = Vec::with_capacity(jobs.len());
    let mut first: Option<ExportRequest> = None;
    let mut sheets: Vec<(String, crate::proof_sheet::ProofJob, PathBuf)> = Vec::new();
    for job in jobs {
        let Some(request) = runnable_or_fail(&exports, job) else {
            continue;
        };
        let Some(items) = with_queue(&exports, |q| match q.items(&job.id) {
            Ok(items) => Ok(Some(items)),
            Err(err) => {
                q.fail(&job.id, &format!("Cannot read queued photos: {err:#}"))?;
                Ok(None)
            }
        })
        .flatten() else {
            continue;
        };
        // A sheet photo whose render is still in the sheet's folder and whose
        // recipe was let go (it rendered) needs no new render: a retry of a
        // sheet that could not be written then only writes the sheet.
        let items: Vec<Item> = if request.proof_sheet.is_some() {
            items
                .into_iter()
                .map(|mut item| {
                    let rendered = item.state != ItemState::Done
                        && item.output.as_deref().is_some_and(Path::is_file)
                        && with_queue(&exports, |q| q.item_snapshot(&job.id, item.index))
                            .is_some_and(|snapshot| snapshot.is_none());
                    if rendered
                        && with_queue(&exports, |q| q.item_done(&job.id, item.index)).is_some()
                    {
                        item.state = ItemState::Done;
                    }
                    item
                })
                .collect()
        } else {
            items
        };
        let start = run_start(job, &items);
        let tracking = Tracking {
            job: job.id.clone(),
            already_done: start.already_done,
            pending: Arc::new(start.pending),
            blocked: Arc::new(start.blocked),
            cancelled: Arc::new(AtomicBool::new(false)),
            paused: Arc::new(AtomicBool::new(false)),
            run: Arc::default(),
            app: app.clone(),
        };
        trackings.push((&job.label, tracking.clone()));
        if let Some(sheet) = &request.proof_sheet {
            sheets.push((
                job.id.clone(),
                sheet.clone(),
                PathBuf::from(&request.output_folder_or_file),
            ));
        }
        targets.push(ExportTarget {
            output_folder_or_file: request.output_folder_or_file.clone(),
            is_explicit_file_path: request.is_explicit_file_path,
            confirmed: request.confirmed_file.clone(),
            base_origin_folders: request.base_origin_folders.clone(),
            export_settings: request.export_settings.clone(),
            output_format: request.output_format.clone(),
            tracking: Some(tracking),
        });
        first.get_or_insert(request);
    }
    let Some(request) = first else {
        return;
    };
    // Registered before the photos are read below (a slow drive): Pause and
    // Cancel act on the job from now on, and the read stops for them.
    *lock_recover(&exports.running_jobs) = trackings
        .iter()
        .map(|(_, t)| RunningJob {
            id: t.job.clone(),
            paused: Arc::clone(&t.paused),
            cancelled: Arc::clone(&t.cancelled),
            run: Arc::clone(&t.run),
        })
        .collect();
    let job_ids: Vec<String> = trackings.iter().map(|(_, t)| t.job.clone()).collect();
    let photo_app = app.clone();
    let mut photos = queued_photos(&request, job_ids, move |job, index| {
        with_queue(&photo_app.state::<ExportState>(), |q| {
            q.item_snapshot(job, index)
        })
        .flatten()
    });
    {
        // The models the run loads at its start are those of the photos it
        // still exports (a resumed or partly done export needs fewer than
        // its batch did when it was queued).
        let pending: HashSet<usize> = trackings
            .iter()
            .flat_map(|(_, tracking)| tracking.pending.iter().copied())
            .collect();
        let paths = request.paths.clone();
        let read = Arc::clone(&photos.read);
        let stored = photos.denoise_models.clone();
        let switches: Vec<Tracking> = trackings.iter().map(|(_, t)| t.clone()).collect();
        let known = request
            .pinned
            .as_ref()
            .is_some_and(|pinned| pinned.sensor_denoise_models.is_some());
        photos.denoise_models = tauri::async_runtime::spawn_blocking(move || {
            start_denoise_models(
                known.then_some(&stored),
                &pending,
                paths.len(),
                // Every job paused or cancelled meanwhile: nothing to load.
                || switches.iter().all(|t| !t.goes_on()),
                |index| match (read(index), paths.get(index)) {
                    (Ok(photo), Some(path)) => denoise_models([(photo.adjustments, path)]),
                    _ => BTreeSet::new(),
                },
            )
        })
        .await
        .unwrap_or_default();
    }
    let _ = app.emit(
        "export-job-started",
        serde_json::json!({
            "id": jobs[0].id,
            "ids": trackings.iter().map(|(_, t)| &t.job).collect::<Vec<_>>(),
            "label": jobs[0].label,
            "current": trackings.iter().map(|(_, t)| t.already_done).sum::<usize>(),
            "total": request.paths.len() * trackings.len(),
        }),
    );
    notify(app);
    // Every job paused or cancelled while the photos were read: nothing
    // starts (no device, no model), the jobs end below as they were stopped.
    if let Some(event) = stopped_run_event(trackings.iter().map(|(_, t)| t.goes_on())) {
        log::info!("Export: every job was stopped before its first photo");
        // The dialog was set to Exporting by the start event above.
        let _ = app.emit(event, ());
    } else {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let started = export_images_impl(
            request.paths.clone(),
            targets,
            photos,
            app.clone(),
            Some(tx),
            None,
        )
        .await;
        if let Err(e) = started {
            let _ = app.emit("export-error", e.clone());
            for (label, tracking) in &trackings {
                log::error!("Export '{label}' could not start: {e}");
                for index in tracking.pending.iter() {
                    with_queue(&exports, |q| q.item_failed(&tracking.job, *index, &e));
                }
            }
        } else {
            let _ = rx.await;
        }
    }
    lock_recover(&exports.running_jobs).clear();
    // Proof sheets whose photos are all rendered are written now, before
    // their jobs end; one not written fails its job (retry writes it).
    let mut outputs = Vec::new();
    let mut total = 0;
    for (job, sheet, staging) in &sheets {
        let Some((_, tracking)) = trackings.iter().find(|(_, t)| &t.job == job) else {
            continue;
        };
        if !tracking.goes_on() || tracking.run.state().settled {
            continue;
        }
        total += usize::from(sheet.sheet.pdf)
            + usize::from(sheet.sheet.jpeg)
                * request
                    .paths
                    .len()
                    .div_ceil(sheet.sheet.photos_per_page().max(1));
        outputs.extend(write_proof_sheet(app, job, sheet.clone(), staging).await);
    }
    // (Cancel in the Export dialog holds the queue itself; a job cancelled
    // in the queue panel lets it go on.)
    for (_, tracking) in &trackings {
        // Settled already: stopped on its own while the others went on.
        if !tracking.run.claim_settlement() {
            continue;
        }
        let end = if tracking.cancelled.load(Ordering::SeqCst) {
            RunEnd::Cancelled
        } else if tracking.is_paused() {
            RunEnd::Paused
        } else {
            RunEnd::Completed
        };
        with_queue(&exports, |q| q.finish(&tracking.job, end));
    }
    // Resumed jobs report the outputs of this attempt. Sheet photos are
    // staged renders; the files their composition wrote are counted above.
    for (_, tracking) in &trackings {
        if sheets.iter().any(|(job, _, _)| job == &tracking.job) {
            continue;
        }
        total += tracking.pending.len() + tracking.blocked.len();
        outputs.extend(new_outputs(
            with_queue(&exports, |q| q.items(&tracking.job)).unwrap_or_default(),
            &tracking.pending,
        ));
    }
    if !outputs.is_empty() {
        let _ = app.emit(
            "export-outputs-written",
            serde_json::json!({ "outputs": outputs, "total": total }),
        );
    }
}

/// How a sheet that could not be written fails its last photo; a retry
/// writes it from the renders it kept (`run_jobs`).
const SHEET_NOT_WRITTEN: &str = "The proof sheet was not written";

/// Writes the proof sheet of `job` when every photo of it is rendered: its
/// photos then point at the sheet and their renders are removed. A sheet
/// that cannot be written fails the job's last photo with the reason, so
/// the job can be retried.
async fn write_proof_sheet(
    app: &AppHandle,
    job: &str,
    sheet: crate::proof_sheet::ProofJob,
    staging: &Path,
) -> Vec<PathBuf> {
    let exports = app.state::<ExportState>();
    let items = with_queue(&exports, |q| q.items(job)).unwrap_or_default();
    if items.is_empty() || items.iter().any(|item| item.state != ItemState::Done) {
        return Vec::new();
    }
    let last = items.iter().map(|item| item.index).max().unwrap_or(0);
    let composed =
        tauri::async_runtime::spawn_blocking(move || crate::proof_sheet::compose(&items, &sheet))
            .await
            .map_err(|e| e.to_string())
            .and_then(|written| written);
    match composed {
        Ok(written) => {
            if let Some(first) = written.first() {
                with_queue(&exports, |q| q.set_outputs(job, first));
            }
            crate::proof_sheet::remove_staging(app, staging);
            written
        }
        Err(e) => {
            log::error!("Proof sheet not written: {e}");
            with_queue(&exports, |q| {
                q.item_failed(job, last, &format!("{SHEET_NOT_WRITTEN}: {e}"))
            });
            Vec::new()
        }
    }
}

/// Only successful items admitted in this run are newly written outputs.
fn new_outputs(items: Vec<Item>, pending: &HashSet<usize>) -> Vec<PathBuf> {
    items
        .into_iter()
        .filter(|item| pending.contains(&item.index) && item.state == ItemState::Done)
        // A skipped photo wrote nothing ("If a file exists").
        .filter(|item| !item.outcome.is_some_and(|outcome| outcome.is_skip()))
        .filter_map(|item| item.output)
        .collect()
}

pub fn export_queue_jobs_blocking(app: &AppHandle) -> Snapshot {
    snapshot(&app.state::<ExportState>())
}

#[tauri::command]
pub async fn export_queue_jobs(app: AppHandle) -> Snapshot {
    tauri::async_runtime::spawn_blocking(move || export_queue_jobs_blocking(&app))
        .await
        .expect("export_queue_jobs task panicked")
}

/// The photos of a job with their state, output, error and timing.
pub fn export_queue_items_blocking(app: &AppHandle, job: String) -> Result<Vec<Item>, String> {
    let exports = app.state::<ExportState>();
    with_queue(&exports, |q| q.items(&job))
        .ok_or_else(|| "This export is no longer in the queue.".into())
}

#[tauri::command]
pub async fn export_queue_items(job: String, app: AppHandle) -> Result<Vec<Item>, String> {
    tauri::async_runtime::spawn_blocking(move || export_queue_items_blocking(&app, job))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn export_queue_pause(job: String, app: AppHandle) -> Result<(), String> {
    pause(&app, &job)
}

#[tauri::command]
pub fn export_queue_cancel(job: String, app: AppHandle) -> Result<(), String> {
    cancel(&app, &job)
}

#[tauri::command]
pub fn export_queue_hold(held: bool, app: AppHandle) {
    set_held(&app, held);
}

#[tauri::command]
pub fn export_queue_resume(job: String, app: AppHandle) -> Result<usize, String> {
    resume(&app, &job)
}

#[tauri::command]
pub fn export_queue_remove(job: String, app: AppHandle) -> Result<(), String> {
    remove(&app, &job)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export_processing::PinnedPhoto;
    use rawtonic_fs::Canonical;
    use serde_json::json;
    use std::{sync::mpsc, thread, time::Duration};

    #[test]
    fn a_recovered_edit_target_keeps_only_the_metadata_its_file_embeds() {
        // A finished Edit With job of an earlier build kept the photo's
        // full library metadata with its target.
        let job = |settings: Value| {
            json!({
                "outputFormat": "tiff",
                "exportSettings": settings,
                "editTarget": {
                    "source": "/S/Capture/A.NEF", "target": "/S/Capture/A_edit.tif",
                    "library": "/S",
                    "metadata": {"rating": 3, "label": "", "flag": 0, "keywords": ["k"],
                        "title": "Harbour", "description": "", "creator": "Ada",
                        "copyright": "(c) Ada",
                        "iptc": {"creatorEmail": "ada@example.org", "city": "Kiel",
                            "usageTerms": "Editorial only"}},
                },
            })
        };
        let stripped = completed_target(&job(json!({"keepMetadata": false})))
            .unwrap()
            .metadata
            .unwrap();
        assert_eq!(stripped.creator, "Ada");
        assert_eq!(
            stripped.iptc.keys().collect::<Vec<_>>(),
            ["usageTerms"],
            "no contact details or place"
        );
        assert_eq!((stripped.rating, stripped.title.as_str()), (0, ""));
        // Settings it lacks count as the stricter ones.
        assert_eq!(
            completed_target(&job(json!({}))).unwrap().metadata,
            Some(stripped)
        );
        let contact = completed_target(&job(
            json!({"keepMetadata": false, "keepCreatorContact": true}),
        ))
        .unwrap()
        .metadata
        .unwrap();
        assert!(contact.iptc.contains_key("creatorEmail") && !contact.iptc.contains_key("city"));
        // Such a job's render gets repaired on recovery; one registered
        // with what its file embeds needs none.
        let (target, stored) =
            registered_before_the_rule(&job(json!({"keepMetadata": false}))).unwrap();
        assert_eq!(
            (target.metadata.unwrap().iptc.len(), stored.iptc.len()),
            (1, 3)
        );
        assert!(registered_before_the_rule(&job(json!({"keepMetadata": true}))).is_none());
        let all = completed_target(&job(json!({"keepMetadata": true})))
            .unwrap()
            .metadata
            .unwrap();
        assert_eq!(all.iptc.get("city").map(String::as_str), Some("Kiel"));
    }

    #[test]
    fn a_recovered_edit_target_keeps_its_generated_marking() {
        // Recovery and Try again register a finished render from the target
        // its job kept: one with generated areas is marked by the library
        // (`open_with::link_render`).
        let job = |generated: Option<bool>| {
            let mut target = json!({
                "source": "/S/Capture/A.NEF", "target": "/S/Capture/A_edit.tif",
                "library": "/S",
            });
            if let Some(generated) = generated {
                target["generated"] = json!(generated);
            }
            json!({"outputFormat": "tiff", "exportSettings": {}, "editTarget": target})
        };
        assert!(completed_target(&job(Some(true))).unwrap().generated);
        assert!(!completed_target(&job(Some(false))).unwrap().generated);
        // A job of a build before the marking had no generated renders.
        assert!(!completed_target(&job(None)).unwrap().generated);
    }

    fn running(jobs: &[&str]) -> Arc<Running> {
        Arc::new(Mutex::new(
            jobs.iter()
                .map(|id| RunningJob {
                    id: id.to_string(),
                    paused: Arc::default(),
                    cancelled: Arc::default(),
                    run: Arc::default(),
                })
                .collect(),
        ))
    }

    /// Two catalogs that both hold `Photos/A.jpg`, each with its own
    /// recipe and rating, and an export request for `paths`.
    struct TwoCatalogs {
        _tmp: tempfile::TempDir,
        a: rawtonic_catalog::Library,
        b: rawtonic_catalog::Library,
        source: std::path::PathBuf,
    }

    fn two_catalogs() -> TwoCatalogs {
        use rawtonic_catalog::{Library, Mode};
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonical().unwrap();
        std::fs::create_dir_all(root.join("Photos")).unwrap();
        let source = root.join("Photos/A.jpg");
        std::fs::write(&source, b"jpeg").unwrap();
        let catalog = |name: &str, exposure: f64, rating: u8| {
            let lib = Library::create(&root.join(name), name, Mode::Catalog).unwrap();
            let asset = lib.add_asset(&source).unwrap();
            lib.save_editor_state(&asset.id, &recipe(exposure, rating, &["color:red"]))
                .unwrap();
            lib
        };
        TwoCatalogs {
            a: catalog("A", 1.0, 4),
            b: catalog("B", 2.0, 1),
            _tmp: tmp,
            source,
        }
    }

    fn recipe(exposure: f64, rating: u8, tags: &[&str]) -> Value {
        json!({"version": 1, "rating": rating, "tags": tags, "adjustments": {"exposure": exposure}})
    }

    fn request(paths: &[String], library: Option<&std::path::Path>) -> ExportRequest {
        serde_json::from_value(json!({
            "paths": paths, "outputFolderOrFile": "/out", "isExplicitFilePath": false,
            "baseOriginFolders": [], "exportSettings": {"jpegQuality": 85, "keepMetadata": true, "stripGps": false},
            "outputFormat": "jpeg", "currentEditPath": null, "currentEditAdjustments": null,
            "library": match library {
                Some(dir) => json!({"library": dir}),
                None => json!("noLibrary"),
            },
        }))
        .unwrap()
    }

    /// A queue of its own, as the app's.
    fn test_queue() -> (tempfile::TempDir, Arc<Mutex<Option<ExportQueue>>>) {
        let tmp = tempfile::tempdir().unwrap();
        let queue = ExportQueue::open(&tmp.path().join("export-queue.sqlite")).unwrap();
        (tmp, Arc::new(Mutex::new(Some(queue))))
    }

    #[tokio::test]
    async fn the_runner_stops_after_a_queue_wide_error_even_with_work_waiting() {
        let (dir, exports, id) = runner_with_waiting_job(&json!({}));
        rusqlite::Connection::open(dir.path().join("export-queue.sqlite"))
            .unwrap()
            .execute_batch(
                "CREATE TRIGGER fail_admission BEFORE UPDATE OF state ON jobs
                 WHEN NEW.state='running'
                 BEGIN SELECT RAISE(ROLLBACK, 'queue-wide admission error'); END;",
            )
            .unwrap();

        let restart = drain_queue(
            &exports,
            |_| async { panic!("no job should render") },
            || panic!("no job changed"),
        )
        .await;
        assert!(!restart);
        assert!(!exports.runner_active.load(Ordering::SeqCst));
        assert_eq!(
            with_queue(&exports, ExportQueue::has_queued_jobs),
            Some(true)
        );
        assert_eq!(
            with_queue(&exports, |q| q.job(&id)).unwrap().state,
            JobState::Queued
        );
    }

    #[tokio::test]
    async fn the_runner_refreshes_when_admission_fails_its_last_job() {
        let (dir, exports, id) = runner_with_waiting_job(&json!({}));
        rusqlite::Connection::open(dir.path().join("export-queue.sqlite"))
            .unwrap()
            .execute_batch(
                "CREATE TRIGGER fail_admission BEFORE UPDATE OF state ON jobs
                 WHEN NEW.state='running'
                 BEGIN SELECT RAISE(ABORT, 'job admission error'); END;",
            )
            .unwrap();
        let refreshes = std::cell::RefCell::new(Vec::new());

        let restart = drain_queue(
            &exports,
            |_| async { panic!("no job should render") },
            || refreshes.borrow_mut().push(snapshot(&exports)),
        )
        .await;

        assert!(!restart);
        assert!(!exports.runner_active.load(Ordering::SeqCst));
        let refreshes = refreshes.into_inner();
        assert_eq!(refreshes.len(), 1);
        let jobs = &refreshes[0].jobs;
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].id, id);
        assert_eq!(jobs[0].state, JobState::Failed);
        assert_eq!(jobs[0].failed, 1);
        assert!(jobs[0].failures[0].error.contains("job admission error"));
    }

    #[test]
    fn an_unrunnable_proof_sheet_can_fail_with_every_photo_already_done() {
        // An old stored sheet has its staged render but no pinned request.
        let mut stored = serde_json::to_value(request(&["/photos/a.NEF".into()], None)).unwrap();
        stored["proofSheet"] = json!({
            "sheet": {"pageWidthMm": 210, "pageHeightMm": 297, "marginsMm": [10, 10, 10, 10],
                      "columns": 1, "rows": 1, "gapMm": 0},
            "destination": "/out", "stem": "Sheet",
            "values": rawtonic_export::proof_sheet::PageValues::default(),
            "captions": [""], "generated": false,
        });
        let (dir, exports, id) = runner_with_waiting_job(&stored);
        let rendered = dir.path().join("rendered.jpg");
        std::fs::write(&rendered, b"staged render").unwrap();
        let job = with_queue(&exports, |q| {
            let job = q.start_next()?.unwrap();
            let request: ExportRequest = serde_json::from_value(job.request.clone()).unwrap();
            assert!(request.proof_sheet.is_some());
            assert!(request.pinned.is_none());
            q.item_started(&id, 0, &rendered)?;
            q.item_done(&id, 0)?;
            Ok(job)
        })
        .unwrap();

        assert!(runnable_or_fail(&exports, &job).is_none());
        *lock_recover(&exports.queue) =
            Some(ExportQueue::open(&dir.path().join("export-queue.sqlite")).unwrap());
        let snapshot_after_failure = snapshot(&exports);
        let jobs = &snapshot_after_failure.jobs;
        assert_eq!(jobs.len(), 1);
        assert_eq!(
            (jobs[0].state, jobs[0].done, jobs[0].failed),
            (JobState::Failed, 1, 0)
        );
        assert!(jobs[0].failures.is_empty());
        let wire: Value =
            serde_json::from_slice(&serde_json::to_vec(&snapshot_after_failure).unwrap()).unwrap();
        assert_eq!(
            wire,
            json!({
                "jobs": [{
                    "id": id, "label": "Export", "state": "failed",
                    "createdAt": jobs[0].created_at,
                    "total": 1, "done": 1, "failed": 0, "failures": [],
                    "skipped": 0, "replaced": 0, "keptBoth": 0,
                    "error": "This export was queued by an older version of Rawtonic: export it again.",
                }],
                "editWith": [],
                "held": false,
            })
        );
        let item = with_queue(&exports, |q| q.item(&id, 0)).unwrap();
        assert_eq!(item.state, ItemState::Done);
        assert_eq!(item.output.as_deref(), Some(rendered.as_path()));
        assert_eq!(std::fs::read(&rendered).unwrap(), b"staged render");

        assert_eq!(with_queue(&exports, |q| q.retry(&id)), Some(0));
        let retried = &snapshot(&exports).jobs[0];
        assert_eq!((retried.state, retried.done), (JobState::Queued, 1));
        assert_eq!(retried.error, None);
    }

    fn runner_with_waiting_job(request: &Value) -> (tempfile::TempDir, ExportState, String) {
        let dir = tempfile::tempdir().unwrap();
        let queue = ExportQueue::open(&dir.path().join("export-queue.sqlite")).unwrap();
        let id = queue
            .enqueue("Export", request, &["/photos/a.NEF".into()])
            .unwrap();
        let exports = ExportState {
            queue: Mutex::new(Some(queue)),
            runner_active: AtomicBool::new(true),
            ..Default::default()
        };
        (dir, exports, id)
    }

    /// A request queued as `enqueue_all` queues it (`queue_pinned`).
    struct Queued {
        _tmp: tempfile::TempDir,
        queue: Arc<Mutex<Option<ExportQueue>>>,
        job: String,
        request: ExportRequest,
    }

    fn try_queued(request: ExportRequest) -> Result<Queued, String> {
        let (tmp, queue) = test_queue();
        let job = queue_pinned(&queue, vec![request])?.remove(0);
        let request = on_queue(&queue, |q| q.job(&job))
            .map(|job| serde_json::from_value(job.request).unwrap())?;
        Ok(Queued {
            _tmp: tmp,
            queue,
            job,
            request,
        })
    }

    fn queued(request: ExportRequest) -> Queued {
        try_queued(request).unwrap()
    }

    impl Queued {
        /// What the runner reads of the job's photos.
        fn photos(&self) -> ExportPhotos {
            let queue = Arc::clone(&self.queue);
            queued_photos(&self.request, vec![self.job.clone()], move |job, i| {
                on_queue(&queue, |q| q.item_snapshot(job, i)).unwrap()
            })
        }

        /// What the runner reads for each photo of the job.
        fn as_run(&self) -> Vec<PinnedPhoto> {
            let photos = self.photos();
            (0..self.request.paths.len())
                .map(|i| (photos.read)(i).unwrap())
                .collect()
        }
    }

    #[test]
    fn a_quit_ends_edit_with_jobs_as_cancelled_and_offers_their_run_once() {
        let tmp = tempfile::tempdir().unwrap();
        let photo = |name: &str| {
            let path = tmp.path().join(name);
            std::fs::write(&path, b"raw").unwrap();
            path.to_string_lossy().into_owned()
        };
        let (a, b, c) = (photo("A.NEF"), photo("B.NEF"), photo("C.NEF"));
        let run = EditWithRun {
            id: "click".into(),
            program: "/Applications/Editor.app".into(),
            photos: vec![a.clone(), b.clone()],
        };
        // One Edit With click (a job per photo) and a plain export.
        let edit = |path: &String| ExportRequest {
            edit_with: Some(run.clone()),
            ..request(std::slice::from_ref(path), None)
        };
        let (_dir, queue) = test_queue();
        let ids = queue_pinned(
            &queue,
            vec![edit(&a), edit(&b), request(std::slice::from_ref(&c), None)],
        )
        .unwrap();
        // The quit comes while the first render runs.
        on_queue(&queue, |q| {
            q.start_next()?;
            q.recover()
        })
        .unwrap();
        let runs = on_queue(&queue, end_interrupted_edits).unwrap();
        assert_eq!(runs[0].run, run);
        assert!(runs[0].completed.is_empty());
        let state = |id: &str| on_queue(&queue, |q| q.job(id)).unwrap().state;
        // Neither render is resumed (nothing would hand it over)…
        assert!(on_queue(&queue, |q| q.job(&ids[0])).is_err());
        assert!(on_queue(&queue, |q| q.job(&ids[1])).is_err());
        // …while the plain export waits for Start as before.
        assert_eq!(state(&ids[2]), JobState::Queued);
        // Offered once: the next start finds nothing more to end.
        assert!(on_queue(&queue, end_interrupted_edits).unwrap().is_empty());
    }

    #[test]
    fn retry_does_not_render_photos_that_finished_before_quit() {
        for stage in 0..6 {
            let finished_job = stage >= 2;
            let tmp = tempfile::tempdir().unwrap();
            let a = tmp.path().join("A.NEF").to_string_lossy().into_owned();
            let b = tmp.path().join("B.NEF").to_string_lossy().into_owned();
            std::fs::write(&a, b"raw").unwrap();
            std::fs::write(&b, b"raw").unwrap();
            let run = EditWithRun {
                id: "click".into(),
                program: "Editor.exe".into(),
                photos: vec![a.clone(), b.clone()],
            };
            let catalog = tmp.path().join("Catalog");
            let lib =
                rawtonic_catalog::Library::create(&catalog, "C", rawtonic_catalog::Mode::Catalog)
                    .unwrap();
            let edit = |path: &String| ExportRequest {
                edit_with: Some(run.clone()),
                output_folder_or_file: format!("{path}.tif"),
                is_explicit_file_path: true,
                replace_confirmed: false,
                confirmed_file: None,
                panel_stamp: None,
                ..request(std::slice::from_ref(path), Some(&catalog))
            };
            let (_dir, queue) = test_queue();
            let ids = queue_pinned(&queue, vec![edit(&a), edit(&b)]).unwrap();
            on_queue(&queue, |q| {
                if stage == 0 {
                    return q.recover();
                }
                q.start_next()?;
                if finished_job {
                    std::fs::write(format!("{a}.tif"), b"finished render")?;
                    q.item_done(&ids[0], 0)?;
                    q.finish(&ids[0], rawtonic_export::queue::RunEnd::Completed)?;
                    if stage >= 3 {
                        q.start_next()?;
                    }
                    if stage == 4 {
                        std::fs::write(format!("{b}.tif"), b"finished render")?;
                        q.item_done(&ids[1], 0)?;
                        q.finish(&ids[1], RunEnd::Completed)?;
                    }
                    if stage == 5 {
                        q.finish(&ids[1], RunEnd::Cancelled)?;
                    }
                } else {
                    // Published, but quit before item_done/job completion.
                    let output = std::path::PathBuf::from(format!("{a}.tif"));
                    q.item_started(&ids[0], 0, &output)?;
                    std::fs::write(output, b"finished render")?;
                }
                q.recover()
            })
            .unwrap();
            let recovered = on_queue(&queue, end_interrupted_edits).unwrap();
            assert_eq!(
                recovered[0].run.photos,
                if stage == 0 {
                    vec![a.clone(), b.clone()]
                } else if stage >= 4 {
                    vec![]
                } else {
                    vec![b.clone()]
                }
            );
            assert_eq!(
                recovered[0].completed.len(),
                if stage == 0 {
                    0
                } else if stage == 4 {
                    2
                } else {
                    1
                }
            );
            if stage == 0 {
                continue;
            }
            let target = &recovered[0].completed[0];
            assert_eq!(target.source, a);
            let render = std::path::Path::new(&target.target);
            std::fs::write(render, b"finished render").unwrap();
            assert_eq!(lib.stacks().unwrap()[0].members.len(), 2);
            assert!(
                on_queue(&queue, |q| q.job(&ids[0])).is_err() || !finished_job,
                "startup releases the copied recovery row"
            );
        }
    }

    #[test]
    fn a_leftover_edit_does_not_disable_export_history_pruning() {
        let (_dir, queue) = test_queue();
        on_queue(&queue, |q| {
            let edit = serde_json::json!({"editWith": {"id":"old-click", "program":"Editor", "photos":["A.NEF"]}});
            let leftover = q.enqueue("Edit", &edit, &["A.NEF".into()])?;
            q.start_next()?; q.item_done(&leftover, 0)?; q.finish(&leftover, RunEnd::Completed)?;
            for _ in 0..KEEP_DONE+3 {
                let id = q.enqueue("Export", &serde_json::json!({}), &["B.NEF".into()])?;
                q.start_next()?; q.item_done(&id, 0)?; q.finish(&id, RunEnd::Completed)?;
            }
            prune_finished(q)?;
            assert_eq!(q.jobs()?.len(), KEEP_DONE+1);
            assert!(q.job(&leftover).is_ok(), "only the edit itself is protected");
            assert_eq!(end_interrupted_edits(q)?.len(), 1);
            assert!(q.job(&leftover).is_err(), "startup releases an orphan edit");
            prune_finished(q)?;
            assert_eq!(q.jobs()?.len(), KEEP_DONE);
            Ok(())
        }).unwrap();
    }

    #[test]
    fn a_queued_export_renders_and_embeds_what_the_library_it_was_submitted_from_held() {
        let libs = two_catalogs();
        let path = libs.source.to_string_lossy().into_owned();
        let from_a = queued(request(
            std::slice::from_ref(&path),
            Some(libs.a.directory.as_path()),
        ));
        // The user switches to catalog B and edits there, and A changes too,
        // before the job runs.
        let asset = |lib: &rawtonic_catalog::Library| lib.asset_at(&libs.source).unwrap().unwrap();
        libs.b
            .save_editor_state(&asset(&libs.b).id, &recipe(3.0, 2, &[]))
            .unwrap();
        libs.a
            .save_editor_state(&asset(&libs.a).id, &recipe(5.0, 5, &[]))
            .unwrap();
        let run = from_a.as_run();
        assert_eq!(run.len(), 1);
        assert_eq!(run[0].adjustments["exposure"], json!(1.0));
        let metadata = run[0].metadata.as_ref().expect("catalog A's metadata");
        assert_eq!((metadata.rating, metadata.label.as_str()), (4, "Red"));

        // The same photo submitted from B takes B's.
        let from_b = queued(request(&[path], Some(libs.b.directory.as_path())));
        let run = from_b.as_run();
        assert_eq!(run[0].adjustments["exposure"], json!(3.0));
        assert_eq!(run[0].metadata.as_ref().map(|m| m.rating), Some(2));
        assert!(
            !same_photos(
                &serde_json::to_value(&from_a.request).unwrap(),
                &serde_json::to_value(&from_b.request).unwrap()
            ),
            "jobs of different libraries never share a develop"
        );
    }

    #[test]
    fn a_queued_export_embeds_the_exif_and_capture_date_of_the_library_it_was_submitted_from() {
        let libs = two_catalogs();
        let path = libs.source.to_string_lossy().into_owned();
        // The photograph's sidecar is there; each catalog's editor state
        // holds its own EXIF for it.
        std::fs::write(libs.source.with_file_name("A.jpg.rrdata"), b"{}").unwrap();
        let asset = |lib: &rawtonic_catalog::Library| lib.asset_at(&libs.source).unwrap().unwrap();
        for (lib, comment, date) in [
            (&libs.a, "from A", "2020:01:02 03:04:05"),
            (&libs.b, "from B", "2021:06:07 08:09:10"),
        ] {
            let mut state = recipe(1.0, 4, &[]);
            state["exif"] = json!({"UserComment": comment, "DateTimeOriginal": date});
            lib.save_editor_state(&asset(lib).id, &state).unwrap();
        }
        let from_a = queued(request(
            std::slice::from_ref(&path),
            Some(libs.a.directory.as_path()),
        ));
        let from_b = queued(request(&[path], Some(libs.b.directory.as_path())));
        let comment = |job: &Queued| job.as_run()[0].exif.as_ref().unwrap()["UserComment"].clone();
        assert_eq!(
            (comment(&from_a), comment(&from_b)),
            ("from A".to_string(), "from B".to_string())
        );
        let year = |job: &Queued| {
            let date = job.as_run()[0].capture_date(&libs.source);
            jiff::tz::Offset::UTC.to_datetime(date).year()
        };
        assert_eq!((year(&from_a), year(&from_b)), (2020, 2021));
    }

    #[test]
    fn a_photo_without_exif_edits_embeds_its_originals_exif_whatever_is_written_later() {
        let libs = two_catalogs();
        std::fs::write(&libs.source, jpeg_with_exif(&[])).unwrap();
        let path = libs.source.to_string_lossy().into_owned();
        let job = queued(request(
            std::slice::from_ref(&path),
            Some(libs.a.directory.as_path()),
        ));
        let pinned = &job.as_run()[0];
        assert_eq!(pinned.exif, None, "no EXIF in its editor state");
        assert_eq!(
            pinned.owner.as_deref(),
            libs.a.directory.to_str(),
            "the export runs under A"
        );
        // Another library (or a later edit) writes EXIF for it meanwhile;
        // the export takes no edit from it: every field is the original's.
        std::fs::write(
            libs.source.with_file_name("A.jpg.rrdata"),
            serde_json::to_vec(&json!({"version": 1, "rating": 0, "adjustments": {},
                "exif": {"Make": "Changed later", "UserComment": "from B"}}))
            .unwrap(),
        )
        .unwrap();
        crate::session_bridge::with_culling_owner(pinned.owner.as_deref(), || {
            assert_eq!(pinned.exif(&libs.source), None);
        });
    }

    /// A camera JPEG with Make, ExposureTime 2/5 s and a UserComment over
    /// 500 bytes (with its character code), and `more` tags.
    fn jpeg_with_exif(more: &[little_exif::exif_tag::ExifTag]) -> Vec<u8> {
        use little_exif::exif_tag::ExifTag;
        let mut jpeg = Vec::new();
        image::DynamicImage::new_rgb8(16, 8)
            .write_to(
                &mut std::io::Cursor::new(&mut jpeg),
                image::ImageFormat::Jpeg,
            )
            .unwrap();
        let mut exif = little_exif::metadata::Metadata::new();
        exif.set_tag(ExifTag::Make("Maker".into()));
        exif.set_tag(ExifTag::ExposureTime(vec![little_exif::rational::uR64 {
            nominator: 2,
            denominator: 5,
        }]));
        exif.set_tag(ExifTag::UserComment(long_comment()));
        for tag in more {
            exif.set_tag(tag.clone());
        }
        exif.write_to_vec(&mut jpeg, little_exif::filetype::FileExtension::JPEG)
            .unwrap();
        jpeg
    }

    /// A UserComment of 720 bytes with its ASCII character code.
    fn long_comment() -> Vec<u8> {
        let mut comment = b"ASCII\0\0\0".to_vec();
        comment.extend((0..712).map(|i| b'a' + (i % 26) as u8));
        comment
    }

    /// A minimal little-endian TIFF RAW: IFD0 with Make and the Exif IFD,
    /// which holds ExposureTime 2/5 s and `long_comment`.
    fn raw_with_exif() -> Vec<u8> {
        let comment = long_comment();
        let entry = |tag: u16, kind: u16, count: u32, value: u32| {
            let mut e = Vec::new();
            e.extend(tag.to_le_bytes());
            e.extend(kind.to_le_bytes());
            e.extend(count.to_le_bytes());
            e.extend(value.to_le_bytes());
            e
        };
        // Layout: header 8, IFD0 at 8 (3 entries: 42) → 50,
        // Exif IFD at 50 (30) → 80, "Maker\0" at 80 → 86 (pad 88),
        // rational at 88 → 96, comment at 96. CFA marks a camera RAW.
        let mut tiff = b"II*\0".to_vec();
        tiff.extend(8u32.to_le_bytes());
        tiff.extend(3u16.to_le_bytes());
        tiff.extend(entry(262, 3, 1, 32803));
        tiff.extend(entry(0x010f, 2, 6, 80));
        tiff.extend(entry(0x8769, 4, 1, 50));
        tiff.extend(0u32.to_le_bytes());
        tiff.extend(2u16.to_le_bytes());
        tiff.extend(entry(0x829a, 5, 1, 88));
        tiff.extend(entry(0x9286, 7, comment.len() as u32, 96));
        tiff.extend(0u32.to_le_bytes());
        tiff.extend(b"Maker\0\0\0");
        tiff.extend(2u32.to_le_bytes());
        tiff.extend(5u32.to_le_bytes());
        tiff.extend(&comment);
        tiff
    }

    /// The EXIF an export of the pinned `source` embeds (Keep Metadata on),
    /// encoded.
    fn embedded_exif(pinned: &crate::export_processing::PinnedPhoto, source: &Path) -> Vec<u8> {
        crate::session_bridge::with_culling_owner(pinned.owner.as_deref(), || {
            rawtonic_export::exif_processing::export_metadata_with(
                &source.to_string_lossy(),
                "jpeg",
                rawtonic_engine::output_color_space::OutputColorSpace::Srgb,
                true,
                false,
                false,
                16,
                8,
                false,
                &|| pinned.exif(source),
                &|| None,
            )
            .unwrap()
            .exif
            .encode()
            .unwrap()
        })
    }

    /// SCW1 corpus check (ignored; `SCW1_CORPUS` = a file listing `.rrdata`
    /// files that hold an older copy of the read EXIF, `SCW1_RAWS` = a folder
    /// of RAWs given synthesized copies, `SCW1_WORK` = an empty scratch
    /// folder): on a scratch copy of each photo and its sidecar, the
    /// reduction an edit makes (`keep_own_exif`) changes neither the
    /// Keep-Metadata export's EXIF nor the EXIF text fields, capture time,
    /// rating, keywords and recipe the photo shows. Originals are never
    /// opened for writing.
    #[test]
    #[ignore]
    fn scw1_corpus_reduction_changes_no_export_and_no_shown_metadata() {
        use rawtonic_export::exif_processing::{CAPTURE_TIME_FIELDS, EDITABLE_EXIF_TEXT};
        let work = PathBuf::from(std::env::var("SCW1_WORK").unwrap());
        let mut cases: Vec<(PathBuf, Vec<u8>)> = Vec::new();
        if let Ok(list) = std::env::var("SCW1_CORPUS") {
            for line in std::fs::read_to_string(list).unwrap().lines() {
                let sidecar = PathBuf::from(line);
                let Some(source) = rawtonic_metadata::photo_ref::source_path_of_sidecar(&sidecar)
                else {
                    continue;
                };
                if source.is_file() {
                    cases.push((source, std::fs::read(&sidecar).unwrap()));
                } else {
                    println!("SKIP no original: {}", sidecar.display());
                }
            }
        }
        if let Ok(raws) = std::env::var("SCW1_RAWS") {
            let mut files: Vec<_> = std::fs::read_dir(raws)
                .unwrap()
                .map(|e| e.unwrap().path())
                .filter(|p| p.is_file())
                .collect();
            files.sort();
            for raw in files {
                let path = raw.to_string_lossy().into_owned();
                let read = crate::exif_processing::read_exif_data_from_bytes(
                    &path,
                    &std::fs::read(&raw).unwrap(),
                );
                if read.is_empty() {
                    continue;
                }
                // What earlier builds wrote: the read map, and the read map
                // with the user's edits (quotes inside a caption, a removed
                // copyright, a corrected time).
                let mut edited = read.clone();
                edited.insert(
                    "ImageDescription".into(),
                    r#"The band "Echo" tonight"#.into(),
                );
                edited.insert("Artist".into(), "Ana".into());
                edited.remove("Copyright");
                edited.insert("DateTimeOriginal".into(), "2026-10-31 00:30:00".into());
                for exif in [read, edited] {
                    let state = json!({"version": 1, "rating": 3, "tags": ["user:k"],
                        "adjustments": {"exposure": 0.5}, "exif": exif});
                    cases.push((raw.clone(), serde_json::to_vec(&state).unwrap()));
                }
            }
        }
        let (mut same, mut differ, mut full_map_differs) = (0, 0, 0);
        for (i, (source, sidecar_bytes)) in cases.iter().enumerate() {
            let dir = work.join(format!("{i:04}"));
            std::fs::create_dir(&dir).unwrap();
            let photo = dir.join(source.file_name().unwrap());
            std::fs::copy(source, &photo).unwrap();
            let sidecar = crate::exif_processing::get_primary_sidecar_path(&photo);
            std::fs::write(&sidecar, sidecar_bytes).unwrap();
            let path = photo.to_string_lossy().into_owned();
            let observe = || {
                let pinned = crate::export_processing::pin_photos(
                    std::slice::from_ref(&path),
                    None,
                    None,
                    None,
                )
                .unwrap();
                let exported = embedded_exif(&pinned[0], &photo);
                let shown = crate::exif_processing::read_rrexif_sidecar(&photo).unwrap_or_default();
                let visible: std::collections::BTreeMap<_, _> = shown
                    .iter()
                    .filter(|(k, _)| {
                        EDITABLE_EXIF_TEXT.contains(&k.as_str())
                            || CAPTURE_TIME_FIELDS.contains(&k.as_str())
                    })
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect();
                let state = crate::exif_processing::load_sidecar(&sidecar);
                let full: std::collections::BTreeMap<_, _> = shown.into_iter().collect();
                (
                    (
                        exported,
                        visible,
                        state.rating,
                        state.tags,
                        state.adjustments,
                    ),
                    full,
                )
            };
            let (before, full_before) = observe();
            let mut metadata = crate::exif_processing::load_sidecar(&sidecar);
            assert!(metadata.exif.is_some(), "{}: has a copy", source.display());
            crate::exif_processing::keep_own_exif(&mut metadata, &photo);
            assert!(metadata.exif.is_none(), "{}: reduced", source.display());
            crate::session_bridge::write_editor_sidecar(
                &sidecar,
                serde_json::to_vec_pretty(&metadata).unwrap(),
            )
            .unwrap();
            let (after, full_after) = observe();
            if before == after {
                same += 1;
            } else {
                differ += 1;
                println!(
                    "DIFFER {}: exif {} visible {:?} -> {:?} rating/tags/recipe {}",
                    source.display(),
                    before.0 == after.0,
                    before.1,
                    after.1,
                    (&before.2, &before.3, &before.4) == (&after.2, &after.3, &after.4)
                );
            }
            if full_before != full_after {
                full_map_differs += 1;
                let changed: Vec<_> = full_before
                    .keys()
                    .chain(full_after.keys())
                    .filter(|k| full_before.get(*k) != full_after.get(*k))
                    .collect::<std::collections::BTreeSet<_>>()
                    .into_iter()
                    .collect();
                println!(
                    "INFO other shown fields from the file now: {} {changed:?}",
                    source.display()
                );
            }
        }
        println!(
            "SCW1 corpus: {} cases, {same} identical, {differ} differ; other shown EXIF fields changed in {full_map_differs}",
            cases.len()
        );
        assert_eq!(differ, 0);
    }

    /// EXF1: a linked photo with its library state and a `.rrdata` beside
    /// it embeds the same EXIF whether its EXIF cache is warm (the read map
    /// cached and copied into its editor state, as earlier builds and every
    /// edit did) or cold (cleared, another computer): the original's own
    /// values — ExposureTime 2/5 s, not the 1/3 s shown; the whole comment
    /// with its character code; a JPEG's native EXIF. A user's EXIF edit and
    /// a corrected capture time still win.
    #[test]
    fn warm_and_cold_exif_caches_embed_the_originals_exif() {
        use rawtonic_catalog::{Library, Mode};
        for (name, bytes) in [("A.dng", raw_with_exif()), ("B.jpg", jpeg_with_exif(&[]))] {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path().canonical().unwrap();
            let source = root.join(name);
            std::fs::write(&source, &bytes).unwrap();
            let lib = Library::create(&root.join("Cat"), "Cat", Mode::Catalog).unwrap();
            let asset = lib.add_asset(&source).unwrap();
            let path = source.to_string_lossy().into_owned();
            let shown = crate::exif_processing::read_exif_data_from_bytes(&path, &bytes);
            if name.ends_with(".dng") {
                assert_eq!(shown["ExposureTime"], "1/3 s", "the map rounds");
            }
            assert!(shown["UserComment"].len() < 712, "{name}: the map shortens");
            let sidecar = crate::exif_processing::get_primary_sidecar_path(&source);
            let state = |exif: Option<&std::collections::HashMap<String, String>>| {
                let mut state = recipe(1.0, 3, &[]);
                if let Some(exif) = exif {
                    state["exif"] = json!(exif);
                }
                lib.save_editor_state(&asset.id, &state).unwrap();
                std::fs::write(&sidecar, state.to_string()).unwrap();
            };
            let embedded = || {
                let job = queued(request(std::slice::from_ref(&path), Some(&lib.directory)));
                embedded_exif(&job.as_run()[0], &source)
            };

            state(None);
            let cold = embedded();
            crate::exif_processing::read_exif_data(&path, &bytes);
            state(Some(&shown));
            let warm = embedded();
            assert_eq!(
                warm, cold,
                "{name}: warm and cold caches embed the same EXIF"
            );

            let read = exif::Reader::new().read_raw(cold).unwrap();
            let field = |tag| {
                read.get_field(tag, exif::In::PRIMARY)
                    .map(|f| f.value.clone())
            };
            match field(exif::Tag::ExposureTime) {
                Some(exif::Value::Rational(v)) => {
                    assert_eq!((v[0].num, v[0].denom), (2, 5), "{name}")
                }
                other => panic!("{name}: ExposureTime {other:?}"),
            }
            assert!(
                matches!(field(exif::Tag::UserComment),
                    Some(exif::Value::Undefined(v, _)) if v == long_comment()),
                "{name}: the whole comment with its code"
            );
            assert!(
                matches!(field(exif::Tag::Make),
                    Some(exif::Value::Ascii(v)) if v[0] == b"Maker"),
                "{name}"
            );

            // The user's comment edit and a corrected capture time win.
            let mut edited = shown.clone();
            edited.insert("UserComment".into(), "Edited".into());
            state(Some(&edited));
            let job = queued(request(std::slice::from_ref(&path), Some(&lib.directory)));
            let mut pinned = job.as_run()[0].clone();
            pinned.capture = Some(rawtonic_catalog::capture_time::CaptureTime {
                local: "2026-10-31 00:30:00".into(),
                subsec: None,
                offset: None,
            });
            let read = exif::Reader::new()
                .read_raw(embedded_exif(&pinned, &source))
                .unwrap();
            let field = |tag| {
                read.get_field(tag, exif::In::PRIMARY)
                    .map(|f| f.value.clone())
            };
            assert!(
                matches!(field(exif::Tag::UserComment),
                    Some(exif::Value::Undefined(v, _)) if v == b"ASCII\0\0\0Edited"),
                "{name}: {:?}",
                field(exif::Tag::UserComment)
            );
            assert!(
                matches!(field(exif::Tag::DateTimeOriginal),
                    Some(exif::Value::Ascii(v)) if v[0] == b"2026:10:31 00:30:00"),
                "{name}: {:?}",
                field(exif::Tag::DateTimeOriginal)
            );
            match field(exif::Tag::ExposureTime) {
                Some(exif::Value::Rational(v)) => {
                    assert_eq!((v[0].num, v[0].denom), (2, 5), "{name}")
                }
                other => panic!("{name}: ExposureTime {other:?}"),
            }
        }
    }

    #[test]
    fn a_library_that_cannot_be_read_fails_the_export_when_submitted() {
        // Its database gone, or its whole folder (manifest) unreachable.
        for lost in ["catalog.sqlite", "catalog.json"] {
            let libs = two_catalogs();
            std::fs::remove_file(libs.a.directory.join(lost)).unwrap();
            let path = libs.source.to_string_lossy().into_owned();
            let (_tmp, queue) = test_queue();
            let error = queue_pinned(
                &queue,
                vec![request(&[path], Some(libs.a.directory.as_path()))],
            )
            .expect_err("not queued with a sidecar's or no metadata");
            assert!(error.contains("cannot be read"), "{lost}: {error}");
            let left = on_queue(&queue, |q| {
                Ok(q.jobs()?.len() + q.recover()?.len() + q.jobs()?.len())
            });
            assert_eq!(left, Ok(0), "nothing queued, nothing staged left");
        }
    }

    #[test]
    fn an_export_always_names_its_library_and_one_from_none_stays_so() {
        let libs = two_catalogs();
        let path = libs.source.to_string_lossy().into_owned();
        let mut unnamed = serde_json::to_value(request(std::slice::from_ref(&path), None)).unwrap();
        unnamed.as_object_mut().unwrap().remove("library");
        assert!(
            serde_json::from_value::<ExportRequest>(unnamed).is_err(),
            "no export of unstated origin"
        );
        // Exported with no library open: the photo is not A's, even though
        // A holds it (and would be opened later).
        std::fs::write(
            libs.source.with_file_name("A.jpg.rrdata"),
            serde_json::to_vec(&recipe(7.0, 1, &[])).unwrap(),
        )
        .unwrap();
        let run = queued(request(&[path], None)).as_run();
        assert_eq!(
            run[0].adjustments["exposure"],
            json!(7.0),
            "its own sidecar"
        );
        assert_eq!(
            (run[0].metadata.clone(), run[0].owner.clone()),
            (None, None)
        );
    }

    #[test]
    fn equal_photos_read_independently_digest_alike() {
        let libs = two_catalogs();
        let asset = libs.a.asset_at(&libs.source).unwrap().unwrap();
        let mut state = recipe(1.0, 4, &[]);
        state["exif"] = (0..40)
            .map(|i| (format!("Tag{i}"), json!(format!("value {i}"))))
            .collect::<serde_json::Map<_, _>>()
            .into();
        libs.a.save_editor_state(&asset.id, &state).unwrap();
        std::fs::write(libs.source.with_file_name("A.jpg.rrdata"), b"{}").unwrap();
        let path = libs.source.to_string_lossy().into_owned();
        let digest = || {
            let job = queued(request(
                std::slice::from_ref(&path),
                Some(libs.a.directory.as_path()),
            ));
            job.request.pinned.unwrap().digest
        };
        let first = digest();
        assert!((0..8).all(|_| digest() == first));
    }

    #[test]
    fn a_queued_photo_keeps_its_recipe_until_it_is_exported() {
        let libs = two_catalogs();
        let path = libs.source.to_string_lossy().into_owned();
        let mut ai = recipe(1.0, 4, &[]);
        ai["adjustments"]["aiDenoise"] = json!(60);
        let asset = libs.a.asset_at(&libs.source).unwrap().unwrap();
        libs.a.save_editor_state(&asset.id, &ai).unwrap();
        let job = queued(request(
            std::slice::from_ref(&path),
            Some(libs.a.directory.as_path()),
        ));
        let pinned = job.request.pinned.clone().expect("pinned when queued");
        let models = pinned
            .sensor_denoise_models
            .expect("models determined at submission");
        assert_eq!(models.len(), 1, "loaded before the job runs");
        assert_eq!(
            models,
            crate::export_processing::denoise_models([(&ai["adjustments"], &path)])
        );
        assert!(
            !serde_json::to_string(&job.request)
                .unwrap()
                .contains("exposure"),
            "the recipes are kept with the photos, not in the job's request"
        );
        on_queue(&job.queue, |q| q.item_done(&job.job, 0)).unwrap();
        assert!(
            (job.photos().read)(0).is_err(),
            "an exported photo is not again"
        );
    }

    /// G74/MEMUNL2: a run loads at its start the models of the photos it
    /// still exports, not those of the whole batch queued (a resumed or
    /// partly done export), and reads no photo when it exports all of them.
    #[test]
    fn a_run_loads_the_models_of_the_photos_it_still_exports() {
        // Photo 0 needs model 1, photo 1 the Fast network, photo 2 both.
        let needs = |i: usize| -> BTreeSet<usize> {
            match i {
                0 => [1].into(),
                1 => [2].into(),
                _ => [1, 2].into(),
            }
        };
        let queued: BTreeSet<usize> = [1, 2].into();
        let pending = |photos: &[usize]| photos.iter().copied().collect::<HashSet<usize>>();
        // Only photo 0 is left: model 1 alone, though the batch needed 2 too.
        assert_eq!(
            start_denoise_models(Some(&queued), &pending(&[0]), 3, || false, needs),
            [1].into()
        );
        // Photos without AI Denoise: no model at all.
        assert_eq!(
            start_denoise_models(Some(&queued), &HashSet::new(), 3, || false, needs),
            BTreeSet::new()
        );
        // All photos left: the stored set, no photo read.
        assert_eq!(
            start_denoise_models(
                Some(&queued),
                &pending(&[0, 1, 2]),
                3,
                || true,
                |_| panic!("no photo is read")
            ),
            queued
        );
        // A request without a stored set (older one): derived the same way.
        assert_eq!(
            start_denoise_models(None, &pending(&[1]), 3, || false, needs),
            [2].into()
        );
    }

    /// G74/MEMUNL2 review r2: a run whose jobs were all stopped before its
    /// export task started ends with the event that sets the Export dialog
    /// back to idle; one with a job going on does not.
    #[test]
    fn a_run_stopped_before_it_started_ends_for_the_dialog() {
        assert_eq!(stopped_run_event([false]), Some("export-paused"));
        assert_eq!(stopped_run_event([false, false]), Some("export-paused"));
        assert_eq!(stopped_run_event([false, true]), None);
        assert_eq!(stopped_run_event([true]), None);
        assert_eq!(stopped_run_event([]), None);
    }

    /// G74/MEMUNL2 review r1: the photos' reading at a run's start (a slow
    /// drive) stops when every job was paused or cancelled meanwhile.
    #[test]
    fn reading_the_photos_at_a_runs_start_stops_when_every_job_was_stopped() {
        let read = std::cell::Cell::new(0);
        let stop = std::cell::Cell::new(false);
        let pending: HashSet<usize> = (0..50).collect();
        let models = start_denoise_models(
            None,
            &pending,
            100,
            || stop.get(),
            |i| {
                read.set(read.get() + 1);
                if read.get() == 3 {
                    stop.set(true); // Cancel arrives during the third photo.
                }
                [i % 2].into()
            },
        );
        assert_eq!(read.get(), 3, "no further photo is read");
        assert!(models.is_empty(), "nothing is loaded for a stopped run");
    }

    #[test]
    fn a_queued_recipe_from_before_sensor_probing_keeps_its_snapshot() {
        let libs = two_catalogs();
        let path = libs.source.to_string_lossy().into_owned();
        let job = queued(request(&[path], Some(libs.a.directory.as_path())));
        let mut stored = serde_json::to_value(&job.request).unwrap();
        let pinned = stored["pinned"].as_object_mut().unwrap();
        pinned.remove("sensorDenoiseModels");
        pinned.insert("denoiseModels".into(), json!([1]));
        let old = runnable(&stored).unwrap().pinned.unwrap();
        assert_eq!(old.digest, job.request.pinned.unwrap().digest);
        assert_eq!(
            old.sensor_denoise_models, None,
            "the old model list must be recomputed"
        );
    }

    #[test]
    fn a_job_an_older_version_queued_is_not_run_but_asked_to_be_exported_again() {
        let libs = two_catalogs();
        let path = libs.source.to_string_lossy().into_owned();
        let job = queued(request(&[path], Some(libs.a.directory.as_path())));
        let mut stored = serde_json::to_value(&job.request).unwrap();
        assert!(runnable(&stored).is_ok());
        // As an older build stored it: no snapshot, no library.
        let old = stored.as_object_mut().unwrap();
        old.remove("pinned");
        old.remove("library");
        let error = runnable(&stored).unwrap_err();
        assert!(
            error.contains("older version") && error.contains("export it again"),
            "{error}"
        );
        stored["pinned"] = Value::Null;
        assert!(runnable(&stored).is_err());
    }

    #[test]
    fn a_large_batch_is_pinned_a_chunk_at_a_time_into_all_its_recipes() {
        let libs = two_catalogs();
        let photos = libs.source.with_file_name("many");
        std::fs::create_dir_all(&photos).unwrap();
        let paths: Vec<String> = (0..PIN_CHUNK * 2 + 5)
            .map(|i| {
                let path = photos.join(format!("{i}.jpg"));
                std::fs::write(&path, b"jpeg").unwrap();
                std::fs::write(
                    photos.join(format!("{i}.jpg.rrdata")),
                    serde_json::to_vec(&recipe(i as f64, 0, &[])).unwrap(),
                )
                .unwrap();
                path.to_string_lossy().into_owned()
            })
            .collect();
        let (_tmp, queue) = test_queue();
        let web = request(&paths, None);
        let mut print = web.clone();
        print.output_format = "tiff".into();
        let ids = queue_pinned(&queue, vec![web, print]).unwrap();
        let requests: Vec<ExportRequest> = ids
            .iter()
            .map(|id| {
                serde_json::from_value(on_queue(&queue, |q| q.job(id)).unwrap().request).unwrap()
            })
            .collect();
        assert_eq!(requests[0].pinned, requests[1].pinned, "pinned once");
        for (id, request) in ids.iter().zip(&requests) {
            let read = Arc::clone(&queue);
            let photos = queued_photos(request, vec![id.clone()], move |job, i| {
                on_queue(&read, |q| q.item_snapshot(job, i)).unwrap()
            });
            for (i, _) in paths.iter().enumerate() {
                assert_eq!(
                    (photos.read)(i).unwrap().adjustments["exposure"],
                    json!(i as f64)
                );
            }
        }
    }

    #[test]
    #[ignore = "requires a GPU; run explicitly on native QA hosts"]
    fn queued_master_and_copy_recipe_renders_match_single_exports() {
        use rawtonic_engine::{
            output_color_space::OutputColorSpace, recipe_versions::RecipeVersions,
        };
        use rawtonic_export::export_processing::{
            RenderEnv, TiffBitDepth, encode_image_to_bytes, prepare_export_render,
            prepare_export_source, render_prepared_export,
        };
        use rawtonic_gpu::gpu_processing::{GpuContext, GpuProcessorSlot, RenderOutputPrecision};
        let libs = two_catalogs();
        let source = libs.source.to_string_lossy().into_owned();
        let copy = format!("{source}?vc=9b8208");
        std::fs::write(
            libs.source.with_file_name("A.jpg.9b8208.rrdata"),
            serde_json::to_vec(&recipe(-1.0, 5, &[])).unwrap(),
        )
        .unwrap();
        let pixels = image::DynamicImage::ImageRgb8(image::RgbImage::from_fn(64, 48, |x, y| {
            image::Rgb([40 + x as u8, 60 + y as u8, 80])
        }));
        let context = GpuContext::headless().expect("native QA requires a GPU");
        let processor = GpuProcessorSlot::new(None);
        let cache = std::sync::Mutex::new(None);
        let env = RenderEnv {
            context: &context,
            processor: &processor,
            image_cache: &cache,
            tonemapper_override: &|_| None,
            load_lut: &|_| None,
            render_inputs: None,
        };
        let export = |photo: &crate::export_processing::PinnedPhoto| {
            let adjustments = &photo.adjustments;
            let prepared_source = prepare_export_source(
                &source,
                std::sync::Arc::new(pixels.clone()),
                None,
                adjustments,
            )
            .unwrap();
            let prepared = prepare_export_render(
                &source,
                prepared_source,
                adjustments,
                &RecipeVersions::of(adjustments, false),
                &env,
                false,
            )
            .unwrap();
            let rendered = render_prepared_export(
                &prepared,
                &env,
                "exq",
                RenderOutputPrecision::EightBit,
                OutputColorSpace::Srgb,
            )
            .unwrap();
            encode_image_to_bytes(
                &rendered,
                "png",
                100,
                TiffBitDepth::Eight,
                OutputColorSpace::Srgb,
                None,
            )
            .unwrap()
        };
        for open in [&source, &copy] {
            let capture = |paths: &[String]| {
                let mut req = request(paths, Some(libs.a.directory.as_path()));
                req.current_edit_path = Some(open.clone());
                req.current_edit_adjustments = Some(json!({"exposure": 0.5}));
                queued(req).as_run()
            };
            let batch = capture(&[source.clone(), copy.clone()]);
            let master = capture(std::slice::from_ref(&source));
            let single_copy = capture(std::slice::from_ref(&copy));
            let outputs: Vec<_> = batch.iter().map(export).collect();
            assert_ne!(
                outputs[0], outputs[1],
                "different recipes must change pixels"
            );
            assert_eq!(outputs[0], export(&master[0]));
            assert_eq!(outputs[1], export(&single_copy[0]));
        }
    }

    #[test]
    fn a_virtual_copy_exports_its_own_recipe_rating_label_and_keywords() {
        let libs = two_catalogs();
        let source = libs.source.to_string_lossy().into_owned();
        let copy = format!("{source}?vc=9b8208");
        std::fs::write(
            libs.source.with_file_name("A.jpg.9b8208.rrdata"),
            serde_json::to_vec(&recipe(-1.0, 5, &["color:green", "user:print", "boat"])).unwrap(),
        )
        .unwrap();
        let run = queued(request(&[source, copy], Some(libs.a.directory.as_path()))).as_run();
        let (photo, copy) = (&run[0], &run[1]);
        assert_eq!(photo.adjustments["exposure"], json!(1.0));
        assert_eq!(copy.adjustments["exposure"], json!(-1.0));
        let photo = photo.metadata.as_ref().unwrap();
        let copy = copy.metadata.as_ref().unwrap();
        assert_eq!((photo.rating, photo.label.as_str()), (4, "Red"));
        assert_eq!(
            (copy.rating, copy.label.as_str(), copy.keywords.clone()),
            (5, "Green", vec!["print".to_string(), "boat".into()])
        );
        // And that is what the copy's file carries.
        let embedded = rawtonic_export::exif_processing::export_metadata_with(
            &libs.source.to_string_lossy(),
            "tiff",
            rawtonic_engine::output_color_space::OutputColorSpace::default(),
            true,
            false,
            false,
            8,
            8,
            false,
            &|| None,
            &|| Some(copy.clone()),
        );
        let xmp = embedded.and_then(|m| m.xmp).unwrap_or_default();
        assert!(xmp.contains("Green") && xmp.contains("print"), "{xmp}");
    }

    #[test]
    fn a_photo_gone_before_its_export_runs_fails_alone() {
        let libs = two_catalogs();
        let gone = libs.source.with_file_name("Gone.jpg");
        let paths = [
            gone.to_string_lossy().into_owned(),
            libs.source.to_string_lossy().into_owned(),
        ];
        let job = queued(request(&paths, Some(libs.a.directory.as_path())));
        assert_eq!(job.as_run().len(), 2, "the job keeps both photos");
        let error = crate::export_processing::missing_source(&gone).expect("gone");
        assert!(
            error.contains("Gone.jpg") && error.contains("cannot be found"),
            "{error}"
        );
        assert_eq!(crate::export_processing::missing_source(&libs.source), None);
    }

    #[test]
    fn output_notification_excludes_earlier_and_failed_items() {
        let item = |index, state, output: Option<&str>| Item {
            index,
            path: format!("{index}.raw"),
            state,
            output: output.map(PathBuf::from),
            error: None,
            attempts: 1,
            outcome: None,
            size_limit_misses: Vec::new(),
            started_ms: None,
            finished_ms: None,
        };
        let items = vec![
            item(0, ItemState::Done, Some("old.jpg")),
            item(1, ItemState::Done, Some("new.jpg")),
            item(2, ItemState::Failed, Some("failed.jpg")),
        ];
        assert_eq!(
            new_outputs(items, &HashSet::from([1, 2])),
            vec![PathBuf::from("new.jpg")]
        );
    }

    #[test]
    fn only_running_jobs_are_acted_on_and_know_whether_they_run_alone() {
        let current = running(&["a"]);
        assert_eq!(with_running(&current, "b", |_, alone| alone), None);
        assert_eq!(with_running(&current, "a", |_, alone| alone), Some(true));
        let group = running(&["a", "b"]);
        assert_eq!(with_running(&group, "b", |_, alone| alone), Some(false));
        current.lock().unwrap().clear();
        assert_eq!(with_running(&current, "a", |_, alone| alone), None);
    }

    #[test]
    fn the_runner_cannot_switch_jobs_while_a_cancel_acts() {
        let current = running(&["a"]);
        let order = Arc::new(Mutex::new(Vec::new()));
        let (acting, started) = mpsc::channel();
        let canceller = {
            let (current, order) = (Arc::clone(&current), Arc::clone(&order));
            thread::spawn(move || {
                with_running(&current, "a", |_, _| {
                    acting.send(()).unwrap();
                    thread::sleep(Duration::from_millis(100));
                    order.lock().unwrap().push("cancel a");
                })
            })
        };
        started.recv().unwrap();
        // The runner finishing job a and starting job b.
        *current.lock().unwrap() = running(&["b"]).lock().unwrap().drain(..).collect();
        order.lock().unwrap().push("switch to b");
        assert!(canceller.join().unwrap().is_some());
        assert_eq!(*order.lock().unwrap(), ["cancel a", "switch to b"]);
    }

    #[test]
    fn only_exports_of_the_same_photos_and_edits_share_a_develop() {
        let web = json!({"paths": ["/a.NEF", "/b.NEF"], "outputFormat": "jpg",
            "currentEditPath": "/a.NEF", "currentEditAdjustments": {"exposure": 1}});
        let mut print = web.clone();
        print["outputFormat"] = json!("tiff");
        assert!(same_photos(&web, &print));
        let mut fewer = print.clone();
        fewer["paths"] = json!(["/a.NEF"]);
        assert!(!same_photos(&web, &fewer));
        let mut edited = print.clone();
        edited["currentEditAdjustments"] = json!({"exposure": 2});
        assert!(
            !same_photos(&web, &edited),
            "the open photo's unsaved edit differs"
        );
    }

    #[test]
    fn a_job_stopped_on_its_own_settles_once_its_photos_in_progress_are_done() {
        let (paused, cancelled, run) = (
            AtomicBool::new(false),
            AtomicBool::new(false),
            RunCount::default(),
        );
        assert!(run.admit(&paused, &cancelled));
        assert_eq!(settle_now(&paused, &cancelled, &run), None, "it goes on");
        paused.store(true, Ordering::SeqCst);
        assert_eq!(
            settle_now(&paused, &cancelled, &run),
            None,
            "a photo in progress"
        );
        run.release();
        assert_eq!(settle_now(&paused, &cancelled, &run), Some(RunEnd::Paused));
        assert_eq!(settle_now(&paused, &cancelled, &run), None, "settled once");
        let run = RunCount::default();
        cancelled.store(true, Ordering::SeqCst);
        assert_eq!(
            settle_now(&paused, &cancelled, &run),
            Some(RunEnd::Cancelled),
            "cancel wins"
        );
    }

    #[test]
    fn a_job_settles_not_between_a_photos_admission_and_its_start() {
        let (paused, cancelled, run) = (
            AtomicBool::new(false),
            AtomicBool::new(false),
            RunCount::default(),
        );
        // A worker is admitted, then held up before its photo begins; the
        // job is paused meanwhile.
        assert!(run.admit(&paused, &cancelled));
        paused.store(true, Ordering::SeqCst);
        assert_eq!(
            settle_now(&paused, &cancelled, &run),
            None,
            "the admitted photo is still to come"
        );
        run.release();
        assert_eq!(settle_now(&paused, &cancelled, &run), Some(RunEnd::Paused));
        assert!(
            !run.admit(&paused, &cancelled),
            "a settled job admits no photo"
        );
    }

    /// Moving a session is refused while a job of it waits, runs or is
    /// paused (it would find its photographs gone), not for its finished
    /// jobs or for other folders' jobs.
    #[test]
    fn unfinished_jobs_of_a_session_hold_its_move() {
        let (_tmp, queue) = test_queue();
        let session = Path::new("/jobs/S7");
        let photo = vec!["/jobs/S7/Capture/A.RAF?vc=2".to_string()];
        let other = vec!["/jobs/S8/Capture/B.RAF".to_string()];
        let add = |paths: &[String], library: Option<&Path>| {
            let request = serde_json::to_value(request(paths, library)).unwrap();
            on_queue(&queue, |q| q.enqueue("job", &request, paths)).unwrap()
        };
        add(&other, Some(Path::new("/jobs/S8")));
        assert!(!unfinished_job_in(&queue, session));
        assert!(!unfinished_job_in(&queue, Path::new("/jobs/S")));

        let waiting = add(&photo, None);
        assert!(unfinished_job_in(&queue, session));
        on_queue(&queue, |q| q.pause(&waiting)).unwrap();
        assert!(unfinished_job_in(&queue, session), "paused");
        on_queue(&queue, |q| q.cancel(&waiting)).unwrap();
        assert!(!unfinished_job_in(&queue, session), "cancelled");

        // Submitted from the session, or writing into it, counts too.
        add(&other, Some(session));
        assert!(unfinished_job_in(&queue, session));
        let mut into = serde_json::to_value(request(&other, None)).unwrap();
        into["outputFolderOrFile"] = json!("/jobs/S7/Output");
        assert!(request_uses(&into, session));
    }
}
