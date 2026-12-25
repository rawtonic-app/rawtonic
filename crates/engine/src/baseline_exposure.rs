//! Per-file base look for the Standard tone mapper.
//!
//! RAW files render with Rawtonic's neutral look (shader mode 3): its own
//! tone curve after the default exposure-ramp black, and its own colour
//! rendition (notes: reference/own-base-look.md). In blind comparisons of
//! photos from the user's library a Lightroom-like rendering was preferred
//! to the Capture One-like one (notes: reference/color-foundation.md), so
//! the look is tuned towards Camera Raw's default rendering by measurement,
//! with few parameters of its own; no other editor's curve or table is used.
//!
//! Exposure: proprietary RAWs get +0.72 EV, which puts the ILCE-7M3,
//! ILCE-7M4 and X-H2S on Lightroom's lightness (78 photos, median within
//! 0.2 Oklab L). Cameras in Adobe's table (camera_exposure.rs) get Adobe's
//! baseline plus the same offset as DNGs instead, including Adobe's
//! capture-mode rules (ISO, Canon white level / highlight tone priority /
//! sRAW, capture size; capture_info.rs); Fujifilm's is ISO dependent
//! through the file's RawExposureBias. DNGs get their BaselineExposure
//! (plus offset).
//! Files render with neutral colour (the camera matrices already put them
//! on Adobe's colour); DJI drone DNGs that Adobe has a profile for take the
//! same path as other DNGs since 2026-10-07 (their own saturation and
//! blue-turn stand-ins were 0.4-1.7 dE further from Camera Raw). DNGs
//! with a gain table map (ProRAW, Pixel 8 Pro) use their own tone curve and
//! the map. Read once per file.
use crate::image_processing::GlobalAdjustments;
use rawtonic_fs::FileStamp;
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

/// Proprietary RAWs (no BaselineExposure tag) on the Camera Raw curve, for
/// cameras without Adobe's value.
const PROPRIETARY_CAMERA_RAW_EV: f32 = 0.72;
/// Added to Adobe's per-camera baseline (camera_exposure.rs) for
/// proprietary RAWs: puts 58 cameras of 18 makers on Camera Raw's midtones
/// (median difference 0.00 EV, median absolute deviation 0.06 EV;
/// notes: benchmark-results/adobe-baseline-calibration.json). Re-fitted
/// 0.38 -> 0.41 on 2026-10-05 after the per-camera white levels were put on
/// Adobe's (Sony's nominal white had made every Sony file 0.09 EV bright
/// and pulled the fit): proprietary files of 687 models sat a median 0.026
/// EV, DNGs of 191 models 0.037 EV below Camera Raw's midtones
/// (notes: benchmark-results/broad-camera-raw-999-models.json).
const ADOBE_BASELINE_OFFSET_EV: f32 = 0.41;
/// ProRAW: full BaselineExposure, as Camera Raw renders it (tuned below).
const PRORAW_OFFSET_EV: f32 = 0.0;
/// Camera Raw opens DNGs of the phones it has its own profile for (iPhone
/// before ProRAW, Pixel 2-7, Galaxy S7-S23 outside Expert RAW) with Whites
/// +15, Blacks -5 and Clarity +8 instead of zero (read from the settings it
/// applied to every corpus DNG;
/// notes: benchmark-results/camera-raw-phone-defaults-2026-10-07.json).
/// Rawtonic's Whites lifts the midtones more than Camera Raw's, so +8
/// matched its +15 on those phones (18 models: mean dE 1.32 -> 1.06).
/// In shader units (`SCALES` in image_processing.rs: 30, 40, 125).
/// A phone DNG's Whites default in renderer units (shader `PHONE_WHITES`);
/// from tone version 29 kept out of `global.whites`, so readers of the
/// whole Whites outside the shader add it (`global.phone_defaults`).
pub const PHONE_WHITES: f32 = 8.0 / 30.0;
const PHONE_BLACKS: f32 = -5.0 / 40.0;
const PHONE_CLARITY: f32 = 8.0 / 125.0;
/// iPhone DNGs (before ProRAW) sat 0.1 EV above Camera Raw's midtones with
/// the DNG offset (five models: iPhone 6s Plus, 7 Plus, 8, SE, XS).
const IPHONE_OFFSET_EV: f32 = -0.12;
/// Galaxy Expert RAW DNGs (a gain table map without a tone curve of their
/// own) match Camera Raw without the black ramp and 0.05 EV below
/// the DNG offset. With the ramp the shadows were up to 5 EV dark at
/// display -10 EV (S21 Ultra, S22 Ultra, S23, S23+, S23 Ultra: mean dE
/// 1.46 -> 1.20, largest EV residual 5.0 -> 0.65).
const GAIN_MAP_OFFSET_EV: f32 = -0.05;
const BASELINE_EXPOSURE_TAG: u16 = 50730;
const BASELINE_EXPOSURE_OFFSET_TAG: u16 = 51109;
const STANDARD_MODE: u32 = 2;
/// The render version from which RAWs develop with the capture gain in
/// their baseline (`BaseLook::capture_gain_ev`): Sony's extended low ISOs
/// (50, 64, 80 on base-100 bodies) a stop or less darker, as Camera Raw
/// and the camera's JPEG render them (notes: benchmark-results/
/// sx-extended-low-iso-2026-10-31). Folded into version 9 before release.
pub const CAPTURE_GAIN_RENDER_VERSION: u64 = 9;
/// The render version from which the neutral Camera Raw look's black point
/// stays at a scene level instead of scaling with Exposure, under a soft
/// toe (shader `camera_raw_black`, `camera_raw_black_ramp`): Camera Raw's
/// render depends on baseline + Exposure only and keeps its deepest
/// shadows when either changes (Exposure +2: up to 8.5 EV darker than
/// Camera Raw before; extended low ISOs up to 4 EV; notes: benchmark-results/
/// br-black-ramp-2026-11-01).
pub const SCENE_BLACK_RENDER_VERSION: u64 = 10;
pub const CAMERA_RAW_MODE: u32 = 3;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BaseLook {
    /// EV applied before the base tone curve.
    pub baseline_ev: f32,
    /// Render with the Camera Raw look instead of Capture One's.
    pub camera_raw: bool,
    /// Camera Raw look without the shader's flag-0 colour stand-ins.
    pub neutral_colour: bool,
    /// Tone curve embedded in the file, used by the Camera Raw look instead
    /// of the default tone curve (display EV every 0.25 EV from −12 EV).
    pub profile_curve: Option<[f32; PROFILE_CURVE_SAMPLES]>,
    /// DNG DefaultBlackRender = None (ProRAW, Pixel 8 Pro): Camera Raw
    /// skips its black subtraction, so the look has no black ramp.
    pub no_black_render: bool,
    /// Camera Raw's default settings for phones it has a profile for
    /// (`camera_raw_phone_defaults`), added on top of the user's sliders.
    pub phone_defaults: bool,
    /// EV that renderVersion 9 (`CAPTURE_GAIN_RENDER_VERSION`) adds to
    /// `baseline_ev`: Sony's capture gain (−1 at extended ISO 50) and the
    /// revised Adobe rows (camera_exposure::adobe_baseline_with_capture_gain).
    /// Added to the baseline by `apply`.
    pub capture_gain_ev: f32,
}

pub const PROFILE_CURVE_SAMPLES: usize = 49;

impl BaseLook {
    const NONE: BaseLook = BaseLook {
        baseline_ev: 0.0,
        camera_raw: false,
        neutral_colour: false,
        profile_curve: None,
        no_black_render: false,
        phone_defaults: false,
        capture_gain_ev: 0.0,
    };

