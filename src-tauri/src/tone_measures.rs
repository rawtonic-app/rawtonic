//! The tone proxy measures (`rawtonic_gpu::tone_proxy`: Whites/Blacks
//! anchors, the Highlights/Shadows guard step) of several photographs, so
//! the first frame after a step does not measure them (70 to 95 ms on an
//! M5 Pro, once for the stored preview and once for the decode; notes:
//! benchmark-results/switch1-2026-12-22/REPORT.md):
//!
//! - [`ToneMeasures`] keeps what was measured, a few numbers per recipe
//!   state. A frame takes them only for the same file, decoder settings,
//!   preparation, pixels and recipe state; everything else measures.
//! - They are also written beside the photograph's previews in `.cache`
//!   (one small file each, rebuildable), so a jump to a photograph edited in
//!   an earlier session does not measure either. Another build of the app
//!   or another GPU never takes them ([`maker`]).
//! - A worker measures the filmstrip neighbours ahead ([`ask`]), once their
//!   decode is in memory and while the app is quiet, by the same functions
//!   and from the same base as their first frame.
//! - The worker also finishes the measurement a step away ended
//!   ([`finish_later`]), from its small copies: a large photograph's decode
//!   is gone by then, and coming back would measure again.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, Weak};
use std::time::Duration;

use image::DynamicImage;
use rawtonic_engine::image_processing::ToneProxyMeasures;
use rawtonic_gpu::gpu_processing::GpuContext;
use serde::{Deserialize, Serialize};
use tauri::Manager;

use crate::app_state::AppState;
use crate::file_management::parse_virtual_path;
use crate::preview_proxy::{self, ProxyKey};
use crate::state::develop::DevelopSession;
use crate::state::lock::lock_recover;
use crate::state::source::LoadedImage;

/// Photographs kept (the least recently used goes first).
const PHOTOS: usize = 64;
/// Recipe states kept per photograph.
const STATES: usize = 8;
/// Measures kept in a photograph's file: its virtual copies, another GPU's.
const STORED: usize = 24;

/// Which pixels a photograph's measures belong to: its RAW (a virtual copy
/// shares it), the file's stamp with the decoder settings and variant, the
/// AI Denoise it was developed with, and what measured it ([`maker`]).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PhotoIdentity {
    source: String,
    made: ProxyKey,
    ai_denoise: Option<String>,
    maker: String,
}

/// The image measured: its preparation (geometry, lens, retouching) and a
/// sample of its pixels ([`pixel_sample`]).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct MeasuredImage {
    pub preparation_key: u64,
    pub pixels: u64,
    /// Made from the full decode, not from a stored preview.
    pub of_decode: bool,
    /// The size its preview base was asked for (0: the plain source), None
    /// for another image than a photograph's first frame measures (the whole
    /// photograph transformed at full resolution).
    pub base_dim: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Entry {
    image: MeasuredImage,
    /// `rawtonic_gpu::tone_proxy::measures_key`.
    state: u64,
    measures: ToneProxyMeasures,
}

/// The measures of recently shown photographs, the latest used first.
#[derive(Default)]
pub(crate) struct ToneMeasures {
    photos: Vec<(PhotoIdentity, Vec<Entry>)>,
    /// The identity of the source identified last: its file is read once.
    identified: Option<(Weak<DynamicImage>, PhotoIdentity)>,
}

impl ToneMeasures {
    fn find(
        &mut self,
        photo: &PhotoIdentity,
        is: impl Fn(&Entry) -> bool,
    ) -> Option<ToneProxyMeasures> {
        let at = self.photos.iter().position(|(kept, _)| kept == photo)?;
        let entries = &mut self.photos[at].1;
        let found = entries.iter().position(is)?;
        entries[..=found].rotate_right(1);
        let measures = entries[0].measures;
        self.photos[..=at].rotate_right(1);
        Some(measures)
    }

    /// The measures of `state` measured on `image` itself.
    pub fn exact(
        &mut self,
        photo: &PhotoIdentity,
        image: &MeasuredImage,
        state: u64,
    ) -> Option<ToneProxyMeasures> {
        self.find(photo, |e| e.state == state && e.image == *image)
    }

    /// For a frame of a stored preview shown until the decode is in: the
    /// measures of the same preparation, base size and recipe state on the
    /// decode it stands in for, which the decode's frame takes next. The
    /// preview's own would differ a little and change with that frame.
    pub fn of_decode(
        &mut self,
        photo: &PhotoIdentity,
        (preparation_key, base_dim): (u64, u32),
        state: u64,
    ) -> Option<ToneProxyMeasures> {
        self.find(photo, |e| {
            e.state == state
                && e.image.of_decode
                && e.image.preparation_key == preparation_key
                && e.image.base_dim == Some(base_dim)
        })
    }

