//! The tone proxy measures (`rawtonic_gpu::tone_proxy`: Whites/Blacks
//! anchors, the Highlights/Shadows guard step) of several photographs, so
//! the first frame after a step does not measure them (70 to 95 ms on an
//! M5 Pro, once for the stored preview and once for the decode; notes:
//! benchmark-results/switch1-2026-12-22/REPORT.md):
//!
//! - [`ToneMeasures`] keeps what was measured, a few numbers per recipe
//!   state. A frame takes them only for the same file, decoder settings,
//!   preparation, pixels and recipe state; everything else measures.
//! - A worker measures the filmstrip neighbours ahead ([`ask`]), once their
//!   decode is in memory and while the app is quiet, by the same functions
//!   and from the same base as their first frame.

use std::sync::{Arc, Condvar, Mutex, OnceLock, Weak};
use std::time::Duration;

use image::DynamicImage;
use rawtonic_engine::image_processing::ToneProxyMeasures;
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

/// Which pixels a photograph's measures belong to: its RAW (a virtual copy
/// shares it), the file's stamp with the decoder settings and variant, and
/// the AI Denoise it was developed with.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PhotoIdentity {
    source: String,
    made: ProxyKey,
    ai_denoise: Option<String>,
}

/// The image measured: its preparation (geometry, lens, retouching) and a
/// sample of its pixels ([`pixel_sample`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct MeasuredImage {
    pub preparation_key: u64,
    pub pixels: u64,
    /// Made from the full decode, not from a stored preview.
    pub of_decode: bool,
}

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
    /// measures of the same preparation and recipe state on the decode it
    /// stands in for, which the decode's frame takes next. The preview's
    /// own would differ a little and change with that frame.
    pub fn of_decode(
        &mut self,
        photo: &PhotoIdentity,
        preparation_key: u64,
        state: u64,
    ) -> Option<ToneProxyMeasures> {
        self.find(photo, |e| {
            e.state == state && e.image.of_decode && e.image.preparation_key == preparation_key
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
    };
    lock_recover(&develop.tone_measures).identified = Some((source, photo.clone()));
    Some(photo)
}

/// What the worker still measures ahead.
#[derive(Default)]
struct Wanted {
    paths: Vec<String>,
    /// Raised by each request and each decode that comes in.
    changes: u64,
}

static WANTED: (Mutex<Wanted>, Condvar) = (
    Mutex::new(Wanted {
        paths: Vec::new(),
        changes: 0,
    }),
    Condvar::new(),
);

/// How long the worker waits before it looks again whether the app is quiet.
const LOOK_AGAIN: Duration = Duration::from_millis(25);

/// Measures `paths` (the photographs likeliest opened next) ahead, instead
/// of those asked for before.
pub(crate) fn ask(app: &tauri::AppHandle, paths: Vec<String>) {
    static STARTED: OnceLock<bool> = OnceLock::new();
    let started = STARTED.get_or_init(|| {
        let app = app.clone();
        std::thread::Builder::new()
            .name("tone-measure-ahead".into())
            .stack_size(rawtonic_runtime::RENDER_STACK_SIZE)
            .spawn(move || run(&app))
            .inspect_err(|e| log::warn!("Tone measures ahead could not start: {e}"))
            .is_ok()
    });
    if *started {
        change(|wanted| wanted.paths = paths);
    }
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
            while state.paths.is_empty() || idle_at == Some(state.changes) {
                state = changed.wait(state).unwrap_or_else(|e| e.into_inner());
            }
            (state.paths.clone(), state.changes)
        };
        if !quiet() {
            std::thread::sleep(LOOK_AGAIN);
            continue;
        }
        idle_at = Some(changes);
        for path in paths {
            let still_asked = || lock_recover(wanted).paths.contains(&path);
            match measure_ahead(app, &path, &|| quiet() && still_asked()) {
                Ahead::Done => lock_recover(wanted).paths.retain(|p| *p != path),
                Ahead::NotDecoded => {}
                Ahead::Interrupted => {
                    idle_at = None;
                    std::thread::sleep(LOOK_AGAIN);
                    break;
                }
            }
        }
    }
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
    let (source_path, _) = parse_virtual_path(path);
    let source = source_path.to_string_lossy();
    let recipe = crate::editor_preview::stored_activation_recipe(path);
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
    let made = Some(made);
    let Some((image, measures)) = cached.or_else(|| crate::proxy_worker::kept_decode(&key, &made))
    else {
        return Ahead::NotDecoded;
    };
    let photo = PhotoIdentity {
        source: source.to_string(),
        made: made.expect("just made"),
        ai_denoise: None,
    };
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
    let Some((base, preparation_key, adjustments)) = crate::editor_preview::first_frame_tone_source(
        &state, &develop, &settings, &loaded, &recipe,
    ) else {
        return Ahead::Done;
    };
    drop(loaded);
    let state_key = rawtonic_gpu::tone_proxy::measures_key(&adjustments);
    let image = MeasuredImage {
        preparation_key,
        pixels: pixel_sample(&base),
        of_decode: true,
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
    #[cfg(feature = "performance-profiling")]
    let _stage = crate::performance::PerformanceStage::new("tone_measures_ahead");
    let images = rawtonic_gpu::tone_proxy::ProxyImages::of(
        &base,
        rawtonic_gpu::tone_proxy::needs_guard(&adjustments.uniforms),
    );
    drop(base);
    match crate::gpu_processing::measure_tone_proxy_while(
        &context,
        &gpu.processor,
        &images,
        &adjustments,
        "tone_measures_ahead",
        wanted,
    ) {
        Ok(measures) => {
            lock_recover(&develop.tone_measures).remember(&photo, image, state_key, measures);
            Ahead::Done
        }
        Err(e) if crate::gpu_processing::is_superseded(&e) => Ahead::Interrupted,
        Err(e) => {
            log::warn!("Tone measures ahead for {path}: {e}");
            Ahead::Done
        }
    }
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
        }
    }

    const IMAGE: MeasuredImage = MeasuredImage {
        preparation_key: 3,
        pixels: 4,
        of_decode: true,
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
        ] {
            assert_eq!(kept.exact(&other, &IMAGE, 1), None, "{other:?}");
            assert_eq!(kept.of_decode(&other, 3, 1), None, "{other:?}");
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
        // preparation and recipe state.
        assert_eq!(kept.of_decode(&here, 3, 1), Some(MEASURED));
        assert_eq!(kept.of_decode(&here, 9, 1), None);
        assert_eq!(kept.of_decode(&here, 3, 2), None);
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
        assert_eq!(kept.of_decode(&here, 3, 1), None);
        assert_eq!(kept.exact(&here, &IMAGE, 1), None);
        assert_eq!(kept.exact(&here, &preview, 1), Some(MEASURED));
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