    /// The baseline a recipe of this render version develops with.
    pub fn baseline_for(&self, render_version: u64) -> f32 {
        if render_version >= CAPTURE_GAIN_RENDER_VERSION {
            self.baseline_ev + self.capture_gain_ev
        } else {
            self.baseline_ev
        }
    }

    /// Sets the baseline and, for the Standard tone mapper, the variant.
    pub fn apply(self, global: &mut GlobalAdjustments) {
        // renderVersion 9 adds the capture gain to the baseline, as Adobe's
        // ISO rules of other makers always were (the black ramp keeps
        // following Exposure: Camera Raw's midtones within 0.04 EV; notes:
        // benchmark-results/sx-extended-low-iso-2026-10-31).
        global.baseline_exposure = self.baseline_ev
            + if global.capture_gain != 0 {
                self.capture_gain_ev
            } else {
                0.0
            };
        // The base colour table (`profile_curve[15][1]`, set by the render
        // version) belongs to the neutral look alone (flag 2 below; the
        // shader also asks for that flag and the Camera Raw tone mapper).
        if !(self.camera_raw && self.profile_curve.is_none() && self.neutral_colour) {
            global.profile_curve[15][1] = 0.0;
        }
        if self.camera_raw && global.tonemapper_mode == STANDARD_MODE {
            global.tonemapper_mode = CAMERA_RAW_MODE;
            // Flag in the last slot: 1 = the file's own curve (and colour),
            // 2 = built-in curve with neutral colour.
            if let Some(curve) = self.profile_curve {
                for (i, value) in curve.iter().enumerate() {
                    global.profile_curve[i / 4][i % 4] = *value;
                }
                global.profile_curve[15][3] = 1.0;
            } else if self.neutral_colour {
                global.profile_curve[15][3] = 2.0;
            }
            // Next to the flag: 1 = no black ramp.
            if self.no_black_render {
                global.profile_curve[15][2] = 1.0;
            }
            // First slot: 1 = the scene-referred black and soft toe of
            // renderVersion 10 (looks with flags 2-4).
            if global.scene_black != 0 {
                global.profile_curve[15][0] = 1.0;
            }
            if self.phone_defaults {
                global.clarity += PHONE_CLARITY;
                if crate::recipe_versions::ToneVersion::from_uniform(global.tone_version)
                    .adaptive_whites_blacks()
                {
                    // Tone version 29: the shader adds the defaults to the
                    // earlier versions' Whites and Blacks itself (shader
                    // `PHONE_WHITES`), so only the user's sliders reach the
                    // adaptive Whites/Blacks and 0 / 0 renders as before.
                    global.phone_defaults = 1;
                } else {
                    global.whites += PHONE_WHITES;
                    global.blacks += PHONE_BLACKS;
                }
            }
        }
    }
}

type LookCache = Mutex<HashMap<String, (FileStamp, BaseLook)>>;

fn cache() -> &'static LookCache {
    static CACHE: OnceLock<LookCache> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// Applies the file's base look to shader adjustments. `measures`: those of
/// the decode rendered (`image_loader::DecodeMeasures`); without them (a
/// preview proxy, a fast development) the last full decode's of `path`,
/// else the facts registered for it. `library`: the library folder the
/// photo belongs to (its recipe's camera profile is named in it), None for
/// a photo of no library.
pub fn apply_base_look(
    global: &mut GlobalAdjustments,
    path: &str,
    measures: Option<&crate::image_loader::DecodeMeasures>,
    library: Option<&std::path::Path>,
) {
    // A virtual copy's path (`<photo>?vc=<id>`, as Develop and the browser
    // render it): everything here is its source file's.
    let path = rawtonic_metadata::photo_ref::source_of(path);
    // The file facts of the look, camera profile and diffraction read the
    // file at most once between them (`with_source_kept`).
    crate::capture_info::with_source_kept(path, || {
        base_look(path).apply(global);
        crate::camera_profile::apply(global, path, library);
        crate::diffraction::apply(global, path);
    });
    crate::hdr_source::apply(global, path);
    let registered = || crate::source_facts::registered(path);
    let (noise_level, block_noise_level, image_key, airlight) = match measures {
        Some(measures) => (
            measures.noise_level,
            measures.block_noise_level,
            measures.image_key,
            measures.airlight,
        ),
        None => (
            crate::noise_level::for_path(path),
            crate::noise_level::blocks_for_path(path),
            crate::image_key::for_path(path),
            crate::airlight::for_path(path),
        ),
    };
    // Luminance noise version 3 sets its filter by the flattest blocks'
    // level; where that is unknown (an offline photo whose preview's facts
    // predate it, an image too small to measure) by the sample level.
    global.set_noise_levels(
        noise_level
            .or_else(|| registered().and_then(|facts| facts.noise_level))
            .unwrap_or(0.0),
        block_noise_level.or_else(|| registered().and_then(|facts| facts.block_noise_level)),
    );
    let [low, high, median] = image_key
        .or_else(|| registered().and_then(|facts| facts.measured_image_key()))
        .unwrap_or([0.0; 3]);
    global.image_key = high;
    global.image_key_low = low;
    global.image_key_median = median;
    global.airlight = airlight
        .or_else(|| registered().and_then(|facts| facts.airlight))
        .unwrap_or(0.0);
}

/// The DNG BaselineExposure that gives a linear DNG made from `path` (a
/// merge, see rawtonic-merge) the same baseline as `path` itself: such DNGs
/// take the Adobe offset on top of their tag.
pub fn dng_baseline_equivalent(path: &str) -> f32 {
    base_look(path).baseline_for(crate::image_processing::RENDER_VERSION) - ADOBE_BASELINE_OFFSET_EV
}

/// Runs `decode` of the RAW at `path` from `bytes`, the caller's own
/// buffer of it (its mapping), stamped from the opened file's metadata.
/// Prime the base look from this buffer only after a sensor decode succeeds
/// (CRD5: Develop open and edited thumbnails over a share). A fallback to
/// the embedded preview never primes the cache. Renders, including those
/// of a fallback preview, can cache stamped facts read independently from
/// the RAW by `base_look`.
pub fn decode_with_base_look<T, E>(
    path: &str,
    bytes: crate::capture_info::SharedBuf,
    stamp: FileStamp,
    decode: impl FnOnce() -> Result<T, E>,
) -> Result<T, E> {
    let source = rawtonic_metadata::photo_ref::source_of(path);
    crate::capture_info::with_held_source(source, bytes, || {
        let (result, used_preview) = crate::image_loader::observe_preview_fallback(decode);
        let decoded = result?;
        if !used_preview {
            let _ = base_look_for_file(source, Some(stamp));
        }
        Ok(decoded)
    })
}

/// Base look for this file (no baseline for non-RAW files).
pub fn base_look(path: &str) -> BaseLook {
    base_look_for_file(path, None)
}