    pub fn remember(
        &mut self,
        photo: &PhotoIdentity,
        image: MeasuredImage,
        state: u64,
        measures: ToneProxyMeasures,
    ) {
        let mut entries = match self.photos.iter().position(|(kept, _)| kept == photo) {
            Some(at) => self.photos.remove(at).1,
            None => Vec::new(),
        };
        entries.retain(|e| e.state != state || e.image != image);
        entries.insert(
            0,
            Entry {
                image,
                state,
                measures,
            },
        );
        entries.truncate(STATES);
        self.photos.insert(0, (photo.clone(), entries));
        self.photos.truncate(PHOTOS);
    }
}

/// This build of the app and the GPU it renders with. A changed shader,
/// search or hash makes other measures without any version to tell: the
/// app's file stands for all of them. None when it cannot be read.
pub(crate) fn maker(context: &GpuContext) -> Option<String> {
    static BUILD: OnceLock<Option<String>> = OnceLock::new();
    let build = BUILD
        .get_or_init(|| {
            let meta = std::fs::metadata(std::env::current_exe().ok()?).ok()?;
            let made = meta.modified().ok()?;
            let made = made.duration_since(std::time::UNIX_EPOCH).ok()?;
            Some(format!(
                "{} {} {}",
                env!("CARGO_PKG_VERSION"),
                meta.len(),
                made.as_nanos()
            ))
        })
        .as_ref()?;
    let gpu = context.device.adapter_info();
    Some(format!(
        "{build} {} {:?} {}",
        gpu.name, gpu.backend, gpu.driver_info
    ))
}

/// One measurement in a photograph's file. Floats as their bits: a frame
/// must get exactly what was measured.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Stored {
    maker: String,
    made: ProxyKey,
    ai_denoise: Option<String>,
    image: MeasuredImage,
    state: u64,
    anchors: Option<(u64, u64)>,
    guard_step: Option<u32>,
}

impl Stored {
    fn of(photo: &PhotoIdentity, entry: &Entry) -> Self {
        Self {
            maker: photo.maker.clone(),
            made: photo.made.clone(),
            ai_denoise: photo.ai_denoise.clone(),
            image: entry.image,
            state: entry.state,
            anchors: entry
                .measures
                .anchors
                .map(|(h, t)| (h.to_bits(), t.to_bits())),
            guard_step: entry.measures.guard_step.map(f32::to_bits),
        }
    }

    fn is_of(&self, photo: &PhotoIdentity) -> bool {
        self.maker == photo.maker && self.made == photo.made && self.ai_denoise == photo.ai_denoise
    }

    fn entry(&self) -> Entry {
        Entry {
            image: self.image,
            state: self.state,
            measures: ToneProxyMeasures {
                anchors: self
                    .anchors
                    .map(|(h, t)| (f64::from_bits(h), f64::from_bits(t))),
                guard_step: self.guard_step.map(f32::from_bits),
            },
        }
    }
}