fn base_look_for_file(path: &str, decoded_stamp: Option<FileStamp>) -> BaseLook {
    if path.is_empty() || !crate::formats::is_raw_file(path) {
        return BaseLook::NONE;
    }
    // Offline: the look the file had (source_facts).
    if let Some(facts) = crate::source_facts::registered(path)
        && let Some(look) = &facts.base_look
    {
        return look.to_base_look();
    }
    let read_stamp = || FileStamp::read(Path::new(path)).ok();
    // An unstamped caller's buffer supplies the look only for this call.
    // The path's current metadata might describe a replacement file.
    let stamp = decoded_stamp.or_else(|| {
        if crate::capture_info::has_held_source(path) {
            None
        } else {
            read_stamp()
        }
    });
    if let Some(stamp) = stamp
        && let Some((cached_stamp, value)) =
            cache().lock().unwrap_or_else(|e| e.into_inner()).get(path)
        && *cached_stamp == stamp
    {
        return *value;
    }
    let failures = rawtonic_fs::source_reads::failures();
    // The facts below each read the whole file: once for all of them.
    let (value, has_source) = crate::capture_info::with_source_kept(path, || {
        let value = if path.to_ascii_lowercase().ends_with(".dng") {
            let tags = read_dng_tags(path).unwrap_or_default();
            if tags.profile_curve.is_some()
                && !tags.gain_table_map
                && !tags.model_code_maker
                && !adobe_has_profile(&tags.unique_camera_model)
            {
                // A camera Adobe has no profile for (DJI Osmo Action, Mavic 3
                // Pro Cine, Sigma sd Quattro): Camera Raw renders the embedded
                // profile, its tone curve included, at the file's
                // BaselineExposure.
                BaseLook {
                    baseline_ev: tags.baseline + PRORAW_OFFSET_EV,
                    camera_raw: true,
                    neutral_colour: true,
                    profile_curve: tags.profile_curve,
                    no_black_render: tags.no_black_render,
                    phone_defaults: false,
                    capture_gain_ev: 0.0,
                }
            } else if tags.gain_table_map && tags.profile_curve.is_some() {
                // Apple ProRAW and Pixel 8 Pro: Camera Raw renders them with the
                // embedded profile and its local tone map (applied at decode),
                // which is made for the embedded curve.
                BaseLook {
                    baseline_ev: tags.baseline + PRORAW_OFFSET_EV,
                    camera_raw: true,
                    neutral_colour: true,
                    profile_curve: tags.profile_curve,
                    no_black_render: tags.no_black_render,
                    phone_defaults: false,
                    capture_gain_ev: 0.0,
                }
            } else {
                // Other DNGs: the same offset to the file's BaselineExposure as
                // proprietary RAWs get to Adobe's (78 DNGs of 41 makers sat a
                // median 0.15 EV below Camera Raw's midtones with +0.25).
                BaseLook {
                    baseline_ev: tags.baseline
                        + ADOBE_BASELINE_OFFSET_EV
                        + if tags.gain_table_map {
                            GAIN_MAP_OFFSET_EV
                        } else {
                            0.0
                        },
                    camera_raw: true,
                    neutral_colour: true,
                    profile_curve: None,
                    // Galaxy Expert RAW (gain table map, no curve of its own):
                    // without the black ramp, which matches Camera Raw.
                    no_black_render: tags.no_black_render || tags.gain_table_map,
                    phone_defaults: tags.phone_defaults,
                    capture_gain_ev: 0.0,
                }
            }
        } else {
            // Fujifilm stores how much darker it recorded the RAW than the
            // metered exposure (more above ISO ~1250, where the gain stops
            // rising: −0.49 to −3.91 EV on a GFX 50R); Camera Raw pushes the
            // file back by it. Other makers: the measured Lightroom offset.
            let fujifilm_bias = path
                .to_ascii_lowercase()
                .ends_with(".raf")
                .then(|| read_raf_exposure_bias(path))
                .flatten();
            let adobe = adobe_baseline_for_path(path, fujifilm_bias);
            let baseline_ev = |adobe: Option<f32>| match adobe {
                Some(baseline) => {
                    baseline + ADOBE_BASELINE_OFFSET_EV + adobe_white_correction_for_path(path)
                        - fujifilm_dynamic_range_ev_for_path(path)
                }
                None => fujifilm_bias
                    .map(|bias| -bias)
                    .unwrap_or(PROPRIETARY_CAMERA_RAW_EV),
            };
            let baseline = baseline_ev(adobe.original);
            // Cameras without Adobe's value still take the capture gain.
            let revised = match adobe.revised {
                Some(revised) => baseline_ev(Some(revised)),
                None => baseline + adobe.unlisted_gain_ev,
            };
            BaseLook {
                baseline_ev: baseline,
                camera_raw: true,
                neutral_colour: true,
                profile_curve: None,
                no_black_render: false,
                phone_defaults: false,
                capture_gain_ev: revised - baseline,
            }
        };
        (value, crate::capture_info::has_held_source(path))
    });
    if let Some(stamp) = stamp
        && has_source
        // A look one of whose reads failed is read again.
        && rawtonic_fs::source_reads::failures() == failures
        && read_stamp() == Some(stamp)
    {
        let mut cache = cache().lock().unwrap_or_else(|e| e.into_inner());
        if cache.len() > 4096 {
            cache.clear();
        }
        cache.insert(path.to_string(), (stamp, value));
    }
    value
}

/// Adobe's BaselineExposure for a file under both rule sets.
#[derive(Debug, Clone, Copy, Default)]
struct AdobeBaselines {
    /// `camera_exposure::adobe_baseline` (render versions before 9).
    original: Option<f32>,
    /// `camera_exposure::adobe_baseline_with_capture_gain` (9 on).
    revised: Option<f32>,
    /// The capture gain of a Sony body without a rule (9 on).
    unlisted_gain_ev: f32,
}

/// Adobe's BaselineExposure for this file (camera_exposure.rs rules with
/// the file's capture details), `None` for cameras without a value.
fn adobe_baseline_for_path(path: &str, fujifilm_bias: Option<f32>) -> AdobeBaselines {
    // rawler's metadata readers panic on some unsupported variants (X3F);
    // a missing baseline is the right outcome for those.
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        adobe_baseline_for_path_inner(path, fujifilm_bias)
    }))
    .ok()
    .flatten()
    .unwrap_or_default()
}

fn adobe_baseline_for_path_inner(path: &str, fujifilm_bias: Option<f32>) -> Option<AdobeBaselines> {
    let (make, model, canonical, iso) = read_camera(path)?;
    // Regional names ("EOS Rebel T3i") use their base model's rules
    // ("EOS 600D") unless the table has the name itself.
    let model = if !crate::camera_exposure::has_entry(&make, &model)
        && crate::camera_exposure::has_entry(&make, &canonical)
    {
        canonical
    } else {
        model
    };
    let lower = path.to_ascii_lowercase();
    let flags = if [".pef", ".orf", ".ori"]
        .iter()
        .any(|ext| lower.ends_with(ext))
    {
        crate::capture_info::read_maker_flags(path)
    } else {
        Default::default()
    };
    let mut capture = crate::camera_exposure::Capture {
        iso,
        fujifilm_bias,
        canon: crate::capture_info::read_canon(path),
        pentax_highlight_correction: flags.pentax_highlight_correction,
        olympus_calibration: flags.olympus_calibration,
        fujifilm_dynamic_range: lower
            .ends_with(".raf")
            .then(|| crate::capture_info::fujifilm_dynamic_range(path))
            .flatten(),
        extension: crate::camera_exposure::extension_key(path),
        sony_gain: make
            .eq_ignore_ascii_case("sony")
            .then(|| crate::capture_info::sony_capture_gain(path))
            .flatten(),
        ..Default::default()
    };
    if crate::camera_exposure::needs_image_shape(&make, &model)
        && let Some((width, multi_channel)) = read_image_shape(path)
    {
        capture.width = Some(width);
        capture.multi_channel = multi_channel;
    }
    Some(AdobeBaselines {
        original: crate::camera_exposure::adobe_baseline(&make, &model, &capture),
        revised: crate::camera_exposure::adobe_baseline_with_capture_gain(&make, &model, &capture),
        unlisted_gain_ev: crate::camera_exposure::capture_gain_ev(capture.sony_gain),
    })
}

/// The white-level extension Camera Raw applies to Fujifilm SuperCCD SR /
/// EXR captures in a wide dynamic-range mode (camera_exposure::
/// FUJIFILM_DR_BASELINE_MODELS); 0 elsewhere.
fn fujifilm_dynamic_range_ev_for_path(path: &str) -> f32 {
    if !path.to_ascii_lowercase().ends_with(".raf") {
        return 0.0;
    }
    std::panic::catch_unwind(|| {
        let (make, model, _, _) = read_camera(path)?;
        Some(crate::camera_exposure::fujifilm_white_extension_ev(
            &make,
            &model,
            crate::capture_info::fujifilm_dynamic_range(path),
        ))
    })
    .ok()
    .flatten()
    .unwrap_or(0.0)
}

/// EV that makes rawler's white level render like Adobe's for this file
/// (camera_exposure::ADOBE_WHITE_EV); 0 when they agree.
fn adobe_white_correction_for_path(path: &str) -> f32 {
    std::panic::catch_unwind(|| {
        let (make, model, canonical, iso) = read_camera(path)?;
        let model = if crate::camera_exposure::has_white_correction(&make, &model) {
            model
        } else {
            canonical
        };
        Some(crate::camera_exposure::adobe_white_correction(
            &make, &model, iso,
        ))
    })
    .ok()
    .flatten()
    .unwrap_or(0.0)
}

/// Gain for Apple RAW 9's pixels of a Canon CR3 (`bytes`: the file loaded)
/// (camera_exposure::APPLE_RAW9_WHITE_EV): it keeps the brightness that
/// Apple RAW 9 edits of these bodies had before rawler took Adobe's white
/// for them. 1 for every other file, DNGs included (they never had the
/// correction). Applied to the Core Image decode only, so a fallback to
/// rawler never gets it. Residual (G01 open item): the correction used to sit
/// in the baseline, where the AgX tone mapper ignores it and the Standard
/// look also derives its black point from it; as a pixel gain it reaches AgX
/// and leaves that black point where it is.
pub fn apple_raw9_gain(path: &str, bytes: &[u8]) -> f32 {
    if !path.to_ascii_lowercase().ends_with(".cr3") {
        return 1.0;
    }
    std::panic::catch_unwind(|| {
        let source = rawler::rawsource::RawSource::new_from_slice(bytes);
        let decoder = rawler::get_decoder(&source).ok()?;
        let metadata = decoder
            .raw_metadata(&source, &rawler::decoders::RawDecodeParams::default())
            .ok()?;
        if !metadata.make.eq_ignore_ascii_case("canon") {
            return None;
        }
        let iso = metadata
            .exif
            .iso_speed_ratings
            .map(u32::from)
            .filter(|iso| *iso > 0)
            .or(metadata.exif.iso_speed)
            .or(metadata.exif.recommended_exposure_index)
            .filter(|iso| *iso > 0);
        let model = if crate::camera_exposure::has_apple_raw9_white_correction(
            &metadata.make,
            &metadata.model,
        ) {
            &metadata.model
        } else {
            &metadata.canonical_model
        };
        Some(crate::camera_exposure::apple_raw9_white_correction(&metadata.make, model, iso).exp2())
    })
    .ok()
    .flatten()
    .unwrap_or(1.0)
}

pub use crate::capture_info::read_camera;

/// Decoded width and whether the file has several colour channels, from a
/// metadata-only ("dummy") decode. Only for cameras whose Adobe value
/// depends on the capture size (Phase One Sensor+, Sony α1 II Medium/Small).
fn read_image_shape(path: &str) -> Option<(u32, bool)> {
    // Import preview rendering can reach this through the base look: read
    // into memory or from the caller's buffer (`open_for_metadata`), never
    // mapped here (a card pulled meanwhile must fail a read, not SIGBUS).
    let source = crate::capture_info::open_for_metadata(path)?;
    let decoder = rawler::get_decoder(&source).ok()?;
    let image = decoder
        .raw_image(&source, &rawler::decoders::RawDecodeParams::default(), true)
        .ok()?;
    Some((image.width as u32, image.cpp > 1))
}

/// Fujifilm's RawExposureBias (tag 0x9650 of the RAF CFA header, signed
/// rational in EV).
fn read_raf_exposure_bias(path: &str) -> Option<f32> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = rawtonic_fs::source_reads::open(Path::new(path)).ok()?;
    let mut header = [0u8; 100];
    file.read_exact(&mut header).ok()?;
    if &header[..8] != b"FUJIFILM" {
        return None;
    }
    let be32 = |b: &[u8]| u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
    let (offset, length) = (
        be32(&header[92..96]) as u64,
        be32(&header[96..100]) as usize,
    );
    if !(4..=(1 << 20)).contains(&length) {
        return None;
    }
    file.seek(SeekFrom::Start(offset)).ok()?;
    let mut block = vec![0u8; length];
    file.read_exact(&mut block).ok()?;
    parse_raf_exposure_bias(&block)
}

fn parse_raf_exposure_bias(block: &[u8]) -> Option<f32> {
    let count = u32::from_be_bytes(block.get(..4)?.try_into().ok()?) as usize;
    let mut at = 4;
    for _ in 0..count.min(4096) {
        let tag = u16::from_be_bytes(block.get(at..at + 2)?.try_into().ok()?);
        let size = u16::from_be_bytes(block.get(at + 2..at + 4)?.try_into().ok()?) as usize;
        let value = block.get(at + 4..at + 4 + size)?;
        if tag == 0x9650 && size >= 4 {
            let numerator = i16::from_be_bytes([value[0], value[1]]) as f32;
            let denominator = u16::from_be_bytes([value[2], value[3]]) as f32;
            return (denominator > 0.0)
                .then(|| numerator / denominator)
                .filter(|bias| bias.abs() <= 8.0);
        }
        at += 4 + size;
    }
    None
}

#[derive(Default)]
struct DngTags {
    baseline: f32,
    gain_table_map: bool,
    profile_curve: Option<[f32; PROFILE_CURVE_SAMPLES]>,
    no_black_render: bool,
    unique_camera_model: String,
    /// Samsung and Apple name phones by model code (SM-S901E, iPhone13,3),
    /// which Camera Raw maps to its profiles internally (Galaxy S22, …).
    model_code_maker: bool,
    phone_defaults: bool,
}

const PROFILE_TONE_CURVE_TAG: u16 = 50940;
const DEFAULT_BLACK_RENDER_TAG: u16 = 51110;
const UNIQUE_CAMERA_MODEL_TAG: u16 = 50708;

/// UniqueCameraModel of every camera profile Camera Raw 18.7 ships (Adobe
/// Standard, Camera Matching, …), sorted.
const ADOBE_PROFILE_MODELS: &str = include_str!("adobe_profile_models.txt");

/// Whether Camera Raw has its own profile for a DNG's UniqueCameraModel
/// (exactly, or per camera module: "Google Pixel 6 Pro Rear Main Camera").
/// Phones Camera Raw renders with its own profile and its phone defaults
/// (`PHONE_WHITES`): iPhones (UniqueCameraModel "iPhone10,1 back camera"),
/// Pixels Adobe has a profile for, and Galaxy phones named by model code or
/// name. Not: Galaxy files whose UniqueCameraModel is a firmware string
/// (SM-G930F "D12LLJH03SM …") or carries a vendor suffix (SM-G920F), and the
/// Galaxy S10 (SM-G973F), which Camera Raw opens with its generic defaults.
fn camera_raw_phone_defaults(make: &str, unique_camera_model: &str) -> bool {
    let model = unique_camera_model.trim();
    if make.contains("APPLE") {
        model.starts_with("iPhone")
            && (model.ends_with(" back camera") || model.ends_with(" front camera"))
    } else if make.contains("GOOGLE") {
        model.contains("Pixel") && adobe_has_profile(model)
    } else if make.contains("SAMSUNG") {
        let code = model.strip_prefix("SAMSUNG-").unwrap_or(model);
        let is_code = code.strip_prefix("SM-").is_some_and(|rest| {
            let mut chars = rest.chars();
            chars.next().is_some_and(|c| c.is_ascii_uppercase())
                && rest.len() >= 4
                && rest[1..4].chars().all(|c| c.is_ascii_digit())
                && rest.chars().all(|c| c.is_ascii_alphanumeric())
        });
        (is_code && !code.starts_with("SM-G973")) || model.starts_with("Galaxy ")
    } else {
        false
    }
}