/// What the file at `path` keeps; nothing when it is missing, damaged or
/// only in the cloud (never downloaded: measuring is quicker).
fn read(path: &Path) -> Vec<Stored> {
    if crate::file_management::is_cloud_placeholder(path) {
        return Vec::new();
    }
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Puts `entry` of `photo` first in the file at `path`.
fn write(path: &Path, photo: &PhotoIdentity, entry: &Entry) -> anyhow::Result<()> {
    static WRITING: Mutex<()> = Mutex::new(());
    let _one_at_a_time = lock_recover(&WRITING);
    let new = Stored::of(photo, entry);
    let mut kept = read(path);
    if kept.contains(&new) {
        return Ok(());
    }
    kept.retain(|old| !(old.is_of(photo) && old.image == new.image && old.state == new.state));
    kept.insert(0, new);
    kept.truncate(STORED);
    rawtonic_fs::atomic_write(path, serde_json::to_vec(&kept)?)
}

/// Loads what the file of `photo` keeps of it, unless it is in memory.
fn load(develop: &DevelopSession, photo: &PhotoIdentity) {
    let known = |kept: &ToneMeasures| kept.photos.iter().any(|(of, _)| of == photo);
    if known(&lock_recover(&develop.tone_measures)) {
        return;
    }
    let Some(path) = preview_proxy::tone_measures_path(Path::new(&photo.source)) else {
        return;
    };
    let entries: Vec<Entry> = read(&path)
        .iter()
        .filter(|stored| stored.is_of(photo))
        .take(STATES)
        .map(Stored::entry)
        .collect();
    let mut kept = lock_recover(&develop.tone_measures);
    if !entries.is_empty() && !known(&kept) {
        kept.photos.insert(0, (photo.clone(), entries));
        kept.photos.truncate(PHOTOS);
    }
}

/// Keeps `measures` for the photograph's next opening, in memory and, off
/// this thread, in its file.
pub(crate) fn remember(
    develop: &DevelopSession,
    photo: PhotoIdentity,
    image: MeasuredImage,
    state: u64,
    measures: ToneProxyMeasures,
) {
    lock_recover(&develop.tone_measures).remember(&photo, image, state, measures);
    let Some(path) = preview_proxy::tone_measures_path(Path::new(&photo.source)) else {
        return;
    };
    let entry = Entry {
        image,
        state,
        measures,
    };
    tauri::async_runtime::spawn_blocking(move || {
        // Only beside previews: a session gone meanwhile is not made anew.
        if path.parent().is_some_and(Path::is_dir)
            && let Err(e) = write(&path, &photo, &entry)
        {
            log::debug!("Tone measures not written: {e}");
        }
    });
}

/// Up to 4096 pixels spread over `image` and its size, hashed: the same
/// decode prepared the same way gives the same, a file replaced within its
/// stamp's resolution or a decode by another backend does not.
pub(crate) fn pixel_sample(image: &DynamicImage) -> u64 {
    use std::hash::{Hash, Hasher};
    const SAMPLES: usize = 4096;
    let bytes = image.as_bytes();
    let pixel = usize::from(image.color().bytes_per_pixel());
    let count = bytes.len() / pixel;
    let taken = count.min(SAMPLES);
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (image.width(), image.height(), pixel).hash(&mut hasher);
    for i in 0..taken {
        let at = i * count / taken * pixel;
        bytes[at..at + pixel].hash(&mut hasher);
    }
    hasher.finish()
}

/// Whose measures a frame of `loaded` may take and leaves behind. None
/// where that cannot be told: a decode's draft, a file that cannot be read,
/// a decode made under other settings.
pub(crate) fn identity(
    develop: &DevelopSession,
    settings: &crate::app_settings::AppSettings,
    loaded: &LoadedImage,
    maker: &dyn Fn() -> Option<String>,
) -> Option<PhotoIdentity> {
    let source = Arc::downgrade(&loaded.image);
    let (path, _) = parse_virtual_path(&loaded.path);
    let name = path.to_string_lossy();
    if let Some((of, photo)) = &lock_recover(&develop.tone_measures).identified
        && of.ptr_eq(&source)
        && photo.source == name
    {
        return Some(photo.clone());
    }
    let variant = loaded.decode.or(loaded.preview_decode)?;
    if loaded
        .decoder
        .as_ref()
        .is_some_and(|made| *made != crate::image_loader::decode_preferences(settings))
    {
        return None;
    }
    let photo = PhotoIdentity {
        source: name.to_string(),
        made: preview_proxy::current_key(&path, settings, variant)?,
        ai_denoise: loaded.ai_denoise.map(|ai| format!("{ai:?}")),
        maker: maker()?,
    };
    load(develop, &photo);
    lock_recover(&develop.tone_measures).identified = Some((source, photo.clone()));
    Some(photo)
}

/// How many measurements of photographs left are kept to be finished: the
/// copies of one take up to 25 MB.
const LEFT: usize = 2;

/// The measurement of a photograph's settled frame that ended early: a step
/// away, or a newer frame of the same photograph.
pub(crate) struct LeftMeasure {
    /// The photograph's path (a virtual copy's own).
    pub path: String,
    /// When its frame asked for it ([`next_order`]).
    pub order: u64,
    pub photo: PhotoIdentity,
    pub image: MeasuredImage,
    /// `rawtonic_gpu::tone_proxy::measures_key` of `adjustments`.
    pub state: u64,
    pub images: rawtonic_gpu::tone_proxy::ProxyImages,
    pub adjustments: rawtonic_engine::image_processing::PreparedAdjustments,
}

/// The place of a settled frame's measurement among all of them, over the
/// photographs' loads and the states of each: a later one is higher. An ended
/// measurement reports from its own thread, so not always in this order.
pub(crate) fn next_order() -> u64 {
    static ORDER: AtomicU64 = AtomicU64::new(1);
    ORDER.fetch_add(1, Ordering::Relaxed)
}

/// How many photographs' newest measurement is remembered to refuse an older
/// one that reports late.
const MEASURED: usize = 8;

/// What the worker still measures ahead.
#[derive(Default)]
struct Wanted {
    paths: Vec<String>,
    /// Left photographs' measurements, the latest left first.
    left: Vec<LeftMeasure>,
    /// Photographs' newest measurement done or being finished: path, order.
    measured: Vec<(String, u64)>,
    /// Raised by each request and each decode that comes in.
    changes: u64,
}

impl Wanted {
    /// Keeps `left` to be finished: a photograph's latest only, the latest
    /// [`LEFT`] photographs.
    /// [`LEFT`] photographs, in whatever order they report. Also puts back
    /// one the editor interrupted.
    fn leave(&mut self, left: LeftMeasure) {
        let kept = self.left.iter().map(|kept| (&kept.path, kept.order));
        let measured = self.measured.iter().map(|(path, order)| (path, *order));
        if kept
            .chain(measured)
            .any(|(path, order)| *path == left.path && order > left.order)
        {
            return;
        }
        self.left.retain(|kept| kept.path != left.path);
        self.left.push(left);
        self.left.sort_by_key(|kept| std::cmp::Reverse(kept.order));
        self.left.truncate(LEFT);
    }

    /// The measurement `order` of the photograph at `path` is done or being
    /// finished: none before it is wanted any more.
    fn measured(&mut self, path: &str, order: u64) {
        self.left
            .retain(|kept| kept.path != path || kept.order > order);
        let before = self.measured.iter().position(|(of, _)| of == path);
        let before = before.map_or(0, |at| self.measured.remove(at).1);
        self.measured.insert(0, (path.into(), order.max(before)));
        self.measured.truncate(MEASURED);
    }

    /// The next measurement to finish while `open` is the open photograph,
    /// whose own frames measure it: what it left is dropped.
    fn next_left(&mut self, open: &str) -> Option<LeftMeasure> {
        self.left.retain(|kept| kept.path != open);
        let next = (!self.left.is_empty()).then(|| self.left.remove(0))?;
        self.measured(&next.path, next.order);
        Some(next)
    }
}

static WANTED: (Mutex<Wanted>, Condvar) = (
    Mutex::new(Wanted {
        paths: Vec::new(),
        left: Vec::new(),
        measured: Vec::new(),
        changes: 0,
    }),
    Condvar::new(),
);

/// How long the worker waits before it looks again whether the app is quiet.
const LOOK_AGAIN: Duration = Duration::from_millis(25);

/// Measures `paths` (the photographs likeliest opened next) ahead, instead
/// of those asked for before.
pub(crate) fn ask(app: &tauri::AppHandle, paths: Vec<String>) {
    if started(app) {
        change(|wanted| wanted.paths = paths);
    }
}

/// Finishes `left` once the app is quiet and unless its photograph is still
/// open then, so the photograph opened again takes its measures.
pub(crate) fn finish_later(app: &tauri::AppHandle, left: LeftMeasure) {
    if started(app) {
        change(|wanted| wanted.leave(left));
    }
}

/// The settled frame's measurement `order` of the photograph at `path` is
/// done: an older one that ended early is not finished any more.
pub(crate) fn settled(path: &str, order: u64) {
    lock_recover(&WANTED.0).measured(path, order);
}

/// Whether the worker runs, started here the first time.
fn started(app: &tauri::AppHandle) -> bool {
    static STARTED: OnceLock<bool> = OnceLock::new();
    *STARTED.get_or_init(|| {
        let app = app.clone();
        std::thread::Builder::new()
            .name("tone-measure-ahead".into())
            .stack_size(rawtonic_runtime::RENDER_STACK_SIZE)
            .spawn(move || run(&app))
            .inspect_err(|e| log::warn!("Tone measures ahead could not start: {e}"))
            .is_ok()
    })
}

/// A decode is kept ahead: one asked for may be measured now.
pub(crate) fn decode_ready() {
    change(|_| {});
}

fn change(work: impl FnOnce(&mut Wanted)) {
    let mut wanted = lock_recover(&WANTED.0);
    work(&mut wanted);
    wanted.changes += 1;
    WANTED.1.notify_all();
}

/// How measuring a photograph ahead ended.
#[derive(Debug, PartialEq)]
enum Ahead {
    /// Measured, measured before, or nothing to measure.
    Done,
    /// Its decode is not in memory yet.
    NotDecoded,
    /// The graphics driver would have to compile a shader for it.
    NotCompiled,
    /// The editor wanted the processor: again when it is quiet.
    Interrupted,
}

/// Whether the photographer's own work leaves the processor alone, as for
/// the step prefetch's decodes.
fn quiet() -> bool {
    crate::multi_view_prefetch::step_prefetch_wait().is_zero()
        && !crate::multi_view_prefetch::busy()
}

fn run(app: &tauri::AppHandle) {
    let (wanted, changed) = &WANTED;
    // The changes seen when nothing was left to do but wait for one.
    let mut idle_at = None;
    loop {
        let (paths, changes) = {
            let mut state = lock_recover(wanted);
            while (state.paths.is_empty() && state.left.is_empty())
                || idle_at == Some(state.changes)
            {
                state = changed.wait(state).unwrap_or_else(|e| e.into_inner());
            }
            (state.paths.clone(), state.changes)
        };
        if !quiet() {
            std::thread::sleep(LOOK_AGAIN);
            continue;
        }
        // Before the photographs ahead: coming back is as likely as a step on,
        // and these need no decode.
        let open = lock_recover(&app.state::<AppState>().source.current_source).clone();
        let left = lock_recover(wanted).next_left(&open);
        if let Some(left) = left {
            if measure_left(app, &left, &quiet) == Ahead::Interrupted {
                lock_recover(wanted).leave(left);
                std::thread::sleep(LOOK_AGAIN);
            }
            continue;
        }
        idle_at = Some(changes);
        for path in paths {
            let still_asked = || lock_recover(wanted).paths.contains(&path);
            match measure_ahead(app, &path, &|| quiet() && still_asked()) {
                Ahead::Done => lock_recover(wanted).paths.retain(|p| *p != path),
                Ahead::NotDecoded | Ahead::NotCompiled => {}
                Ahead::Interrupted => {
                    idle_at = None;
                    std::thread::sleep(LOOK_AGAIN);
                    break;
                }
            }
        }
    }
}

/// Finishes the measurement of a photograph left, while `wanted`.
fn measure_left(app: &tauri::AppHandle, left: &LeftMeasure, wanted: &dyn Fn() -> bool) -> Ahead {
    let gpu = app.state::<crate::state::gpu::GpuState>();
    let Some(context) = gpu.context() else {
        return Ahead::Done;
    };
    let develop = app.state::<DevelopSession>();
    // Opened again meanwhile and measured by its own frames.
    if lock_recover(&develop.tone_measures)
        .exact(&left.photo, &left.image, left.state)
        .is_some()
    {
        return Ahead::Done;
    }
    // Nobody waits for it any more, so never a slow shader compile either;
    // dropped, the photograph opened again measures it.
    if !crate::gpu_processing::tone_measures_need_no_compile(&gpu.processor, &left.adjustments) {
        return Ahead::NotCompiled;
    }
    #[cfg(feature = "performance-profiling")]
    let _stage = crate::performance::PerformanceStage::new("tone_measures_left");
    measure(
        &context,
        &gpu,
        &develop,
        &left.images,
        &left.adjustments,
        (left.photo.clone(), left.image, left.state),
        wanted,
    )
}

/// Measures `images` in the background, while `wanted`, and keeps the
/// result for the photograph, image and recipe state `of`.
fn measure(
    context: &GpuContext,
    gpu: &crate::state::gpu::GpuState,
    develop: &DevelopSession,
    images: &rawtonic_gpu::tone_proxy::ProxyImages,
    adjustments: &rawtonic_engine::image_processing::PreparedAdjustments,
    of: (PhotoIdentity, MeasuredImage, u64),
    wanted: &dyn Fn() -> bool,
) -> Ahead {
    let (photo, image, state) = of;
    match crate::gpu_processing::measure_tone_proxy_while(
        context,
        &gpu.processor,
        images,
        adjustments,
        "tone_measures_ahead",
        wanted,
    ) {
        Ok(measures) => {
            remember(develop, photo, image, state, measures);
            Ahead::Done
        }
        Err(e) if crate::gpu_processing::is_superseded(&e) => Ahead::Interrupted,
        Err(e) => {
            log::warn!("Tone measures ahead for {}: {e}", photo.source);
            Ahead::Done
        }
    }
}

/// Whether the recipe of a photograph nobody opened may be read: only a
/// RAW's (nothing else is decoded ahead), and never when that would download
/// the RAW or its sidecar from the cloud.
fn may_read_ahead(source: &Path, sidecar: &Path) -> bool {
    use crate::file_management::is_cloud_placeholder;
    crate::formats::is_raw_file(source)
        && !is_cloud_placeholder(source)
        && !is_cloud_placeholder(sidecar)
}

/// Whether every file `recipe` names (camera profile, LUT, raster masks) is
/// on this computer: the worker downloads none.
fn resources_are_local(recipe: &mut serde_json::Value, library: Option<&Path>) -> bool {
    let mut local = true;
    rawtonic_metadata::resources::visit(recipe, &mut |name| {
        local &= !rawtonic_engine::camera_profile::resolve(name, library)
            .is_some_and(|file| crate::file_management::is_cloud_placeholder(&file));
    });
    local
}

/// Measures the first frame of `path` ahead, with its stored recipe, while
/// `wanted`.
fn measure_ahead(app: &tauri::AppHandle, path: &str, wanted: &dyn Fn() -> bool) -> Ahead {
    let state = app.state::<AppState>();
    // The open photograph's own frames measure it.
    if *lock_recover(&state.source.current_source) == path {
        return Ahead::Done;
    }
    let gpu = app.state::<crate::state::gpu::GpuState>();
    let Some(context) = gpu.context() else {
        return Ahead::Done;
    };
    let develop = app.state::<DevelopSession>();
    let settings = crate::state::settings::current(app);
    let (source_path, sidecar_path) = parse_virtual_path(path);
    if !may_read_ahead(&source_path, &sidecar_path) {
        return Ahead::Done;
    }
    let source = source_path.to_string_lossy();
    let mut recipe = crate::editor_preview::stored_activation_recipe(path);
    let library = crate::photo_library::library_of_str(path);
    if !resources_are_local(&mut recipe, library.as_deref()) {
        return Ahead::Done;
    }
    // The decodes in memory were made without AI Denoise.
    if rawtonic_engine::image_loader::ai_denoise_amount(&recipe) > 0.0 {
        return Ahead::Done;
    }
    let variant = crate::image_loader::decode_variant(&recipe, &source);
    let key = crate::image_loader::decoded_cache_key(&source, None, variant);
    let Some(made) = preview_proxy::current_key(&source_path, &settings, variant) else {
        return Ahead::Done;
    };
    let cached = lock_recover(&develop.decoded_image_cache)
        .get_measured(&key)
        .map(|(image, _, measures)| (image, measures));
    let Some((image, measures)) =
        cached.or_else(|| crate::proxy_worker::kept_decode(&key, &Some(made.clone())))
    else {
        return Ahead::NotDecoded;
    };
    let Some(maker) = maker(&context) else {
        return Ahead::Done;
    };
    let photo = PhotoIdentity {
        source: source.to_string(),
        made,
        ai_denoise: None,
        maker,
    };
    load(&develop, &photo);
    let loaded = LoadedImage {
        path: path.to_string(),
        image,
        is_raw: crate::formats::is_raw_file(&source_path),
        decode: Some(variant),
        preview_decode: None,
        ai_denoise: None,
        decoder: None,
        measures,
    };
    let Some((base, (preparation_key, base_dim), adjustments)) =
        crate::editor_preview::first_frame_tone_source(
            &state, &develop, &settings, &loaded, &recipe,
        )
    else {
        return Ahead::Done;
    };
    drop(loaded);
    let state_key = rawtonic_gpu::tone_proxy::measures_key(&adjustments);
    let image = MeasuredImage {
        preparation_key,
        pixels: pixel_sample(&base),
        of_decode: true,
        base_dim: Some(base_dim),
    };
    if lock_recover(&develop.tone_measures)
        .exact(&photo, &image, state_key)
        .is_some()
    {
        return Ahead::Done;
    }
    if !wanted() {
        return Ahead::Interrupted;
    }
    // Never a slow shader compile for a photograph nobody opened: its own
    // first frame waits for the same one and measures then.
    if !crate::gpu_processing::tone_measures_need_no_compile(&gpu.processor, &adjustments) {
        return Ahead::NotCompiled;
    }
    #[cfg(feature = "performance-profiling")]
    let _stage = crate::performance::PerformanceStage::new("tone_measures_ahead");
    let images = rawtonic_gpu::tone_proxy::ProxyImages::of(
        &base,
        rawtonic_gpu::tone_proxy::needs_guard(&adjustments.uniforms),
    );
    drop(base);
    measure(
        &context,
        &gpu,
        &develop,
        &images,
        &adjustments,
        (photo, image, state_key),
        wanted,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const MEASURED: ToneProxyMeasures = ToneProxyMeasures {
        anchors: Some((90.0, 1.0)),
        guard_step: Some(0.5),
    };

    fn photo(source: &str) -> PhotoIdentity {
        PhotoIdentity {
            source: source.into(),
            made: ProxyKey {
                file_size: 10,
                modified_ns: 20,
                decoder: "linear".into(),
                engine: 1,
            },
            ai_denoise: None,
            maker: "build gpu".into(),
        }
    }

    /// A measurement of recipe state `state`, asked for in that order.
    fn left(source: &str, state: u64) -> LeftMeasure {
        let base = DynamicImage::new_rgb32f(2, 2);
        LeftMeasure {
            path: source.into(),
            order: state,
            photo: photo(source),
            image: IMAGE,
            state,
            images: rawtonic_gpu::tone_proxy::ProxyImages::of(&base, true),
            adjustments: rawtonic_engine::image_processing::get_all_adjustments_from_json(
                &serde_json::json!({ "highlights": -40 }),
                true,
                None,
            ),
        }
    }

    /// SWITCH2: what a step away ended is kept for the worker, small.
    #[test]
    fn the_latest_measurements_left_are_kept_to_be_finished() {
        let mut wanted = Wanted::default();
        let kept = |wanted: &Wanted| {
            let of = |left: &LeftMeasure| (left.photo.source.clone(), left.state);
            wanted.left.iter().map(of).collect::<Vec<_>>()
        };
        let named = |of: &[(&str, u64)]| {
            let own = |&(source, state): &(&str, u64)| (source.to_string(), state);
            of.iter().map(own).collect::<Vec<_>>()
        };
        wanted.leave(left("a.nef", 1));
        wanted.leave(left("b.nef", 2));
        // The same photograph again: its latest state only.
        wanted.leave(left("a.nef", 3));
        assert_eq!(kept(&wanted), named(&[("a.nef", 3), ("b.nef", 2)]));
        // One interrupted comes back, but never over one left meanwhile.
        let interrupted = wanted.next_left("").unwrap();
        assert_eq!(kept(&wanted), named(&[("b.nef", 2)]));
        wanted.leave(interrupted);
        assert_eq!(kept(&wanted), named(&[("a.nef", 3), ("b.nef", 2)]));
        let interrupted = wanted.next_left("").unwrap();
        wanted.leave(left("a.nef", 4));
        wanted.leave(interrupted);
        assert_eq!(kept(&wanted), named(&[("a.nef", 4), ("b.nef", 2)]));
        wanted.leave(left("c.nef", 5));
        assert_eq!(kept(&wanted), named(&[("c.nef", 5), ("a.nef", 4)]));
        // Of the open photograph (a drag ended it) none, of others the latest.
        let next = wanted.next_left("c.nef").unwrap();
        assert_eq!((next.path.as_str(), next.state), ("a.nef", 4));
        assert!(wanted.left.is_empty());
    }

    /// SWITCH3: each ended measurement reports from its own thread, so an
    /// older one may come last. It never takes a newer one's place, neither
    /// one kept nor one being finished nor one its own frame got done.
    #[test]
    fn an_older_measurement_that_reports_late_replaces_no_newer_one() {
        let mut wanted = Wanted::default();
        let kept = |wanted: &Wanted| {
            let of = |left: &LeftMeasure| (left.path.clone(), left.order);
            wanted.left.iter().map(of).collect::<Vec<_>>()
        };
        wanted.leave(left("a.nef", 5));
        wanted.leave(left("a.nef", 3));
        assert_eq!(kept(&wanted), [("a.nef".to_string(), 5)]);
        // Being finished: the late one is not measured after it.
        let taken = wanted.next_left("b.nef").unwrap();
        wanted.leave(left("a.nef", 4));
        assert!(wanted.left.is_empty());
        // Interrupted, it comes back itself.
        wanted.leave(taken);
        assert_eq!(kept(&wanted), [("a.nef".to_string(), 5)]);
        // A settled frame's own measurement drops those before it.
        wanted.measured("a.nef", 6);
        wanted.leave(left("a.nef", 5));
        assert!(wanted.left.is_empty());
        // Of several photographs the latest left stay, not the last to report.
        wanted.leave(left("c.nef", 9));
        wanted.leave(left("b.nef", 8));
        wanted.leave(left("d.nef", 7));
        let latest = [("c.nef".to_string(), 9), ("b.nef".to_string(), 8)];
        assert_eq!(kept(&wanted), latest);
    }

    const IMAGE: MeasuredImage = MeasuredImage {
        preparation_key: 3,
        pixels: 4,
        of_decode: true,
        base_dim: Some(1920),
    };

    #[test]
    fn measures_are_taken_only_for_the_same_photo_preparation_pixels_and_recipe() {
        let mut kept = ToneMeasures::default();
        let here = photo("a.nef");
        kept.remember(&here, IMAGE, 1, MEASURED);
        assert_eq!(kept.exact(&here, &IMAGE, 1), Some(MEASURED));
        let made = |change: fn(&mut ProxyKey)| {
            let mut other = here.clone();
            change(&mut other.made);
            other
        };
        for other in [
            photo("b.nef"),
            made(|made| made.file_size += 1),
            made(|made| made.modified_ns += 1),
            made(|made| made.decoder.push('x')),
            made(|made| made.engine += 1),
            PhotoIdentity {
                ai_denoise: Some("50".into()),
                ..here.clone()
            },
            PhotoIdentity {
                maker: "build another gpu".into(),
                ..here.clone()
            },
        ] {
            assert_eq!(kept.exact(&other, &IMAGE, 1), None, "{other:?}");
            assert_eq!(kept.of_decode(&other, (3, 1920), 1), None, "{other:?}");
        }
        for image in [
            MeasuredImage {
                preparation_key: 9,
                ..IMAGE
            },
            MeasuredImage { pixels: 9, ..IMAGE },
        ] {
            assert_eq!(kept.exact(&here, &image, 1), None, "{image:?}");
        }
        assert_eq!(kept.exact(&here, &IMAGE, 2), None, "another recipe state");
        // The stored preview's frame: the decode's, but of its own
        // preparation, base size and recipe state.
        assert_eq!(kept.of_decode(&here, (3, 1920), 1), Some(MEASURED));
        assert_eq!(kept.of_decode(&here, (9, 1920), 1), None);
        assert_eq!(kept.of_decode(&here, (3, 1920), 2), None);
        assert_eq!(kept.of_decode(&here, (3, 2560), 1), None, "resized viewer");
        // Nor what 100 % measured on the whole transformed photograph.
        let whole = MeasuredImage {
            base_dim: None,
            ..IMAGE
        };
        kept.remember(&here, whole, 5, MEASURED);
        assert_eq!(kept.of_decode(&here, (3, 1920), 5), None);
    }

    #[test]
    fn a_stored_previews_measures_never_stand_for_the_decodes() {
        let mut kept = ToneMeasures::default();
        let here = photo("a.nef");
        let preview = MeasuredImage {
            of_decode: false,
            ..IMAGE
        };
        kept.remember(&here, preview, 1, MEASURED);
        assert_eq!(kept.of_decode(&here, (3, 1920), 1), None);
        assert_eq!(kept.exact(&here, &IMAGE, 1), None);
        assert_eq!(kept.exact(&here, &preview, 1), Some(MEASURED));
    }

    #[test]
    fn a_neighbour_in_the_cloud_is_not_read_ahead() {
        use crate::file_management::simulate_cloud_placeholder;
        let folder = tempfile::tempdir().unwrap();
        let file = |name: &str| folder.path().join(name);
        assert!(may_read_ahead(&file("a.nef"), &file("a.nef.rrdata")));
        assert!(!may_read_ahead(&file("a.jpg"), &file("a.jpg.rrdata")));
        simulate_cloud_placeholder(&file("b.nef.rrdata"));
        assert!(!may_read_ahead(&file("b.nef"), &file("b.nef.rrdata")));
        simulate_cloud_placeholder(&file("c.nef"));
        assert!(!may_read_ahead(&file("c.nef"), &file("c.nef.rrdata")));
        // Files the recipe names, also a mask's and in the library's folder.
        let library = Some(folder.path());
        let mut recipe = serde_json::json!({
            "cameraProfile": "profiles/a.dcp",
            "masks": [{ "raster_path": file("mask.png") }],
        });
        assert!(resources_are_local(&mut recipe, library));
        simulate_cloud_placeholder(&file("mask.png"));
        assert!(!resources_are_local(&mut recipe, library));
        recipe["masks"] = serde_json::json!([]);
        assert!(resources_are_local(&mut recipe, library));
        simulate_cloud_placeholder(&folder.path().join("profiles").join("a.dcp"));
        assert!(!resources_are_local(&mut recipe, library));
    }

    /// A jump to a photograph edited in an earlier session.
    #[test]
    fn the_file_gives_a_later_session_the_same_measures_and_no_others() {
        let folder = tempfile::tempdir().unwrap();
        let session = folder.path();
        rawtonic_fs::atomic_write(&session.join("session.json"), "{}").unwrap();
        let raw = session.join("Capture").join("a.nef");
        std::fs::create_dir_all(raw.parent().unwrap()).unwrap();
        let here = photo(&raw.to_string_lossy());
        let path = preview_proxy::tone_measures_path(&raw).unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        // Not a short decimal: the bits come back.
        let measures = ToneProxyMeasures {
            anchors: Some((90.0 + 1.0 / 3.0, 0.1 + 0.2)),
            guard_step: Some(1.0 / 3.0),
        };
        let entry = |state| Entry {
            image: IMAGE,
            state,
            measures,
        };
        write(&path, &here, &entry(1)).unwrap();
        write(&path, &here, &entry(2)).unwrap();
        write(&path, &here, &entry(1)).unwrap();
        assert_eq!(read(&path).len(), 2);
        let later = |photo: &PhotoIdentity, state| {
            let develop = DevelopSession::default();
            load(&develop, photo);
            lock_recover(&develop.tone_measures).exact(photo, &IMAGE, state)
        };
        assert_eq!(later(&here, 1), Some(measures));
        assert_eq!(later(&here, 2), Some(measures));
        assert_eq!(later(&here, 3), None, "another recipe state");
        let mut replaced = here.clone();
        replaced.made.modified_ns += 1;
        let updated = PhotoIdentity {
            maker: "new build gpu".into(),
            ..here.clone()
        };
        for other in [replaced, updated] {
            assert_eq!(later(&other, 1), None, "{other:?}");
        }
        for state in 0..STORED as u64 + 3 {
            write(&path, &here, &entry(state)).unwrap();
        }
        assert_eq!(read(&path).len(), STORED);
        // Another photograph's file, evicted to the cloud: not opened.
        let cloud = photo(&session.join("Capture").join("c.nef").to_string_lossy());
        let cloud_path = preview_proxy::tone_measures_path(Path::new(&cloud.source)).unwrap();
        write(&cloud_path, &cloud, &entry(1)).unwrap();
        assert_eq!(later(&cloud, 1), Some(measures));
        crate::file_management::simulate_cloud_placeholder(&cloud_path);
        assert_eq!(later(&cloud, 1), None);
        // Damaged: measured again, then written anew.
        std::fs::write(&path, b"{").unwrap();
        assert_eq!(later(&here, 1), None);
        write(&path, &here, &entry(1)).unwrap();
        assert_eq!(later(&here, 1), Some(measures));
    }

    #[test]
    fn the_least_recently_used_photographs_and_states_go_first() {
        let mut kept = ToneMeasures::default();
        for i in 0..PHOTOS {
            kept.remember(&photo(&i.to_string()), IMAGE, 1, MEASURED);
        }
        // Used again: the second photograph goes instead of the first.
        assert!(kept.exact(&photo("0"), &IMAGE, 1).is_some());
        kept.remember(&photo("new"), IMAGE, 1, MEASURED);
        assert_eq!(kept.photos.len(), PHOTOS);
        assert!(kept.exact(&photo("0"), &IMAGE, 1).is_some());
        assert!(kept.exact(&photo("1"), &IMAGE, 1).is_none());
        for state in 1..=STATES as u64 + 1 {
            kept.remember(&photo("0"), IMAGE, state, MEASURED);
        }
        assert!(kept.exact(&photo("0"), &IMAGE, 1).is_none());
        assert!(kept.exact(&photo("0"), &IMAGE, 2).is_some());
        assert_eq!(kept.photos[0].1.len(), STATES);
    }

    #[test]
    fn the_pixel_sample_tells_images_apart() {
        let image = |value: f32, width: u32| {
            DynamicImage::ImageRgb32F(image::Rgb32FImage::from_pixel(
                width,
                60,
                image::Rgb([0.1, value, 0.3]),
            ))
        };
        let sample = pixel_sample(&image(0.2, 100));
        assert_eq!(sample, pixel_sample(&image(0.2, 100)));
        assert_ne!(sample, pixel_sample(&image(0.200_001, 100)));
        assert_ne!(sample, pixel_sample(&image(0.2, 101)));
        // Smaller than the sample, and empty.
        pixel_sample(&image(0.2, 1));
        pixel_sample(&DynamicImage::new_rgb32f(0, 0));
    }
}