fn adobe_has_profile(unique_camera_model: &str) -> bool {
    let model = unique_camera_model.trim();
    !model.is_empty()
        && ADOBE_PROFILE_MODELS.lines().any(|line| {
            line == model
                || line
                    .strip_prefix(model)
                    .is_some_and(|rest| rest.starts_with(' ') && rest.ends_with(" Camera"))
        })
}

/// Samples a DNG ProfileToneCurve (x, y pairs in 0..1, linear) as display EV
/// every 0.25 scene EV from −12 EV.
pub fn sample_profile_curve(pairs: &[f32]) -> Option<[f32; PROFILE_CURVE_SAMPLES]> {
    if pairs.len() < 4 || !pairs.len().is_multiple_of(2) {
        return None;
    }
    let points: Vec<(f32, f32)> = pairs
        .as_chunks::<2>()
        .0
        .iter()
        .map(|p| (p[0], p[1]))
        .collect();
    let at = |x: f32| {
        let i = points
            .partition_point(|p| p.0 < x)
            .clamp(1, points.len() - 1);
        let (a, b) = (points[i - 1], points[i]);
        let t = if b.0 > a.0 {
            ((x - a.0) / (b.0 - a.0)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        a.1 + (b.1 - a.1) * t
    };
    let mut out = [0.0; PROFILE_CURVE_SAMPLES];
    for (i, value) in out.iter_mut().enumerate() {
        let x = 2f32.powf(-12.0 + 0.25 * i as f32);
        *value = at(x).max(1e-12).log2();
    }
    Some(out)
}

/// BaselineExposure (+ offset), maker, and the embedded profile pieces.
fn read_dng_tags(path: &str) -> Option<DngTags> {
    // The whole file, as the TIFF reader reads it, shared with the look's
    // other facts (`capture_info::read_for_metadata`).
    let bytes = crate::capture_info::read_for_metadata(path)?;
    let exif = exif::Reader::new()
        .read_from_container(&mut std::io::Cursor::new((*bytes).as_ref()))
        .ok()?;
    let make = exif
        .get_field(exif::Tag::Make, exif::In::PRIMARY)
        .map(|field| field.display_value().to_string().to_ascii_uppercase())
        .unwrap_or_default();
    let model_code_maker = make.contains("SAMSUNG") || make.contains("APPLE");
    let rational = |tag: u16| {
        exif.get_field(exif::Tag(exif::Context::Tiff, tag), exif::In::PRIMARY)
            .and_then(|field| match &field.value {
                exif::Value::SRational(values) => values.first().map(|v| v.to_f64() as f32),
                exif::Value::Rational(values) => values.first().map(|v| v.to_f64() as f32),
                _ => None,
            })
    };
    // A malformed rational (YI M1: 0/0) reads as NaN and rendered black.
    let finite = |value: Option<f32>| value.filter(|v| v.is_finite()).unwrap_or(0.0);
    let baseline =
        finite(rational(BASELINE_EXPOSURE_TAG)) + finite(rational(BASELINE_EXPOSURE_OFFSET_TAG));
    let profile_curve = exif
        .get_field(
            exif::Tag(exif::Context::Tiff, PROFILE_TONE_CURVE_TAG),
            exif::In::PRIMARY,
        )
        .and_then(|field| match &field.value {
            exif::Value::Float(values) => sample_profile_curve(values),
            _ => None,
        });
    let (gain_table_map, raw_no_black_render) = raw_ifd_tags(path);
    // DefaultBlackRender: 0 = Auto, 1 = None (IFD 0 or the raw IFD).
    let no_black_render = raw_no_black_render
        || exif
            .get_field(
                exif::Tag(exif::Context::Tiff, DEFAULT_BLACK_RENDER_TAG),
                exif::In::PRIMARY,
            )
            .and_then(|field| field.value.get_uint(0))
            == Some(1);
    let unique_camera_model = exif
        .get_field(
            exif::Tag(exif::Context::Tiff, UNIQUE_CAMERA_MODEL_TAG),
            exif::In::PRIMARY,
        )
        .and_then(|field| match &field.value {
            exif::Value::Ascii(values) => values
                .first()
                .map(|bytes| String::from_utf8_lossy(bytes).trim().to_string()),
            _ => None,
        })
        .unwrap_or_default();
    let phone_defaults = !gain_table_map && camera_raw_phone_defaults(&make, &unique_camera_model);
    let baseline = baseline
        + if phone_defaults && make.contains("APPLE") {
            IPHONE_OFFSET_EV
        } else {
            0.0
        };
    Some(DngTags {
        baseline,
        gain_table_map,
        phone_defaults,
        profile_curve,
        no_black_render,
        model_code_maker,
        unique_camera_model,
    })
}

/// Tags of a DNG's raw IFD (via rawler; kamadak-exif does not read
/// sub-IFDs): a ProfileGainTableMap Rawtonic can apply, and
/// DefaultBlackRender = None (ProRAW stores it there).
fn raw_ifd_tags(path: &str) -> (bool, bool) {
    let Some(source) = crate::capture_info::open_for_metadata(path) else {
        return (false, false);
    };
    let Ok(decoder) = rawler::get_decoder(&source) else {
        return (false, false);
    };
    let Ok(Some(ifd)) = decoder.ifd(rawler::decoders::WellKnownIFD::VirtualDngRawTags) else {
        return (false, false);
    };
    let gain_table_map = match ifd
        .get_entry(rawler::tags::DngTag::ProfileGainTableMap)
        .map(|entry| &entry.value)
    {
        Some(rawler::formats::tiff::Value::Undefined(data))
        | Some(rawler::formats::tiff::Value::Byte(data)) => {
            crate::dng_opcodes::parse_gain_table_map(data).is_some()
        }
        _ => false,
    };
    let no_black_render = matches!(
        decoder.ifd(rawler::decoders::WellKnownIFD::Raw),
        Ok(Some(raw)) if raw
            .get_entry(rawler::tags::DngTag::DefaultBlackRender)
            .is_some_and(|entry| entry.value.force_u32(0) == 1)
    );
    (gain_table_map, no_black_render)
}

#[cfg(test)]
mod adobe_check {
    /// Compares the table against Adobe DNG Converter's values: set
    /// `RAWTONIC_ADOBE_RESULTS` to a JSON-lines file with `file` (relative
    /// to `RAWTONIC_RAW_ROOT`), `BaselineExposure` and optional `raf_bias`
    /// per converted RAW, and the test prints every file off by more than
    /// 0.02 EV plus a summary (`RAWTONIC_PRINT_ALL` set: every file with
    /// camera and value, for export regression runs).
    #[test]
    #[ignore]
    fn compare_with_dng_converter_values() {
        let (Ok(results), Ok(root)) = (
            std::env::var("RAWTONIC_ADOBE_RESULTS"),
            std::env::var("RAWTONIC_RAW_ROOT"),
        ) else {
            return;
        };
        let text = std::fs::read_to_string(results).expect("results file");
        let (mut compared, mut exact, mut missing) = (0usize, 0usize, 0usize);
        let mut errors: Vec<(f32, String)> = Vec::new();
        for line in text.lines() {
            let Ok(row) = serde_json::from_str::<serde_json::Value>(line) else {
                continue;
            };
            let (Some(file), Some(adobe)) =
                (row["file"].as_str(), row["BaselineExposure"].as_f64())
            else {
                continue;
            };
            if file.to_ascii_lowercase().ends_with(".dng") {
                continue;
            }
            let path = format!("{root}/{file}");
            let bias = super::read_raf_exposure_bias(&path);
            // The current rules (render version 9: with the capture gain).
            let value = super::adobe_baseline_for_path(&path, bias).revised;
            if std::env::var_os("RAWTONIC_PRINT_ALL").is_some() {
                let camera = super::read_camera(&path);
                println!(
                    "ALL\t{file}\t{}\t{}\t{}",
                    camera.as_ref().map_or("", |c| c.0.as_str()),
                    camera.as_ref().map_or("", |c| c.1.as_str()),
                    value.map_or(String::from("-"), |v| format!("{v:.3}"))
                );
            }
            match value {
                None => {
                    missing += 1;
                    if std::env::var_os("RAWTONIC_PRINT_MISSING").is_some() {
                        println!("MISSING\t{file}\t{adobe:.2}");
                    }
                }
                Some(value) => {
                    compared += 1;
                    let error = value - adobe as f32;
                    if error.abs() <= 0.02 {
                        exact += 1;
                    } else {
                        errors.push((error, file.to_string()));
                    }
                }
            }
        }
        errors.sort_by(|a, b| b.0.abs().total_cmp(&a.0.abs()));
        for (error, file) in &errors {
            println!("{error:+.2}  {file}");
        }
        println!(
            "compared {compared}, within 0.02 EV {exact}, off {}, no table value {missing}",
            errors.len()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{BaseLook, base_look};
    use crate::image_processing::GlobalAdjustments;

    #[test]
    fn restoring_a_raw_replaces_the_base_look_of_its_embedded_preview() {
        use crate::capture_info::take_metadata_open_count;
        use crate::image_loader::{
            BaseImageOptions, load_base_image, note_preview_fallback, preview_fallback_reason,
        };
        use rawler::formats::tiff::writer::TiffWriter;
        use rawler::tags::ExifTag;
        use std::io::Cursor;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("restored.dng");
        let path_str = path.to_str().unwrap();
        // An embedded camera preview with the sensor data and baseline missing.
        let mut jpeg = Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(8, 8)
            .write_to(&mut jpeg, image::ImageFormat::Jpeg)
            .unwrap();
        let mut damaged = Cursor::new(Vec::new());
        let mut tiff = TiffWriter::new(&mut damaged).unwrap();
        let offset = tiff.write_data(jpeg.get_ref()).unwrap();
        let mut ifd = tiff.new_directory();
        ifd.add_tag(rawler::tags::TiffCommonTag::PhotometricInt, 32803_u16);
        ifd.add_tag(ExifTag::JPEGInterchangeFormat, offset);
        ifd.add_tag(
            ExifTag::JPEGInterchangeFormatLength,
            jpeg.get_ref().len() as u32,
        );
        tiff.build(ifd).unwrap();
        let damaged = damaged.into_inner();
        rawtonic_fs::atomic_write(&path, &damaged).unwrap();
        let (mmap, metadata) = crate::file_io::read_file_mapped_with_metadata(&path).unwrap();
        let held: crate::capture_info::SharedBuf = std::sync::Arc::new(mmap);
        super::decode_with_base_look(
            path_str,
            held.clone(),
            super::FileStamp::from_metadata(&metadata),
            || {
                load_base_image(
                    (*held).as_ref(),
                    path_str,
                    false,
                    &BaseImageOptions::default(),
                    None,
                )
            },
        )
        .unwrap();
        drop(held);
        assert!(preview_fallback_reason(path_str).is_some());
        assert!(!super::cache().lock().unwrap().contains_key(path_str));
        let mut global = GlobalAdjustments::default();
        take_metadata_open_count();
        super::apply_base_look(&mut global, path_str, None, None);
        assert_eq!(global.baseline_exposure, super::ADOBE_BASELINE_OFFSET_EV);
        assert_eq!(take_metadata_open_count(), 1);
        let mut repeated = GlobalAdjustments::default();
        super::apply_base_look(&mut repeated, path_str, None, None);
        assert_eq!(repeated.baseline_exposure, global.baseline_exposure);
        assert_eq!(take_metadata_open_count(), 0);

        let restored = rawtonic_rawdecode::fingerprint::synthetic::synthetic_dng();
        rawtonic_fs::atomic_write(&path, &restored).unwrap();
        assert_eq!(
            base_look(path_str).baseline_ev,
            0.5 + super::ADOBE_BASELINE_OFFSET_EV
        );
        assert_eq!(take_metadata_open_count(), 1);
        assert_eq!(
            base_look(path_str).baseline_ev,
            0.5 + super::ADOBE_BASELINE_OFFSET_EV
        );
        assert_eq!(take_metadata_open_count(), 0);
        note_preview_fallback(path_str, None);
    }

    #[cfg(unix)]
    #[test]
    fn replacing_a_cached_raw_with_the_same_size_and_time_invalidates_its_look() {
        use crate::capture_info::take_metadata_open_count;
        use rawtonic_rawdecode::fingerprint::synthetic::synthetic_dng;
        use std::io::Write;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("replaced.dng");
        let path_str = path.to_str().unwrap();
        let original = synthetic_dng();
        rawtonic_fs::atomic_write(&path, &original).unwrap();
        let metadata = std::fs::metadata(&path).unwrap();
        let modified = metadata.modified().unwrap();

        let (mmap, mapped_metadata) =
            crate::file_io::read_file_mapped_with_metadata(&path).unwrap();
        let stamp = super::FileStamp::from_metadata(&mapped_metadata);
        let held: crate::capture_info::SharedBuf = std::sync::Arc::new(mmap);
        take_metadata_open_count();
        let options = crate::image_loader::BaseImageOptions::default();
        super::decode_with_base_look(path_str, held.clone(), stamp, || {
            crate::image_loader::load_base_image((*held).as_ref(), path_str, true, &options, None)
        })
        .unwrap();
        assert_eq!(
            base_look(path_str).baseline_ev,
            0.5 + super::ADOBE_BASELINE_OFFSET_EV
        );
        assert_eq!(take_metadata_open_count(), 0, "no reopen after mapping");

        // Replace the directory entry while preserving size and modification time.
        let mut replacement = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        replacement.write_all(&vec![0; original.len()]).unwrap();
        replacement.as_file().set_modified(modified).unwrap();
        rawtonic_fs::replace_existing(replacement, &path, |_| true).unwrap();
        let now = std::fs::metadata(&path).unwrap();
        assert_eq!(now.len(), metadata.len());
        assert_eq!(now.modified().unwrap(), modified);
        // A decode finishing from the old mapping cannot prime the new file's look.
        super::decode_with_base_look(path_str, held, stamp, || Ok::<_, ()>(())).unwrap();
        assert_eq!(
            base_look(path_str).baseline_ev,
            super::ADOBE_BASELINE_OFFSET_EV
        );
        assert_eq!(take_metadata_open_count(), 1);
    }

    /// CRD5 review: the base look is read from the decode's buffer into the
    /// path's cache only after the sensor data decoded; a decode that fell
    /// back to the embedded preview (a damaged file) or failed leaves none.
    #[test]
    fn only_a_sensor_decode_reads_the_base_look_ahead() {
        use crate::image_loader::{PreviewFallback, note_preview_fallback};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("A.ARW");
        std::fs::write(&path, b"not a raw").unwrap();
        let stamp = super::FileStamp::read(&path).unwrap();
        let path = path.to_str().unwrap();
        let held: crate::capture_info::SharedBuf = std::sync::Arc::new(b"not a raw".to_vec());
        let cached = || super::cache().lock().unwrap().contains_key(path);
        let fell_back = super::decode_with_base_look(path, held.clone(), stamp, || {
            note_preview_fallback(path, Some(PreviewFallback::Other("damaged".into())));
            // A concurrent load clearing the reason cannot hide this fallback.
            std::thread::scope(|scope| {
                scope
                    .spawn(|| note_preview_fallback(path, None))
                    .join()
                    .unwrap();
            });
            Ok::<_, ()>(())
        });
        assert!(fell_back.is_ok() && !cached());
        let failed = super::decode_with_base_look(path, held.clone(), stamp, || Err::<(), _>(()));
        assert!(failed.is_err() && !cached());
        let decoded = super::decode_with_base_look(path, held, stamp, || {
            note_preview_fallback(path, None);
            Ok::<_, ()>(())
        });
        assert!(decoded.is_ok() && cached());
        super::cache().lock().unwrap().remove(path);
    }

    /// The measures of the decode rendered win over the last full decode's
    /// of the same file (another recipe's decode may have come since).
    #[test]
    fn the_decode_rendered_brings_its_own_measures() {
        let path = "/nonexistent/measures-test.NEF";
        crate::noise_level::record(path, 0.03);
        crate::image_key::record(path, [0.2, 0.7, 0.4]);
        let own = crate::image_loader::DecodeMeasures {
            noise_level: Some(0.01),
            block_noise_level: Some(0.008),
            image_key: Some([0.1, 0.6, 0.3]),
            airlight: Some(0.4),
        };
        let mut global = GlobalAdjustments::default();
        super::apply_base_look(&mut global, path, Some(&own), None);
        assert_eq!(
            (
                global.noise_level,
                global.image_key_low,
                global.image_key,
                global.image_key_median
            ),
            (0.01, 0.1, 0.6, 0.3)
        );
        // Without a decode (a preview): the last full decode's.
        let mut global = GlobalAdjustments::default();
        super::apply_base_look(&mut global, path, None, None);
        assert_eq!(
            (
                global.noise_level,
                global.image_key_low,
                global.image_key,
                global.image_key_median
            ),
            (0.03, 0.2, 0.7, 0.4)
        );
    }

    /// Luminance noise version 3 sets its filter by the decode's block
    /// level, older versions by the sample level (`luma_nr_noise` 0).
    #[test]
    fn luma_noise_version_3_takes_the_block_level() {
        let path = "/nonexistent/block-level-test.NEF";
        let own = crate::image_loader::DecodeMeasures {
            noise_level: Some(0.01),
            block_noise_level: Some(0.007),
            ..Default::default()
        };
        let render = |recipe: serde_json::Value, measures| {
            let mut global =
                crate::image_processing::get_all_adjustments_from_json(&recipe, true, None)
                    .uniforms
                    .global;
            super::apply_base_look(&mut global, path, measures, None);
            (
                global.noise_level,
                global.luma_nr_noise,
                global.luma_nr_level(),
            )
        };
        let v3 = serde_json::json!({"lumaNoiseVersion": 3});
        assert_eq!(render(v3.clone(), Some(&own)), (0.01, 0.007, 0.007));
        assert_eq!(
            render(serde_json::json!({"lumaNoiseVersion": 2}), Some(&own)),
            (0.01, 0.0, 0.01)
        );
        assert_eq!(render(serde_json::json!({}), Some(&own)), (0.01, 0.0, 0.01));
        // Unknown block level: the sample level.
        let no_blocks = crate::image_loader::DecodeMeasures {
            block_noise_level: None,
            ..own
        };
        assert_eq!(render(v3.clone(), Some(&no_blocks)), (0.01, 0.0, 0.01));
        // Without a decode: the last full decode's.
        crate::noise_level::record(path, 0.02);
        crate::noise_level::record_blocks(path, 0.015);
        assert_eq!(render(v3, None), (0.02, 0.015, 0.015));
    }

    /// A virtual copy (`<photo>?vc=<id>`, the path Develop and the browser
    /// render it under) develops with its photograph's base look, camera
    /// profile and measures: they are the source file's. With the copy's
    /// path read as a file name it had none, and a Fujifilm copy opened
    /// several stops darker than its photograph (report #22).
    #[test]
    fn a_virtual_copy_develops_with_its_photographs_base_look() {
        // The adjustments of a normal RAW recipe, not the all-zero default:
        // the RAW flag, a tone mapper and the diffraction request are set,
        // so what the base look restores on top of them is exercised.
        let recipe = serde_json::json!({
            "toneMapper": "agx",
            "exposure": 0.3,
            "diffractionCorrection": true,
        });
        let look = |path: &str| {
            let mut global =
                crate::image_processing::get_all_adjustments_from_json(&recipe, true, None).global;
            super::apply_base_look(&mut global, path, None, None);
            global
        };
        let none = look("/nonexistent/copy-test.jpg");
        for photo in [
            "/nonexistent/copy-test.RAF",
            "/nonexistent/copy-test.arw",
            "/nonexistent/copy-test.dng",
        ] {
            crate::noise_level::record(photo, 0.02);
            crate::source_facts::register(
                photo,
                crate::source_facts::SourceFacts {
                    diffraction_sigma: Some(1.2),
                    ..Default::default()
                },
            );
            let own = look(photo);
            assert_ne!(
                bytemuck::bytes_of(&own),
                bytemuck::bytes_of(&none),
                "{photo}"
            );
            assert_eq!(own.is_raw_image, 1, "{photo}");
            assert_ne!(own.tonemapper_mode, 0, "{photo}");
            assert!(own.sharpen_falloff[1] > 0.0, "{photo}: diffraction radius");
            assert_eq!(
                bytemuck::bytes_of(&look(&format!("{photo}?vc=0f1e2d"))),
                bytemuck::bytes_of(&own),
                "{photo}"
            );
        }
    }

    /// One failed read among good ones (EXPSRC1): the look would stay wrong
    /// for the next export of the unchanged file.
    #[cfg(unix)]
    #[test]
    fn a_look_with_a_failed_read_is_not_kept() {
        use super::{FileStamp, base_look_for_file, cache};
        let dir = tempfile::tempdir().unwrap();
        // A folder: it has a stamp, and reading it fails. Its bytes are held,
        // as when the whole file was read after the failure.
        let raw = dir.path().join("photo.raf");
        std::fs::create_dir(&raw).unwrap();
        let path = raw.to_str().unwrap();
        let stamp = FileStamp::read(&raw).unwrap();
        let bytes = std::sync::Arc::new(vec![0u8; 8]);
        crate::capture_info::with_held_source(path, bytes, || {
            assert!(
                rawtonic_fs::source_reads::complete(|| base_look_for_file(path, Some(stamp)))
                    .is_err()
            );
        });
        assert!(!cache().lock().unwrap().contains_key(path));
    }

    #[test]
    fn non_raw_and_unknown_files_have_no_baseline() {
        assert_eq!(base_look(""), BaseLook::NONE);
        assert_eq!(base_look("/nonexistent/photo.jpg"), BaseLook::NONE);
        // RAWs render with the Camera Raw look and neutral colour.
        let arw = base_look("/nonexistent/photo.arw");
        assert!(arw.camera_raw && arw.neutral_colour);
        assert_eq!(arw.baseline_ev, 0.72);
        // A DNG whose tags cannot be read gets the Adobe offset.
        let dng = base_look("/nonexistent/photo.dng");
        assert!(dng.camera_raw && dng.neutral_colour);
        assert_eq!(dng.baseline_ev, 0.41);
    }

    #[test]
    fn raf_exposure_bias_is_read_from_the_cfa_header() {
        // Two entries: an unrelated tag, then 0x9650 = -291/100 EV.
        let mut block = vec![0, 0, 0, 2];
        block.extend_from_slice(&[0x01, 0x00, 0x00, 0x04, 0x18, 0x42, 0x24, 0x00]);
        block.extend_from_slice(&[0x96, 0x50, 0x00, 0x04]);
        block.extend_from_slice(&(-291i16).to_be_bytes());
        block.extend_from_slice(&100u16.to_be_bytes());
        assert_eq!(super::parse_raf_exposure_bias(&block), Some(-2.91));
        assert_eq!(super::parse_raf_exposure_bias(&block[..12]), None);
    }

    #[test]
    fn profile_curve_is_sampled_in_log_log() {
        // Identity curve: display EV equals scene EV at every sample.
        let identity = super::sample_profile_curve(&[0.0, 0.0, 1.0, 1.0]).unwrap();
        for (i, value) in identity.iter().enumerate() {
            assert!(
                (value - (-12.0 + 0.25 * i as f32)).abs() < 1e-3,
                "{i}: {value}"
            );
        }
        assert!(super::sample_profile_curve(&[0.0, 0.0, 1.0]).is_none());
        // The curve reaches the shader only for the Camera Raw look.
        let look = BaseLook {
            baseline_ev: 0.0,
            camera_raw: true,
            neutral_colour: true,
            profile_curve: Some(identity),
            no_black_render: false,
            phone_defaults: false,
            capture_gain_ev: 0.0,
        };
        let mut global = GlobalAdjustments::default();
        global.tonemapper_mode = 2;
        look.apply(&mut global);
        assert_eq!(global.profile_curve[15][3], 1.0);
        assert!((global.profile_curve[12][0] - 0.0).abs() < 1e-3);
        let mut classic = GlobalAdjustments::default();
        look.apply(&mut classic);
        assert_eq!(classic.profile_curve[15][3], 0.0);
        assert_eq!(global.profile_curve[15][2], 0.0);
        // DefaultBlackRender = None turns the black ramp off.
        let unblacked = BaseLook {
            no_black_render: true,
            ..look
        };
        let mut global = GlobalAdjustments::default();
        global.tonemapper_mode = 2;
        unblacked.apply(&mut global);
        assert_eq!(global.profile_curve[15][2], 1.0);
    }

    #[test]
    fn the_capture_gain_counts_from_render_version_9() {
        let look = BaseLook {
            baseline_ev: 0.76,
            camera_raw: true,
            capture_gain_ev: -1.0,
            ..BaseLook::NONE
        };
        assert_eq!(look.baseline_for(8), 0.76);
        assert!((look.baseline_for(9) + 0.24).abs() < 1e-6);
        for (version, expected) in [(8, 0.76), (9, -0.24)] {
            let recipe = serde_json::json!({ "renderVersion": version, "exposure": 0.5 });
            let mut global =
                crate::image_processing::get_all_adjustments_from_json(&recipe, true, None).global;
            let exposure = global.exposure;
            look.apply(&mut global);
            assert!(
                (global.baseline_exposure - expected).abs() < 1e-6,
                "v{version}"
            );
            assert_eq!(global.exposure, exposure);
        }
    }

    #[test]
    fn the_scene_black_counts_from_render_version_10() {
        let look = BaseLook {
            camera_raw: true,
            neutral_colour: true,
            ..BaseLook::NONE
        };
        for (version, expected) in [(9, 0.0), (10, 1.0)] {
            let recipe = serde_json::json!({ "renderVersion": version });
            let mut global =
                crate::image_processing::get_all_adjustments_from_json(&recipe, true, None).global;
            global.tonemapper_mode = super::STANDARD_MODE;
            look.apply(&mut global);
            assert_eq!(global.profile_curve[15][0], expected, "v{version}");
        }
    }

    #[test]
    fn adobe_profile_models_cover_supported_dng_cameras() {
        assert!(super::adobe_has_profile("SIGMA fp"));
        assert!(super::adobe_has_profile("DJI FC9287"));
        assert!(super::adobe_has_profile("Google Pixel 6 Pro"));
        assert!(!super::adobe_has_profile("DJI Osmo Action"));
        assert!(!super::adobe_has_profile("sd Quattro"));
        assert!(!super::adobe_has_profile(""));
        assert!(!super::adobe_has_profile("SIGMA"));
    }

    #[test]
    fn phone_defaults_follow_camera_raw() {
        use super::camera_raw_phone_defaults as phone;
        assert!(phone("APPLE", "iPhone10,1 back camera"));
        assert!(phone("GOOGLE", "Google Pixel 6 Pro"));
        assert!(phone("SAMSUNG", "SM-G960F"));
        assert!(phone("SAMSUNG", "SAMSUNG-SM-G930A"));
        assert!(phone("SAMSUNG", "Galaxy S23 Ultra"));
        assert!(!phone("SAMSUNG", "SM-G973F"));
        assert!(!phone("SAMSUNG", "SM-G920F-samsung-samsung"));
        assert!(!phone("SAMSUNG", "D12LLJH03SM D12LLLC01GM."));
        assert!(!phone("SAMSUNG", "SAMSUNG GX20"));
        assert!(!phone("GOOGLE", "Google Pixel 3a"));
        assert!(!phone("HUAWEI", "ANE-LX1"));
    }

    #[test]
    fn camera_raw_look_only_replaces_the_standard_tone_mapper() {
        let look = BaseLook {
            baseline_ev: 0.94,
            camera_raw: true,
            neutral_colour: false,
            profile_curve: None,
            no_black_render: false,
            phone_defaults: false,
            capture_gain_ev: 0.0,
        };
        for (mode, expected) in [(0u32, 0u32), (1, 1), (2, 3)] {
            let mut global = GlobalAdjustments::default();
            global.tonemapper_mode = mode;
            look.apply(&mut global);
            assert_eq!(global.tonemapper_mode, expected);
            assert_eq!(global.baseline_exposure, 0.94);
            // Without neutral colour the flag stays 0 (colour stand-ins).
            assert_eq!(global.profile_curve[15][3], 0.0);
        }
        let neutral = BaseLook {
            neutral_colour: true,
            ..look
        };
        let mut global = GlobalAdjustments::default();
        global.tonemapper_mode = 2;
        neutral.apply(&mut global);
        assert_eq!(global.profile_curve[15][3], 2.0);
    }
}

#[cfg(test)]
mod capture_debug {
    /// Prints camera, ISO, Canon capture details and image shape of the
    /// files in `RAWTONIC_CAPTURE_FILES` (newline separated).
    #[test]
    #[ignore]
    fn print_capture_of_env_files() {
        let Ok(files) = std::env::var("RAWTONIC_CAPTURE_FILES") else {
            return;
        };
        for path in files.lines().filter(|p| !p.is_empty()) {
            let orientation = rawler::rawsource::RawSource::new(std::path::Path::new(path))
                .ok()
                .and_then(|source| {
                    let decoder = rawler::get_decoder(&source).ok()?;
                    decoder
                        .raw_metadata(&source, &rawler::decoders::RawDecodeParams::default())
                        .ok()
                        .map(|m| m.exif.orientation)
                });
            println!(
                "{path}: orientation {orientation:?} camera {:?} canon {:?} flags {:?} shape {:?} adobe {:?}",
                super::read_camera(path),
                crate::capture_info::read_canon(path),
                crate::capture_info::read_maker_flags(path),
                super::read_image_shape(path),
                super::adobe_baseline_for_path(path, None)
            );
        }
    }
}
