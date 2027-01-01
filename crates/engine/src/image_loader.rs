use crate::formats::{is_raw_file, unsupported_raw_format};
use crate::image_processing::{
    apply_orientation, apply_srgb_to_linear, remove_raw_artifacts_and_enhance,
};
use crate::mask_generation::{MaskDefinition, PhotoGeometry, SubMask, generate_mask_bitmap};
use anyhow::{Context, Result, anyhow, ensure};
use base64::{Engine as _, engine::general_purpose};
use exif::{Reader as ExifReader, Tag};
use image::{DynamicImage, GenericImageView, ImageReader, imageops};
use rawler::Orientation;
pub use rawtonic_rawdecode::black_bias::BlackLevels;
pub use rawtonic_rawdecode::dng_opcodes::WarpPlanes;
pub use rawtonic_rawdecode::highlight_reconstruction::HighlightRebuild;
pub use rawtonic_rawdecode::hot_pixels::DeadTest;
use rawtonic_rawdecode::mosaic_denoise::{MosaicDenoise, MosaicDenoiser, SensorDenoisers};
use rawtonic_rawdecode::raw_processing::SensorKind;
use rawtonic_recipe::geometry;
use rayon::prelude::*;
use serde::Deserialize;
use serde_json::Value;
use std::borrow::Cow;
use std::collections::HashMap;
use std::io::Cursor;
use std::panic;
use std::sync::Arc;
use std::sync::OnceLock;
use std::time::Instant;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PatchMaskInfo {
    id: String,
    name: String,
    #[serde(default)]
    invert: bool,
    #[serde(default)]
    sub_masks: Vec<SubMask>,
}

pub fn srgb_to_linear_lut() -> &'static [f32; 256] {
    static LUT: OnceLock<[f32; 256]> = OnceLock::new();
    LUT.get_or_init(|| {
        let mut lut = [0.0f32; 256];
        for (i, v) in lut.iter_mut().enumerate() {
            let x = i as f32 / 255.0;
            *v = if x <= 0.04045 {
                x / 12.92
            } else {
                ((x + 0.055) / 1.055).powf(2.4)
            };
        }
        lut
    })
}

pub use rawtonic_metadata::provenance::{
    AI_DENOISE_LATEST, ai_denoise_amount, has_generated_areas,
};

/// The AI Denoise version new edits get (`aiDenoiseVersion`; recipes
/// without the key are version 1): 6, which is version 5 on Bayer mosaics
/// (the mixed-precision model, in the model pack since pack-2026-10-18,
/// with the sensor's local means kept and a stronger slider 50,
/// `V5_SCALE_AT_50`) and denoises X-Trans mosaics with the X-Trans network
/// (`recipe_versions::XTRANS_AI_DENOISE_VERSION`).
pub const AI_DENOISE_VERSION: u8 = 6;

/// The model index of AI Denoise's Fast network (`AiDenoiseSettings::model`).
pub const FAST_AI_DENOISE_MODEL: usize = 2;
/// The model index of AI Denoise's X-Trans network (`AiDenoiseSettings::model_for`).
pub const XTRANS_AI_DENOISE_MODEL: usize = 3;
/// How many models AI Denoise has (`AiDenoiseSettings::model_for`).
pub const AI_DENOISE_MODELS: usize = 4;

/// How a recipe's AI Denoise develops the mosaic.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AiDenoiseSettings {
    /// `aiDenoiseVersion`: 1 blends the network's result by the slider; 2
    /// maps the slider to the noise the network is told about; both run the
    /// first (full-precision) model. 3 is 2's mapping on the faster
    /// mixed-precision model. 4 is 3 with the sensor's local means kept in
    /// the network's result (`sensor_means`): the same model and the same
    /// cached results. 5 is 4 with a stronger slider 50
    /// (`V5_SCALE_AT_50`). 6 is 5 on Bayer mosaics and denoises X-Trans
    /// ones with the X-Trans network at 5's slider mapping (`model_for`).
    /// Each version has one model per sensor, so a saved recipe renders the
    /// same whatever models are installed.
    pub version: u8,
    /// Share of the network's result kept (`MosaicDenoise::amount`).
    pub blend: f32,
    /// Noise the network is told about, relative to the photo's.
    pub noise_scale: f32,
    /// `aiDenoiseQuality` is `"fast"`: the Fast network instead of this
    /// version's MatchFilter model, with the version's slider mapping and
    /// sensor means (`AiDenoiseQuality`). X-Trans mosaics have one network
    /// and ignore it.
    pub fast: bool,
}

/// Noise scale of version 2 at slider 50, chosen so the effect there is
/// Camera Raw Denoise's at its default 50: on the six RawNIND scenes it was
/// fitted on flat-area noise 1.065 vs 1.06 and finest detail kept 0.894 vs
/// 0.901; on seven held-out scenes (ISO 6400–25600) a little stronger,
/// 1.16 vs 1.30 and 0.748 vs 0.778 (notes:
/// benchmark-results/ai-denoise-mac-2026-10-18).
const V2_SCALE_AT_50: f32 = 0.8;
/// Noise scale of version 2 at slider 100 (×1.25 the photo's: smoother,
/// for the noisiest files); 75 is the network as trained (scale 1).
const V2_SCALE_AT_100: f32 = 1.25;
/// Noise scale of version 5 at slider 50. Version 4's 0.8 had become
/// clearly weaker than Camera Raw 19.0 Denoise 50 (flat-area noise 2.1×
/// on ten RawNIND frames, ISO 6400–51200); 0.955 is the equal flat-noise
/// scale fitted on five of them (sharpening 0 and 40). On the five held
/// out: flat-area noise 1.43× / 1.20× Camera Raw's at sharpening 0 / 40
/// (version 4: 2.42× / 2.02×), lightness error 1.30× / 1.14× (1.71× /
/// 1.68×), finest detail kept 0.97× / 1.00× (notes:
/// benchmark-results/dnz1-2026-11-19). Slider 100 stays at
/// `V2_SCALE_AT_100`, about Capture One Enhanced Denoise 50's strength.
const V5_SCALE_AT_50: f32 = 0.955;

/// The recipe's AI Denoise, or `None` when it is off (`ai_denoise_amount`).
/// Version 2: up to 50 the slider blends in the network's result at
/// `V2_SCALE_AT_50` (version 5: `V5_SCALE_AT_50`; at 50 fully), above 50
/// the full result at a noise scale growing geometrically to
/// `V2_SCALE_AT_100`. A noise scale below 1
/// keeps more fine detail than blending at the same flat-area noise.
pub fn ai_denoise_settings(adjustments: &Value) -> Option<AiDenoiseSettings> {
    let amount = ai_denoise_amount(adjustments);
    if amount <= 0.0 {
        return None;
    }
    let version = crate::recipe_versions::AiDenoiseVersion::of(adjustments);
    let fast = crate::recipe_versions::AiDenoiseQuality::of(adjustments).is_fast();
    let blend_only = version.blend_only();
    let at_50 = if version.stronger_50() {
        V5_SCALE_AT_50
    } else {
        V2_SCALE_AT_50
    };
    let version = version.get();
    Some(if blend_only {
        AiDenoiseSettings {
            version,
            blend: amount,
            noise_scale: 1.0,
            fast,
        }
    } else if amount <= 0.5 {
        AiDenoiseSettings {
            version,
            blend: amount / 0.5,
            noise_scale: at_50,
            fast,
        }
    } else {
        let t = (amount - 0.5) / 0.5;
        AiDenoiseSettings {
            version,
            blend: 1.0,
            noise_scale: at_50 * (V2_SCALE_AT_100 / at_50).powf(t),
            fast,
        }
    })
}

impl AiDenoiseSettings {
    /// The model this recipe runs: 0 the first package (`nlmf_coreml_*`,
    /// the ONNX model elsewhere), 1 the mixed-precision package (version 3),
    /// `FAST_AI_DENOISE_MODEL` the Fast network (`fast`, any version).
    /// Version 2 stays on the first package: between its introduction and
    /// this split the model pack never carried the mixed package, so the
    /// app rendered every version 2 edit with the first one (the macOS CLI
    /// refused such recipes instead).
    pub fn model(&self) -> usize {
        if self.fast {
            return FAST_AI_DENOISE_MODEL;
        }
        usize::from(
            crate::recipe_versions::AiDenoiseVersion::from_raw(self.version).mixed_precision(),
        )
    }

    /// The model or models needed for this source. Unknown sensors need both
    /// networks for version 6 so a queued export can retry after reconnecting.
    pub fn models_for_source(
        &self,
        source: &std::path::Path,
    ) -> impl Iterator<Item = usize> + use<> {
        self.models_for_sensor(self.sensor_for_source(source))
            .into_iter()
            .flatten()
    }

    /// Only recipes that can denoise X-Trans need to probe the file.
    pub fn sensor_for_source(&self, source: &std::path::Path) -> SensorKind {
        if self.denoises_xtrans() {
            rawtonic_rawdecode::raw_processing::sensor_kind_at(source)
        } else {
            SensorKind::Unknown
        }
    }

    /// Version 6 may need both models until the source can be read. Older
    /// versions always keep their existing Bayer model selection.
    pub fn models_for_sensor(&self, sensor: SensorKind) -> [Option<usize>; 2] {
        match (self.denoises_xtrans(), sensor) {
            (true, SensorKind::XTrans) => [Some(XTRANS_AI_DENOISE_MODEL), None],
            (true, SensorKind::Unknown) => [Some(self.model()), Some(XTRANS_AI_DENOISE_MODEL)],
            _ => [Some(self.model()), None],
        }
    }

    /// Build the decode option from whichever required models are available.
    /// With an unknown sensor, the decoded mosaic chooses the branch.
    pub fn mosaic_denoise_for(
        &self,
        sensor: SensorKind,
        mut lookup: impl FnMut(usize) -> Option<std::sync::Arc<dyn MosaicDenoiser>>,
    ) -> Option<MosaicDenoise> {
        let [primary, secondary] = self.models_for_sensor(sensor);
        let first = lookup(primary?);
        let denoiser = match secondary {
            Some(model) => {
                let xtrans = lookup(model);
                if first.is_none() && xtrans.is_none() {
                    return None;
                }
                std::sync::Arc::new(SensorDenoisers {
                    bayer: first,
                    xtrans,
                })
            }
            None => first?,
        };
        Some(self.mosaic_denoise(denoiser))
    }

    /// Whether this version denoises X-Trans mosaics (from version 6).
    pub fn denoises_xtrans(&self) -> bool {
        crate::recipe_versions::AiDenoiseVersion::from_raw(self.version).xtrans()
    }

    /// Whether the network's result keeps the sensor's local means (from
    /// version 4). Before, AI Denoise darkened and tinted deep shadows at
    /// high ISO more than the photo without it: on the RawNIND pairs of
    /// notes benchmark-results/aid-ai-denoise-shadows-2026-11-11/ the
    /// colour cast of flat deep shadows at ISO 12800 and above was 1.58
    /// with it against 0.70 without.
    pub fn sensor_means(&self) -> bool {
        crate::recipe_versions::AiDenoiseVersion::from_raw(self.version).sensor_means()
    }

    /// The decoder's option for `denoiser` (this version's model; from
    /// version 6 an X-Trans mosaic needs the X-Trans network).
    pub fn mosaic_denoise(
        &self,
        denoiser: std::sync::Arc<dyn rawtonic_rawdecode::mosaic_denoise::MosaicDenoiser>,
    ) -> rawtonic_rawdecode::mosaic_denoise::MosaicDenoise {
        rawtonic_rawdecode::mosaic_denoise::MosaicDenoise::new(denoiser, self.blend)
            .with_noise_scale(self.noise_scale)
            .with_sensor_means(self.sensor_means())
            .with_xtrans_required(self.denoises_xtrans())
    }
}

/// How a source is developed into the base image: the RAW develop and
/// preprocessing settings (the app reads them from its preferences).
#[derive(Clone, Debug)]
pub struct BaseImageOptions {
    pub linear_mode: String,
    pub color_nr_amount: f32,
    pub sharpening_amount: f32,
    pub apply_to_non_raws: bool,
    /// AI denoising of the Bayer mosaic (full developments only); set per
    /// photo by the caller.
    pub mosaic_denoise: Option<rawtonic_rawdecode::mosaic_denoise::MosaicDenoise>,
    /// Receives a draft of a full RAW development before demosaicing
    /// (raw_processing::develop_raw_image); set per photo by the
    /// editor for a photograph without a stored preview.
    pub draft: Option<Arc<rawtonic_rawdecode::raw_processing::DraftSink>>,
    /// The test for dead photosites (`DecodeVariant::dead_test`).
    pub dead_test: DeadTest,
    /// The frame version developed (`DecodeVariant::frame`).
    pub frame: u32,
    /// The black handling (`DecodeVariant::black`).
    pub black: BlackLevels,
    /// How clipped colours are rebuilt (`DecodeVariant::highlights`).
    pub highlights: HighlightRebuild,
    /// The planes a DNG lens warp moves (`DecodeVariant::warp_planes`).
    pub warp_planes: WarpPlanes,
    /// Develop RAWs in non-negative sensor-linear camera RGB (`DecodeVariant::raw_transmission`)
    /// for active film negative conversions.
    pub raw_transmission: bool,
}

/// What a recipe asks of the RAW decode beyond the app's preferences. Bases
/// decoded for different variants never stand in for each other.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct DecodeVariant {
    /// The multi-scale colour noise filter (`color_noise::multiscale`): no
    /// decode-time chroma clean-up.
    pub multiscale: bool,
    /// How dead photosites are found (hot_pixels.rs): `DeadTest::Adjacent`
    /// from `renderVersion` 3, so thin dark lines keep their colour;
    /// `DeadTest::Isolated` (hot ones too) from 15, so sharp stars and thin
    /// lines keep their samples; `DeadTest::IsolatedTexture` from 16, so
    /// dead ones in busy texture are found too; `DeadTest::IsolatedBlack`
    /// from 17, so dead ones at black in dark texture are found too where
    /// the estimated noise allows, and dead ones take their neighbours'
    /// colour; `DeadTest::IsolatedCross` from 18, with a looser line guard
    /// at black and green ones taking the other colours' ratio;
    /// `DeadTest::IsolatedMedian` from 19, dead ones taking the median of
    /// three repairs.
    pub dead_test: DeadTest,
    /// The frame developed (`source_frame`): the recipe's
    /// `sourceFrameVersion`, as the oldest version that frames this file
    /// alike (`source_frame::effective`), so 0 on every file no frame
    /// version changes.
    pub frame: u32,
    /// The black handling (black_bias.rs): `BlackLevels::Unbiased` from
    /// `renderVersion` 8, so lifted high-ISO shadows keep their level and
    /// colour, `BlackLevels::UnbiasedBorder` from 11, `BlackLevels::UnbiasedWide`
    /// from 26.
    pub black: BlackLevels,
    /// How clipped colours are rebuilt (highlight_reconstruction.rs):
    /// `HighlightRebuild::Ratios` from `renderVersion` 9, so large partly
    /// clipped areas keep their colour and brightness.
    pub highlights: HighlightRebuild,
    /// The planes a DNG's embedded lens warp (WarpRectilinear) moves
    /// (dng_opcodes.rs): `WarpPlanes::Camera` from `renderVersion` 14, so
    /// its lateral chromatic aberration correction acts on the camera
    /// colours as the DNG specification defines it.
    pub warp_planes: WarpPlanes,
    /// Non-negative sensor-linear camera RGB before WB, camera matrix,
    /// highlight reconstruction and gamut clipping: used for active RAW film
    /// negatives (`negative::is_active`).
    pub raw_transmission: bool,
}

/// The render version from which dead photosites must also be darker than
/// their adjacent samples of the other colours (`DeadTest::Adjacent`).
pub const DEAD_TEST_RENDER_VERSION: u64 = 3;

/// The render version from which hot and dead photosites are found by
/// their isolation from the 5 × 5 neighbourhood (`DeadTest::Isolated`,
/// RapidRAW v1.7.1's test; notes: benchmark-results/hot1-2026-11-22/).
pub const ISOLATED_DEFECT_RENDER_VERSION: u64 = 15;

/// The render version from which the isolation test also repairs dead
/// photosites in busy texture (`DeadTest::IsolatedTexture`; notes:
/// benchmark-results/hot2-2026-11-23/).
pub const TEXTURE_DEAD_RENDER_VERSION: u64 = 16;

/// The render version from which dead photosites at black in dark texture
/// are repaired too where their neighbours stand clear of the photo's noise
/// (elsewhere the texture rule decides as in 16), and dead photosites take
/// the colour ratio of their neighbours (`DeadTest::IsolatedBlack`; notes:
/// benchmark-results/hot3-2026-11-23/).
pub const BLACK_DEAD_RENDER_VERSION: u64 = 17;

/// The render version from which the rule for dead photosites at black
/// allows other samples down to 0.5 (not 0.6) of their own same-colour
/// median within two pixels, and a dead green photosite takes its green
/// neighbours' ratio to the other colours around them
/// (`DeadTest::IsolatedCross`; notes: benchmark-results/hot4-2026-11-24/).
pub const CROSS_DEAD_RENDER_VERSION: u64 = 18;

/// The render version from which a dead photosite takes the median of three
/// repairs: renderVersion 18's colour ratio, the ratio of the same-colour
/// neighbours whose other colours lie nearest its own, and the colour
/// difference along the smoothest direction (`DeadTest::IsolatedMedian`;
/// notes: benchmark-results/hot5-2026-11-24/).
pub const MEDIAN_DEAD_RENDER_VERSION: u64 = 19;

/// The render version from which RAW shadows keep the means of their
/// samples through the black clip and the demosaic, and a decoder's black
/// level that the masked border contradicts is replaced
/// (`BlackLevels::Unbiased`; notes:
/// benchmark-results/hc-highlight-clip-2026-10-30/).
pub const BLACK_RENDER_VERSION: u64 = 8;

/// The render version from which the masked border's black replaces a
/// decoder's that spreads over the 2 × 2 positions more than
/// `black_bias::BORDER_NOISE` levels beyond the border's
/// (`BlackLevels::UnbiasedBorder`; notes:
/// benchmark-results/cb-channel-black-2026-11-01/).
pub const BORDER_BLACK_RENDER_VERSION: u64 = 11;

/// The render version from which RAW shadows keep their means over 13 × 13
/// blocks instead of 3 × 3 (`BlackLevels::UnbiasedWide`; notes:
/// benchmark-results/blkb1-2026-11-29/).
pub const WIDE_BLACK_RENDER_VERSION: u64 = 26;

/// The render version from which clipped colours inside larger partly
/// clipped areas are rebuilt from colour ratios measured away from the clip
/// (`HighlightRebuild::Ratios`; notes:
/// benchmark-results/hl-partial-clip-2026-10-31/).
pub const HIGHLIGHT_RENDER_VERSION: u64 = 9;

/// The render version from which a DNG's embedded lens warp moves each
/// camera plane by its own coefficients (`WarpPlanes::Camera`; notes:
/// benchmark-results/dpw1-2026-11-20/). Pixels change only on DNGs whose
/// warp has different coefficients per plane.
pub const CAMERA_PLANE_WARP_RENDER_VERSION: u64 = 14;

/// The decode variant of the recipe rendered on the source file at
/// `source` (a never-edited one renders as a new edit,
/// `image_processing::apply_render_default`).
pub fn decode_variant(adjustments: &Value, source: &str) -> DecodeVariant {
    let is_raw = crate::formats::is_raw_file(source);
    let frame = if is_raw {
        crate::source_frame::effective(source, crate::source_frame::requested(adjustments))
    } else {
        0
    };
    decode_variant_for_frame(adjustments, source, frame)
}

/// Whether the recipes `a` and `b`, rendered on the file at `source`,
/// decode alike (their `decode_variant`s are equal). The frame is the one
/// part of a variant read from the file, and only as the version each
/// recipe asks for (`source_frame::requested`): recipes asking for the same
/// version get the same frame, so the file is read only when they ask for
/// different ones. A never-edited photograph's proxy check (both
/// recipes new) reads nothing (CRD4).
pub fn decode_alike(a: &Value, b: &Value, source: &str) -> bool {
    if crate::source_frame::requested(a) == crate::source_frame::requested(b) {
        return decode_variant_for_frame(a, source, 0) == decode_variant_for_frame(b, source, 0);
    }
    decode_variant(a, source) == decode_variant(b, source)
}

/// Whether `source` may be a DNG, the one format whose files carry lens
/// opcodes (`DecodeVariant::warp_planes`): a `.dng`, or a TIFF the RAW path
/// takes by its content (`formats::is_raw_file`; a DNG renamed `.tif`).
pub fn may_hold_dng_opcodes(source: &str) -> bool {
    let extension = std::path::Path::new(source)
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or("");
    extension.eq_ignore_ascii_case("dng")
        || (crate::formats::is_tiff_extension(extension) && crate::formats::is_raw_file(source))
}

/// The decode settings of the recipe rendered on the source file at
/// `source`, with its frame already known by the caller (no file reads).
pub fn decode_variant_for_frame(adjustments: &Value, source: &str, frame: u32) -> DecodeVariant {
    let is_raw = crate::formats::is_raw_file(source);
    let render = crate::recipe_versions::RenderVersion::effective(adjustments);
    DecodeVariant {
        multiscale: crate::recipe_versions::ColorNoiseVersion::of(adjustments, is_raw).multiscale(),
        dead_test: if render.median_dead_test() {
            DeadTest::IsolatedMedian
        } else if render.cross_dead_test() {
            DeadTest::IsolatedCross
        } else if render.black_dead_test() {
            DeadTest::IsolatedBlack
        } else if render.texture_dead_test() {
            DeadTest::IsolatedTexture
        } else if render.isolated_defect_test() {
            DeadTest::Isolated
        } else if render.adjacent_dead_test() {
            DeadTest::Adjacent
        } else {
            DeadTest::SameColour
        },
        frame,
        black: if render.wide_black() {
            BlackLevels::UnbiasedWide
        } else if render.border_black() {
            BlackLevels::UnbiasedBorder
        } else if render.unbiased_black() {
            BlackLevels::Unbiased
        } else {
            BlackLevels::Clipped
        },
        highlights: if render.highlight_rebuild() {
            HighlightRebuild::Ratios
        } else {
            HighlightRebuild::Offsets
        },
        // Other formats carry no lens opcodes: both develop alike, so they
        // keep one variant (no new decode, cache or preview for them).
        warp_planes: if render.camera_plane_warp() && may_hold_dng_opcodes(source) {
            WarpPlanes::Camera
        } else {
            WarpPlanes::Output
        },
        raw_transmission: is_raw && crate::negative::is_active(adjustments),
    }
}

impl BaseImageOptions {
    /// From the preference values (unset ones take their defaults); the
    /// colour noise slider maps to the filter amount here.
    pub fn from_preferences(
        linear_raw_mode: String,
        raw_preprocessing_color_nr: Option<f32>,
        raw_preprocessing_sharpening: Option<f32>,
        apply_preprocessing_to_non_raws: Option<bool>,
    ) -> Self {
        let linear_mode = linear_raw_mode;
        let color_nr_setting = raw_preprocessing_color_nr.unwrap_or(0.5);
        let color_nr_amount = if color_nr_setting <= 0.0 {
            0.0
        } else {
            let x = color_nr_setting.clamp(0.01, 1.0);
            (12.0 / x - 10.0).max(0.1)
        };
        let sharpening_amount = raw_preprocessing_sharpening.unwrap_or(0.35);
        let apply_to_non_raws = apply_preprocessing_to_non_raws.unwrap_or(false);
        Self {
            linear_mode,
            color_nr_amount,
            sharpening_amount,
            apply_to_non_raws,
            mosaic_denoise: None,
            draft: None,
            dead_test: DeadTest::SameColour,
            frame: 0,
            black: BlackLevels::Clipped,
            highlights: HighlightRebuild::Offsets,
            warp_planes: WarpPlanes::Output,
            raw_transmission: false,
        }
    }

    /// The options for a photo whose recipe develops colour noise with
    /// `multiscale` (`color_noise::multiscale`): the multi-scale filter
    /// measures and removes colour noise itself, so the decode-time chroma
    /// clean-up (which blurs colour edges over about 4.5 px before it) is
    /// skipped; sharpening stays. The old filter keeps the clean-up.
    pub fn for_color_noise(mut self, multiscale: bool) -> Self {
        if multiscale {
            self.color_nr_amount = 0.0;
        }
        self
    }

    /// The options for a photo whose recipe asks for `variant`: its colour
    /// noise filter (`for_color_noise`), its test for dead photosites, its
    /// frame, its black handling and its highlight rebuild.
    pub fn for_variant(mut self, variant: DecodeVariant) -> Self {
        self.dead_test = variant.dead_test;
        self.frame = variant.frame;
        self.black = variant.black;
        self.highlights = variant.highlights;
        self.warp_planes = variant.warp_planes;
        self.raw_transmission = variant.raw_transmission;
        self.for_color_noise(variant.multiscale)
    }

    /// `for_variant` with the decisions taken from the recipe rendered on
    /// the source file at `source`.
    pub fn for_recipe(self, adjustments: &Value, source: &str) -> Self {
        self.for_variant(decode_variant(adjustments, source))
    }
}

impl Default for BaseImageOptions {
    /// The app's default preferences.
    fn default() -> Self {
        Self::from_preferences("auto".to_string(), Some(0.5), Some(0.35), Some(false))
    }
}

/// What renders read from a full RAW decode besides its pixels
/// (`baseline_exposure::apply_base_look`): its noise level and image key,
/// measured on it before the decode-time clean-up. They belong to those
/// pixels: decodes of one file for different recipes (AI Denoise, colour
/// noise filter) measure differently, so they travel with the decode
/// (decoded-image cache, the open source, export sources, preview proxies)
/// instead of being looked up by path.
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DecodeMeasures {
    pub noise_level: Option<f32>,
    /// The noise level from the flattest blocks (`noise_level::measure_blocks`)
    /// for luminance noise version 3.
    pub block_noise_level: Option<f32>,
    pub image_key: Option<crate::image_key::ImageKey>,
    /// Airlight level (airlight.rs) for lowered Dehaze version 3.
    pub airlight: Option<f32>,
}

impl DecodeMeasures {
    /// Measures a full decode, in parallel, with the results of serial
    /// measures (rawdecode's measures_reference).
    pub fn of(image: &DynamicImage) -> Self {
        #[cfg(feature = "performance-profiling")]
        let _stage = crate::performance::PerformanceStage::new("decode_measures");
        let (((noise_level, airlight), block_noise_level), image_key) = rayon::join(
            || {
                rayon::join(
                    || crate::airlight::with_noise_level(image),
                    || crate::noise_level::measure_blocks(image),
                )
            },
            || crate::image_key::measure(image),
        );
        Self {
            noise_level,
            block_noise_level,
            image_key,
            airlight,
        }
    }

    /// Records them as the last of `path` (read where no decode is at hand).
    fn record(&self, path: &str) {
        if let Some(level) = self.noise_level {
            crate::noise_level::record(path, level);
            log::info!("Noise level for '{path}': {level:.5}");
        }
        if let Some(level) = self.block_noise_level {
            crate::noise_level::record_blocks(path, level);
            log::info!("Block noise level for '{path}': {level:.5}");
        }
        if let Some(key) = self.image_key {
            crate::image_key::record(path, key);
            log::info!("Image key for '{path}': {key:?}");
        }
        if let Some(level) = self.airlight {
            crate::airlight::record(path, level);
            log::info!("Airlight for '{path}': {level:.5}");
        }
    }
}

/// The base image of a source file: a RAW developed (embedded preview only
/// as a recorded fallback), any other format decoded and oriented.
pub fn load_base_image(
    bytes: &[u8],
    path_for_ext_check: &str,
    use_fast_raw_dev: bool,
    options: &BaseImageOptions,
    cancel_token: Option<rawtonic_runtime::CancelToken>,
) -> Result<DynamicImage> {
    load_base_image_measured(
        bytes,
        path_for_ext_check,
        use_fast_raw_dev,
        options,
        cancel_token,
    )
    .map(|(image, _)| image)
}

/// `load_base_image` with the measures of a full RAW decode (None for
/// fast developments, embedded-preview fallbacks and other formats).
pub fn load_base_image_measured(
    bytes: &[u8],
    path_for_ext_check: &str,
    use_fast_raw_dev: bool,
    options: &BaseImageOptions,
    cancel_token: Option<rawtonic_runtime::CancelToken>,
) -> Result<(DynamicImage, Option<DecodeMeasures>)> {
    let BaseImageOptions {
        linear_mode,
        color_nr_amount,
        sharpening_amount,
        apply_to_non_raws,
        mosaic_denoise,
        draft,
        dead_test,
        frame,
        black,
        highlights,
        warp_planes,
        raw_transmission,
    } = options.clone();
    if is_raw_file(path_for_ext_check) {
        let cancelled = cancel_token
            .clone()
            .map(|token| move || token.is_cancelled());
        // The denoiser is only read; a panic leaves nothing half-updated.
        match panic::catch_unwind(panic::AssertUnwindSafe(move || {
            ensure_raw_format_supported(path_for_ext_check)?;
            crate::raw_processing::develop_raw_image(
                bytes,
                &rawtonic_rawdecode::raw_processing::DecodeOptions {
                    fast_demosaic: use_fast_raw_dev,
                    linear_mode: linear_mode.into(),
                    cancel_token,
                    denoise: mosaic_denoise.as_ref().filter(|_| !use_fast_raw_dev),
                    draft: draft.as_deref().filter(|_| !raw_transmission),
                    dead_test,
                    frame_version: frame,
                    black,
                    highlights,
                    warp_planes,
                    raw_transmission,
                },
            )
        })) {
            Ok(Ok(mut image)) => {
                // Transmission decodes hold the negative scan; measures of a
                // negative belong to its converted positive (`negative::positive_measures`).
                let measures = (!use_fast_raw_dev && !raw_transmission).then(|| {
                    let measures = DecodeMeasures::of(&image);
                    measures.record(path_for_ext_check);
                    measures
                });
                if cancelled.as_ref().is_some_and(|cancelled| cancelled()) {
                    return Err(anyhow!("Load cancelled"));
                }
                if !use_fast_raw_dev
                    && !raw_transmission
                    && (color_nr_amount > 0.0 || sharpening_amount > 0.0)
                {
                    let start = Instant::now();
                    {
                        #[cfg(feature = "performance-profiling")]
                        let _stage = crate::performance::PerformanceStage::new("raw_preprocess");
                        remove_raw_artifacts_and_enhance(
                            &mut image,
                            color_nr_amount,
                            sharpening_amount,
                        );
                    }
                    let duration = start.elapsed();
                    log::info!(
                        "Raw enhancing for '{}' took {:?}",
                        path_for_ext_check,
                        duration
                    );
                }
                // Fast developments run in parallel thumbnail workers; a
                // forced release there would make them fault pages repeatedly.
                if !use_fast_raw_dev {
                    crate::allocator::release_freed_memory();
                    note_preview_fallback(path_for_ext_check, None);
                }
                Ok((image, measures))
            }
            Ok(Err(e)) => {
                let classified = classify_raw_develop_error(path_for_ext_check, e);

                if ends_the_load(&classified) {
                    return Err(classified);
                }

                log::warn!(
                    "Error developing RAW file '{}': {}",
                    path_for_ext_check,
                    classified
                );
                // A negative's decode has no embedded-preview fallback, as in
                // `load_base_image_transmission` (review NG2B r2).
                if raw_transmission {
                    return Err(classified.context(NO_TRANSMISSION));
                }
                if let Some(preview) = safe_embedded_preview_fallback(bytes, path_for_ext_check) {
                    log::warn!(
                        "Using embedded preview fallback for '{}' ({}x{})",
                        path_for_ext_check,
                        preview.width(),
                        preview.height()
                    );
                    let reason = if is_nikon_high_efficiency(&classified) {
                        PreviewFallback::UnsupportedNikonHighEfficiency
                    } else {
                        PreviewFallback::Other(classified.to_string())
                    };
                    note_preview_fallback(path_for_ext_check, Some(reason));

                    return Ok((linearize_embedded_preview(preview), None));
                }
                Err(classified)
            }
            Err(_) => {
                log::error!("Panic while processing RAW file: {}", path_for_ext_check);
                if raw_transmission {
                    return Err(anyhow!(
                        "{NO_TRANSMISSION}: the RAW decoder failed on {}",
                        path_for_ext_check
                    ));
                }
                if let Some(preview) = safe_embedded_preview_fallback(bytes, path_for_ext_check) {
                    log::warn!(
                        "Using embedded preview fallback for '{}' after RAW decoder panic ({}x{})",
                        path_for_ext_check,
                        preview.width(),
                        preview.height()
                    );
                    note_preview_fallback(
                        path_for_ext_check,
                        Some(PreviewFallback::Other("the RAW decoder panicked".into())),
                    );

                    return Ok((linearize_embedded_preview(preview), None));
                }
                Err(anyhow!(
                    "Failed to process RAW file: {}",
                    path_for_ext_check
                ))
            }
        }
    } else {
        let mut image = load_image_with_orientation(bytes, cancel_token)?;

        if apply_to_non_raws
            && !use_fast_raw_dev
            && (color_nr_amount > 0.0 || sharpening_amount > 0.0)
        {
            let start = Instant::now();
            remove_raw_artifacts_and_enhance(&mut image, color_nr_amount, sharpening_amount);
            let duration = start.elapsed();
            log::info!(
                "Enhancing non-RAW '{}' took {:?}",
                path_for_ext_check,
                duration
            );
        }

        Ok((image, None))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreviewFallback {
    UnsupportedNikonHighEfficiency,
    Other(String),
}

pub fn is_nikon_high_efficiency(error: &anyhow::Error) -> bool {
    matches!(
        error.downcast_ref::<rawler::RawlerError>(),
        Some(rawler::RawlerError::UnsupportedNikonHighEfficiency)
    )
}

fn preview_fallbacks() -> &'static std::sync::Mutex<HashMap<String, PreviewFallback>> {
    static FALLBACKS: OnceLock<std::sync::Mutex<HashMap<String, PreviewFallback>>> =
        OnceLock::new();
    FALLBACKS.get_or_init(Default::default)
}

thread_local! {
    static DECODE_USED_PREVIEW: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Observe the fallback of this synchronous decode even when other threads
/// are decoding the same file. The call returning the fallback pixels must
/// also call `note_preview_fallback` on this thread.
pub(crate) fn observe_preview_fallback<T>(decode: impl FnOnce() -> T) -> (T, bool) {
    struct Restore(Option<bool>);
    impl Drop for Restore {
        fn drop(&mut self) {
            DECODE_USED_PREVIEW.with(|used| {
                used.set(self.0.map(|previous| previous || used.get() == Some(true)));
            });
        }
    }
    let _restore = Restore(DECODE_USED_PREVIEW.with(|used| used.replace(Some(false))));
    let decoded = decode();
    (
        decoded,
        DECODE_USED_PREVIEW.with(|used| used.get() == Some(true)),
    )
}

/// Records whether the last full load of a RAW used its embedded preview
/// (with the decode error) or developed the sensor data.
pub fn note_preview_fallback(path: &str, reason: Option<PreviewFallback>) {
    if reason.is_some() {
        DECODE_USED_PREVIEW.with(|used| {
            if used.get().is_some() {
                used.set(Some(true));
            }
        });
    }
    let mut fallbacks = preview_fallbacks()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    match reason {
        Some(reason) => {
            fallbacks.insert(path.to_string(), reason);
        }
        None => {
            fallbacks.remove(path);
        }
    }
}

/// Exports must develop the RAW itself: an embedded camera JPEG shown while
/// browsing is not a development and must not be written as one.
pub fn ensure_raw_developed(path: &str) -> Result<()> {
    let fallbacks = preview_fallbacks()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    match fallbacks.get(path) {
        Some(PreviewFallback::UnsupportedNikonHighEfficiency) => {
            Err(rawler::RawlerError::UnsupportedNikonHighEfficiency.into())
        }
        Some(PreviewFallback::Other(reason)) => Err(anyhow!(
            "Cannot export '{}': the RAW data could not be developed ({}). Only the embedded camera preview is available; export refused.",
            path,
            reason
        )),
        None => Ok(()),
    }
}

/// Run the decode that will supply pixels for selections or export. Keep
/// the fallback decision with this decode even if another render of the
/// same file updates the fallback diagnostic.
pub fn require_raw_development<T>(
    path: &str,
    decode: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    let (result, used_preview) = observe_preview_fallback(decode);
    let result = result?;
    if used_preview {
        ensure_raw_developed(path).map_err(|e| e.to_string())?;
        return Err(format!(
            "Cannot develop '{path}': only the embedded camera preview is available."
        ));
    }
    Ok(result)
}

/// Why `path` shows its embedded camera preview instead of a development,
/// if it does.
pub fn preview_fallback_reason(path: &str) -> Option<PreviewFallback> {
    preview_fallbacks()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(path)
        .cloned()
}

fn ensure_raw_format_supported(path: &str) -> Result<()> {
    if let Some(format) = unsupported_raw_format(std::path::Path::new(path)) {
        anyhow::bail!("Unsupported RAW format: {format}");
    }
    Ok(())
}

/// Whether a decode error says nothing of the file, so the embedded preview
/// must not stand in for the RAW: the load was cancelled, or the graphics
/// device was lost under it.
fn ends_the_load(error: &anyhow::Error) -> bool {
    let text = format!("{error:#}");
    text.contains("Load cancelled") || text.contains(rawtonic_runtime::gpu_memory::GPU_DEVICE_LOST)
}

pub fn classify_raw_develop_error(path: &str, err: anyhow::Error) -> anyhow::Error {
    let error_text = err.to_string();
    let lowered = error_text.to_ascii_lowercase();
    let unsupported_compression =
        lowered.contains("nef compression") && lowered.contains("not supported");

    if unsupported_compression {
        return anyhow!(
            "Unsupported RAW compression format for '{}'. Original error: {}",
            path,
            error_text
        );
    }

    err
}

/// Bytes of a file at an offset, for the container parsers below: the
/// whole file in memory (a mapping), or a probe that reads only what is
/// asked for from the file (`preview_ranges`: the byte ranges of a RAW's
/// embedded preview, found with these same parsers before the file is
/// read through its mapping).
pub trait FileBytes {
    /// The `len` bytes at `offset`, or `None` where the file has fewer.
    fn at(&self, offset: usize, len: usize) -> Option<Cow<'_, [u8]>>;
}

impl FileBytes for [u8] {
    fn at(&self, offset: usize, len: usize) -> Option<Cow<'_, [u8]>> {
        self.get(offset..offset.checked_add(len)?)
            .map(Cow::Borrowed)
    }
}

/// `N` bytes of `file` at `offset`.
fn bytes_at<const N: usize, B: FileBytes + ?Sized>(file: &B, offset: usize) -> Option<[u8; N]> {
    file.at(offset, N)?.as_ref().try_into().ok()
}

/// Where [`tiff_jpeg_candidates`] lie in `buf`: (offset, length), largest
/// first, including any that extend past the end of the file.
pub fn tiff_jpeg_candidate_ranges<B: FileBytes + ?Sized>(buf: &B) -> Option<Vec<(u64, u64)>> {
    let le = match bytes_at::<4, _>(buf, 0)? {
        [0x49, 0x49, 0x2A, 0x00] => true,
        [0x4D, 0x4D, 0x00, 0x2A] => false,
        _ => return None,
    };
    let rd16 = |o: usize| -> Option<u64> {
        let b: [u8; 2] = bytes_at(buf, o)?;
        Some(if le {
            u16::from_le_bytes(b)
        } else {
            u16::from_be_bytes(b)
        } as u64)
    };
    let rd32 = |o: usize| -> Option<u64> {
        let b: [u8; 4] = bytes_at(buf, o)?;
        Some(if le {
            u32::from_le_bytes(b)
        } else {
            u32::from_be_bytes(b)
        } as u64)
    };

    let mut candidates: Vec<(u64, u64)> = Vec::new();
    let mut queue: Vec<u64> = vec![rd32(4)?];
    let mut seen = HashMap::new();

    while let Some(ifd) = queue.pop() {
        if seen.insert(ifd, ()).is_some() || seen.len() > 64 {
            continue;
        }
        let Some(n) = rd16(ifd as usize) else {
            continue;
        };

        let mut compression: u64 = 0;
        let mut strip: Option<(u64, u64)> = None;
        let mut old_jpeg: Option<(u64, u64)> = None;

        for i in 0..n {
            let e = ifd as usize + 2 + (i as usize) * 12;
            let (Some(tag), Some(count), Some(val)) = (rd16(e), rd32(e + 4), rd32(e + 8)) else {
                continue;
            };
            match tag {
                259 => compression = val,
                273 if count == 1 => strip = Some((val, strip.map_or(0, |s| s.1))),
                279 if count == 1 => strip = strip.map(|s| (s.0, val)).or(Some((0, val))),
                513 => old_jpeg = Some((val, old_jpeg.map_or(0, |s| s.1))),
                514 => old_jpeg = old_jpeg.map(|s| (s.0, val)).or(Some((0, val))),
                330 => {
                    if count == 1 {
                        queue.push(val);
                    } else {
                        for j in 0..count.min(8) {
                            if let Some(p) = rd32(val as usize + (j as usize) * 4) {
                                queue.push(p);
                            }
                        }
                    }
                }
                _ => {}
            }
        }

        if matches!(compression, 6 | 7)
            && let Some(s) = strip
        {
            candidates.push(s);
        }
        if let Some(oj) = old_jpeg {
            candidates.push(oj);
        }
        if let Some(next) = rd32(ifd as usize + 2 + (n as usize) * 12)
            && next != 0
        {
            queue.push(next);
        }
    }

    candidates.sort_by_key(|&(_, len)| std::cmp::Reverse(len));
    Some(candidates)
}

pub fn tiff_jpeg_candidates(buf: &[u8]) -> Option<Vec<&[u8]>> {
    Some(
        tiff_jpeg_candidate_ranges(buf)?
            .into_iter()
            .filter_map(|(off, len)| buf.get(off as usize..off.checked_add(len)? as usize))
            .collect(),
    )
}

/// `tiff_jpeg_candidates` without lossless JPEG raw image data
/// (`lossless_jpeg`: a CR2's or DNG's raw strip), largest first. No preview
/// decoder reads it, and an image decoder's probe of it copies all of it,
/// i.e. most of the file, before it fails. Filtered as the candidates are
/// taken (from either end), so a probe that stops at a preview first never
/// reads the raw strip's header.
pub fn tiff_jpeg_previews(buf: &[u8]) -> Option<impl DoubleEndedIterator<Item = &[u8]>> {
    Some(
        tiff_jpeg_candidates(buf)?
            .into_iter()
            .filter(|data| !lossless_jpeg(data)),
    )
}

pub fn largest_tiff_jpeg_preview(buf: &[u8]) -> Option<DynamicImage> {
    tiff_jpeg_previews(buf)?
        .find_map(|bytes| image::load_from_memory_with_format(bytes, image::ImageFormat::Jpeg).ok())
}

/// Whether `data`'s first frame header is a lossless JPEG's (SOF3, 7, 11,
/// 15), as a CR2's or DNG's raw image data is: the image decoder cannot
/// decode it, but copies all of it (megabytes of a cold file) before it
/// fails. Reads only the marker segments up to that header.
fn lossless_jpeg(data: &[u8]) -> bool {
    lossless_jpeg_at(data, 0, data.len())
}

/// [`lossless_jpeg`] of the `len` bytes of `file` at `start`.
pub fn lossless_jpeg_at<B: FileBytes + ?Sized>(file: &B, start: usize, len: usize) -> bool {
    // `n` bytes at `at` within the data.
    let get = |at: usize, n: usize| -> Option<Cow<'_, [u8]>> {
        if at.checked_add(n)? > len {
            return None;
        }
        file.at(start.checked_add(at)?, n)
    };
    if get(0, 2).as_deref() != Some(&[0xFF, 0xD8][..]) {
        return false;
    }
    let mut at = 2;
    while let Some(pair) = get(at, 2)
        && pair[0] == 0xFF
    {
        match pair[1] {
            0xFF => at += 1,
            0xC3 | 0xC7 | 0xCB | 0xCF => return true,
            marker @ 0xC0..=0xCF if !matches!(marker, 0xC4 | 0xC8 | 0xCC) => return false,
            0xD8 | 0x01 | 0xD0..=0xD7 => at += 2,
            0xD9 | 0xDA => return false,
            _ => {
                let Some(segment) = get(at + 2, 2) else {
                    return false;
                };
                at += 2 + u16::from_be_bytes([segment[0], segment[1]]) as usize;
            }
        }
    }
    false
}

/// The EXIF orientation (1–8) a photo is decoded with: for RAWs as the raw
/// decode reads it (Phase One, the decoder's metadata, Canon CRW), else the
/// file's EXIF.
pub fn source_orientation(bytes: &[u8], path: &str) -> u16 {
    let orientation = if is_raw_file(path) {
        crate::capture_info::phase_one_orientation(bytes)
            .or_else(|| {
                let source = rawler::rawsource::RawSource::new_from_slice(bytes);
                let decoder = rawler::get_decoder(&source).ok()?;
                decoder
                    .raw_metadata(&source, &rawler::decoders::RawDecodeParams::default())
                    .ok()?
                    .exif
                    .orientation
            })
            .or_else(|| crate::capture_info::crw_orientation(bytes))
    } else if crate::avif::is_avif(bytes) || crate::heif::is_heif(bytes) {
        Some(crate::avif::orientation(bytes))
    } else {
        exif_orientation(bytes)
    };
    orientation.filter(|o| (1..=8).contains(o)).unwrap_or(1)
}

pub fn exif_orientation(bytes: &[u8]) -> Option<u16> {
    // The generic EXIF reader copies the entire TIFF container. Reading this
    // inline primary-IFD tag avoids copying a complete RAW just for orientation.
    if let Some(orientation) = tiff_orientation(bytes) {
        return orientation;
    }
    ExifReader::new()
        .read_from_container(&mut Cursor::new(bytes))
        .ok()
        .and_then(|exif| {
            exif.get_field(Tag::Orientation, exif::In::PRIMARY)?
                .value
                .get_uint(0)
        })
        .filter(|value| (1..=8).contains(value))
        .map(|value| value as u16)
}

/// [`exif_orientation`] of a TIFF-based file (its first IFD's inline
/// Orientation tag): `None` when `file` is no TIFF, `Some(None)` when it has
/// no valid orientation there.
pub fn tiff_orientation<B: FileBytes + ?Sized>(file: &B) -> Option<Option<u16>> {
    let little_endian = match bytes_at::<4, _>(file, 0)? {
        [0x49, 0x49, 0x2a, 0] => true,
        [0x4d, 0x4d, 0, 0x2a] => false,
        _ => return None,
    };
    let read16 = |offset: usize| -> Option<u16> {
        let value = bytes_at(file, offset)?;
        Some(if little_endian {
            u16::from_le_bytes(value)
        } else {
            u16::from_be_bytes(value)
        })
    };
    let orientation = || {
        let value = bytes_at(file, 4)?;
        let offset = if little_endian {
            u32::from_le_bytes(value)
        } else {
            u32::from_be_bytes(value)
        } as usize;
        let count = read16(offset)? as usize;
        for index in 0..count {
            let entry = offset.checked_add(2)?.checked_add(index.checked_mul(12)?)?;
            if read16(entry)? == 0x112 && read16(entry + 2)? == 3 {
                return read16(entry + 8).filter(|value| (1..=8).contains(value));
            }
        }
        None
    };
    Some(orientation())
}

pub fn raf_embedded_jpeg(bytes: &[u8]) -> Option<&[u8]> {
    let (offset, length) = raf_jpeg_range(bytes)?;
    bytes.get(offset..offset.checked_add(length)?)
}

/// Where a RAF's embedded JPEG ([`raf_embedded_jpeg`]) lies: (offset,
/// length) from its header, which may point past the end of the file.
pub fn raf_jpeg_range<B: FileBytes + ?Sized>(bytes: &B) -> Option<(usize, usize)> {
    // RAF is not a TIFF/EXIF container. Its camera orientation is in the
    // embedded JPEG, the same metadata source used by rawler's RAW decoder.
    if bytes.at(0, 16)?.as_ref() != b"FUJIFILMCCD-RAW " {
        return None;
    }
    let offset = u32::from_be_bytes(bytes_at(bytes, 84)?) as usize;
    let length = u32::from_be_bytes(bytes_at(bytes, 88)?) as usize;
    Some((offset, length))
}

/// The preview JPEG an Olympus / OM System RAW (ORF) keeps in its maker
/// note (CameraSettings, PreviewImageStart/Length: 3200 x 2400 on bodies
/// from the E-30 to the OM-3), with the orientation of the file's first IFD.
/// ORF is TIFF-like with its own magic ("IIRO", "IIRS", "MMOR"); the maker
/// notes this reads start with "OLYMPUS" or "OM SYSTEM" and give offsets
/// from their own start (the JPEG may lie beyond the note's own length).
/// The JPEG shows the camera's whole image area, also where an aspect ratio
/// set in the camera (e.g. 16:9) frames part of it ([`orf_preview_frame`]).
/// Older "OLYMP" notes and any value that does not point at a JPEG give
/// `None`. Without it these RAWs' grid tiles were developed from the sensor
/// data at about 4 times a camera JPEG tile's time (notes:
/// benchmark-results/adf3-2026-11-23).
fn orf_preview(bytes: &[u8]) -> Option<OrfPreview<'_>> {
    let parts = orf_preview_parts(bytes)?;
    let (offset, length) = parts.jpeg;
    let jpeg = bytes.get(offset..offset.checked_add(length)?)?;
    if !jpeg.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    Some(OrfPreview {
        jpeg,
        orientation: parts.orientation,
        area: parts.area,
    })
}

/// [`orf_preview`]'s parts as read from the file's structure: where its
/// JPEG lies (offset, length; not yet checked to be in the file or a JPEG),
/// the orientation and the image area.
pub fn orf_preview_parts<B: FileBytes + ?Sized>(bytes: &B) -> Option<OrfParts> {
    let little = match bytes_at::<4, _>(bytes, 0)? {
        [0x49, 0x49, 0x52, 0x4F] | [0x49, 0x49, 0x53, 0x52] => true,
        [0x4D, 0x4D, 0x4F, 0x52] => false,
        _ => return None,
    };
    // A reader of one byte order of the file from `base` on: entries of an
    // IFD at `ifd` (offsets from `base`), as (tag, type, count, value or
    // offset).
    struct Tiff<'a, B: ?Sized> {
        bytes: &'a B,
        base: usize,
        little: bool,
    }
    impl<B: FileBytes + ?Sized> Tiff<'_, B> {
        fn u16(&self, at: usize) -> Option<u16> {
            let b: [u8; 2] = bytes_at(self.bytes, self.base.checked_add(at)?)?;
            Some(if self.little {
                u16::from_le_bytes(b)
            } else {
                u16::from_be_bytes(b)
            })
        }
        fn u32(&self, at: usize) -> Option<usize> {
            let b: [u8; 4] = bytes_at(self.bytes, self.base.checked_add(at)?)?;
            Some(if self.little {
                u32::from_le_bytes(b)
            } else {
                u32::from_be_bytes(b)
            } as usize)
        }
        fn entry(&self, ifd: usize, wanted: u16) -> Option<(u16, usize, usize)> {
            let count = usize::from(self.u16(ifd)?).min(512);
            (0..count).find_map(|i| {
                let at = ifd + 2 + i * 12;
                (self.u16(at)? == wanted)
                    .then(|| Some((self.u16(at + 2)?, self.u32(at + 4)?, at + 8)))
                    .flatten()
            })
        }
        /// A SHORT or LONG value of `tag` that fits in the entry.
        fn value(&self, ifd: usize, tag: u16) -> Option<usize> {
            let (kind, _, at) = self.entry(ifd, tag)?;
            match kind {
                3 => self.u16(at).map(usize::from),
                4 | 13 => self.u32(at),
                _ => None,
            }
        }
    }
    let file = Tiff {
        bytes,
        base: 0,
        little,
    };
    let ifd0 = file.u32(4)?;
    let orientation = file
        .value(ifd0, 0x0112)
        .filter(|value| (1..=8).contains(value))
        .map(|value| value as u16);
    let exif = file.value(ifd0, 0x8769)?;
    let (_, _, at) = file.entry(exif, 0x927C)?;
    let note = file.u32(at)?;
    let start = if bytes.at(note, 8).as_deref() == Some(&b"OLYMPUS\0"[..]) {
        8
    } else if bytes.at(note, 10).as_deref() == Some(&b"OM SYSTEM\0"[..]) {
        12
    } else {
        return None;
    };
    let little = match bytes_at::<2, _>(bytes, note.checked_add(start)?)?.as_slice() {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let note_bytes = Tiff {
        bytes,
        base: note,
        little,
    };
    // A sub-IFD of the maker note: its offset as the value (written as an
    // IFD, a LONG or UNDEFINED).
    let sub_ifd = |tag: u16| {
        note_bytes.value(start + 4, tag).or_else(|| {
            let (kind, _, at) = note_bytes.entry(start + 4, tag)?;
            (kind == 7).then(|| note_bytes.u32(at)).flatten()
        })
    };
    let settings = sub_ifd(0x2020)?;
    if note_bytes.value(settings, 0x0100) == Some(0) {
        return None;
    }
    let offset = note_bytes.value(settings, 0x0101)?;
    let length = note_bytes.value(settings, 0x0102)?;
    // ImageProcessing CropWidth / CropHeight: the image area the decoder
    // crops to, which an AspectFrame is relative to.
    let area = sub_ifd(0x2040).and_then(|processing| {
        Some((
            note_bytes.value(processing, 0x0614)?,
            note_bytes.value(processing, 0x0615)?,
        ))
    });
    Some(OrfParts {
        jpeg: (note.checked_add(offset)?, length),
        orientation,
        area,
    })
}

/// [`orf_preview_parts`]: an ORF preview as its file's structure gives it.
pub struct OrfParts {
    /// Where the JPEG lies: (offset, length).
    pub jpeg: (usize, usize),
    /// The file's first IFD's orientation.
    pub orientation: Option<u16>,
    /// The decoder's image area (CropWidth, CropHeight), when recorded.
    pub area: Option<(usize, usize)>,
}

/// An ORF's maker-note preview ([`orf_preview`]).
struct OrfPreview<'a> {
    jpeg: &'a [u8],
    /// The file's first IFD's orientation.
    orientation: Option<u16>,
    /// The decoder's image area (CropWidth, CropHeight), when recorded.
    area: Option<(usize, usize)>,
}

/// Where the decode's frame lies in an ORF preview of `size`: `Some(None)`
/// for the whole JPEG, `Some(Some(left, top, width, height))` for the part
/// an aspect ratio set in the camera keeps (its AspectFrame, relative to the
/// decoder's image area, scaled to the JPEG), `None` where the JPEG does not
/// show that area (another shape, beyond 1 %).
fn orf_preview_frame(
    bytes: &[u8],
    preview: &OrfPreview,
    (width, height): (u32, u32),
) -> Option<Option<(u32, u32, u32, u32)>> {
    let frame = match rawtonic_rawdecode::capture_info::aspect_crop(bytes) {
        Some(rawtonic_rawdecode::capture_info::AspectCrop::Relative(left, top, w, h)) => {
            Some((left, top, w, h))
        }
        _ => None,
    };
    let same_shape = |(a, b): (usize, usize)| {
        let (a, b) = (a as u64 * u64::from(height), b as u64 * u64::from(width));
        a.abs_diff(b) * 100 <= b
    };
    let Some(area) = preview.area else {
        // No image area: the JPEG is usable only where the frame has its shape.
        return frame
            .is_none_or(|(_, _, w, h)| same_shape((w, h)))
            .then_some(None);
    };
    if !same_shape(area) {
        return None;
    }
    let Some((left, top, w, h)) =
        frame.filter(|&(left, top, w, h)| (left, top, w, h) != (0, 0, area.0, area.1))
    else {
        return Some(None);
    };
    let scale = |value: usize, of: usize, to: u32| {
        (value as f64 * f64::from(to) / of as f64).round() as u32
    };
    let (x, y) = (scale(left, area.0, width), scale(top, area.1, height));
    let (w, h) = (scale(w, area.0, width), scale(h, area.1, height));
    (w > 0 && h > 0 && x + w <= width && y + h <= height).then_some(Some((x, y, w, h)))
}

/// The preview JPEG an ORF keeps in its maker note (see [`orf_preview`])
/// and the file's orientation, where it shows the decode's whole frame (no
/// aspect ratio set in the camera cuts it: such previews are cut where
/// they are decoded, [`orf_embedded_image`]).
pub fn orf_embedded_jpeg(bytes: &[u8]) -> Option<(&[u8], Option<u16>)> {
    let preview = orf_preview(bytes)?;
    let size = ImageReader::with_format(Cursor::new(preview.jpeg), image::ImageFormat::Jpeg)
        .into_dimensions()
        .ok()?;
    orf_preview_frame(bytes, &preview, size)?
        .is_none()
        .then_some((preview.jpeg, preview.orientation))
}

/// An ORF's maker-note preview decoded and cut to the decode's frame (an
/// aspect ratio set in the camera, e.g. 16:9 of the JPEG's 4:3), with the
/// file's orientation (not applied).
pub fn orf_embedded_image(bytes: &[u8]) -> Option<(DynamicImage, Option<u16>)> {
    let preview = orf_preview(bytes)?;
    let image = image::load_from_memory_with_format(preview.jpeg, image::ImageFormat::Jpeg).ok()?;
    let frame = orf_preview_frame(bytes, &preview, image.dimensions())?;
    let image = match frame {
        Some((x, y, w, h)) => image.crop_imm(x, y, w, h),
        None => image,
    };
    Some((image, preview.orientation))
}

pub fn priority_embedded_jpeg(bytes: &[u8]) -> Option<Vec<u8>> {
    let (jpeg, orientation) = if let Some(jpeg) = raf_embedded_jpeg(bytes) {
        (jpeg, exif_orientation(jpeg).unwrap_or(1))
    } else if let Some((jpeg, orientation)) = orf_embedded_jpeg(bytes) {
        (jpeg, orientation.unwrap_or(1))
    } else {
        let jpeg = tiff_jpeg_previews(bytes)?.find(|jpeg| {
            ImageReader::with_format(Cursor::new(*jpeg), image::ImageFormat::Jpeg)
                .into_dimensions()
                .is_ok()
        })?;
        (jpeg, exif_orientation(bytes).unwrap_or(1))
    };
    orient_preview_jpeg(jpeg.to_vec(), orientation)
}

/// Set the displayed orientation while preserving the camera's JPEG pixels.
pub(crate) fn orient_preview_jpeg(mut jpeg: Vec<u8>, orientation: u16) -> Option<Vec<u8>> {
    if exif_orientation(&jpeg) != Some(orientation) {
        // Add/replace only EXIF metadata. The camera's compressed JPEG pixels
        // stay intact and WebKit can apply orientation while decoding them.
        use little_exif::{exif_tag::ExifTag, filetype::FileExtension, metadata::Metadata};
        // Some camera previews contain no EXIF segment at all. little_exif
        // reports that as an error, so start a new segment in this copy.
        let mut metadata = if jpeg.windows(6).any(|bytes| bytes == b"Exif\0\0") {
            Metadata::new_from_vec(&jpeg, FileExtension::JPEG).unwrap_or_default()
        } else {
            Metadata::new()
        };
        metadata.set_tag(ExifTag::Orientation(vec![orientation]));
        metadata.write_to_vec(&mut jpeg, FileExtension::JPEG).ok()?;
    }
    Some(jpeg)
}

pub fn embedded_preview_fallback(bytes: &[u8], path: &str) -> Option<DynamicImage> {
    embedded_preview_with(bytes, path, || {
        rawler::rawsource::RawSource::new_from_slice(bytes)
    })
}

/// A file buffer shared with rawler without a copy (a mapping of the file).
pub type SharedBytes = Arc<dyn AsRef<[u8]> + Send + Sync + panic::RefUnwindSafe>;

/// [`safe_embedded_preview_fallback`] of a shared buffer (the Library's
/// mapping of the file): where the decoder's own preview is needed (CR3,
/// Panasonic RW2), rawler reads it in place instead of copying the whole
/// file first, so a cold RAW is read only where its preview lies.
pub fn safe_embedded_preview_fallback_shared(
    file: SharedBytes,
    path: &str,
) -> Option<DynamicImage> {
    let bytes: &[u8] = (*file).as_ref();
    catch_preview_panic(path, || {
        embedded_preview_with(bytes, path, || {
            rawler::rawsource::RawSource::new_from_shared(file.clone())
        })
    })
}

fn embedded_preview_with(
    bytes: &[u8],
    path: &str,
    source: impl FnOnce() -> rawler::rawsource::RawSource,
) -> Option<DynamicImage> {
    let (img, orientation) = if let Some(jpeg) = raf_embedded_jpeg(bytes) {
        let image = image::load_from_memory_with_format(jpeg, image::ImageFormat::Jpeg).ok()?;
        (image, exif_orientation(jpeg))
    } else if let Some(image) = largest_tiff_jpeg_preview(bytes) {
        (image, exif_orientation(bytes))
    } else if let Some((image, orientation)) = orf_embedded_image(bytes) {
        (image, orientation)
    } else {
        // Other RAW containers (for example CR3) also need the decoder's
        // metadata instead of assuming that the container is TIFF or JPEG.
        let source = source().with_path(path);
        let decoder = rawler::get_decoder(&source).ok()?;
        let params = rawler::decoders::RawDecodeParams::default();
        let image = decoder
            .preview_image(&source, &params)
            .ok()?
            .or_else(|| decoder.full_image(&source, &params).ok().flatten())?;
        let orientation = decoder
            .raw_metadata(&source, &params)
            .ok()
            .and_then(|metadata| metadata.exif.orientation)
            .or_else(|| exif_orientation(bytes));
        (image, orientation)
    };

    Some(match orientation {
        Some(o) if o > 1 => apply_orientation(img, Orientation::from_u16(o)),
        _ => img,
    })
}

pub fn safe_embedded_preview_fallback(bytes: &[u8], path: &str) -> Option<DynamicImage> {
    catch_preview_panic(path, || embedded_preview_fallback(bytes, path))
}

fn catch_preview_panic(
    path: &str,
    preview: impl FnOnce() -> Option<DynamicImage>,
) -> Option<DynamicImage> {
    match panic::catch_unwind(panic::AssertUnwindSafe(preview)) {
        Ok(preview) => preview,
        Err(_) => {
            log::warn!("Embedded RAW preview extraction panicked for '{}'", path);
            None
        }
    }
}

pub fn linearize_embedded_preview(preview: DynamicImage) -> DynamicImage {
    let preview = DynamicImage::ImageRgb32F(preview.to_rgb32f());
    let mut linear_preview = apply_srgb_to_linear(preview).into_rgb32f();
    for pixel in linear_preview.pixels_mut() {
        pixel[0] *= 0.4;
        pixel[1] *= 0.4;
        pixel[2] *= 0.4;
    }
    DynamicImage::ImageRgb32F(linear_preview)
}

/// Linear-light pixels (OpenEXR, Radiance HDR) sRGB-encoded without
/// clipping, so the renderer's `srgb_to_linear` gives them back unchanged,
/// highlights above 1 included; alpha stays as it is.
fn encode_linear(image: DynamicImage) -> DynamicImage {
    let (width, height) = (image.width(), image.height());
    let has_alpha = image.color().has_alpha();
    let channels = if has_alpha { 4 } else { 3 };
    let mut values = if has_alpha {
        image.into_rgba32f().into_raw()
    } else {
        image.into_rgb32f().into_raw()
    };
    values
        .par_chunks_mut(channels * width.max(1) as usize)
        .for_each(|row| {
            for pixel in row.chunks_exact_mut(channels) {
                for v in &mut pixel[..3] {
                    *v = crate::input_profile::encode(*v);
                }
            }
        });
    if has_alpha {
        DynamicImage::ImageRgba32F(image::ImageBuffer::from_raw(width, height, values).unwrap())
    } else {
        DynamicImage::ImageRgb32F(image::ImageBuffer::from_raw(width, height, values).unwrap())
    }
}

pub fn load_image_with_orientation(
    bytes: &[u8],
    cancel_token: Option<rawtonic_runtime::CancelToken>,
) -> Result<DynamicImage> {
    let check_cancel = || -> Result<()> {
        if cancel_token
            .as_ref()
            .is_some_and(rawtonic_runtime::CancelToken::is_cancelled)
        {
            return Err(anyhow!("Load cancelled"));
        }
        Ok(())
    };

    if crate::avif::is_avif(bytes) {
        // HEIF orientation (irot/imir) applies; an EXIF tag in the file does not.
        let decoded = crate::avif::decode(bytes).context("Failed to decode AVIF image")?;
        check_cancel()?;
        let orientation = Orientation::from_u16(decoded.orientation);
        let image = apply_orientation(crate::avif::to_working_space(decoded), orientation);
        return Ok(DynamicImage::ImageRgb32F(image.into_rgb32f()));
    }

    if crate::heif::is_heif(bytes) {
        // As AVIF: the container's irot/imir apply, not the EXIF tag.
        // Its errors say why (UNSUPPORTED on systems without a decoder).
        let image = crate::heif::decode(bytes)?;
        check_cancel()?;
        let orientation = Orientation::from_u16(crate::avif::orientation(bytes));
        return Ok(DynamicImage::ImageRgb32F(
            apply_orientation(image, orientation).into_rgb32f(),
        ));
    }

    // JPEG XL decodes through the image crate's hook, registered here so the
    // CLI and headless export read it as the app does.
    static JXL_HOOK: std::sync::Once = std::sync::Once::new();
    JXL_HOOK.call_once(|| {
        jxl_oxide::integration::register_image_decoding_hook();
    });

    let cursor = Cursor::new(bytes);
    let mut reader = ImageReader::new(cursor.clone())
        .with_guessed_format()
        .context("Failed to guess image format")?;

    reader.no_limits();
    // OpenEXR and Radiance HDR hold linear light; the renderer reads
    // sRGB-encoded values.
    let linear_source = matches!(
        reader.format(),
        Some(image::ImageFormat::OpenExr | image::ImageFormat::Hdr)
    );

    check_cancel()?;

    // The decoder hands over the embedded ICC profile (Camera Raw honours
    // it; the renderer reads sRGB-encoded values, input_profile.rs).
    let mut decoder = reader.into_decoder().context("Failed to decode image")?;
    let icc = image::ImageDecoder::icc_profile(&mut decoder)
        .ok()
        .flatten();
    let image = DynamicImage::from_decoder(decoder).context("Failed to decode image")?;
    check_cancel()?;
    let image = match icc {
        Some(icc) => crate::input_profile::to_working_space(image, &icc),
        None if linear_source => encode_linear(image),
        None => image,
    };
    check_cancel()?;

    let oriented_image = {
        let exif_reader = ExifReader::new();
        if let Ok(exif) = exif_reader.read_from_container(&mut cursor.clone()) {
            if let Some(orientation) = exif
                .get_field(Tag::Orientation, exif::In::PRIMARY)
                .and_then(|f| f.value.get_uint(0))
            {
                check_cancel()?;
                apply_orientation(image, Orientation::from_u16(orientation as u16))
            } else {
                image
            }
        } else {
            image
        }
    };

    Ok(DynamicImage::ImageRgb32F(oriented_image.to_rgb32f()))
}

/// Why a RAW's negative conversion fails when its decoder cannot develop
/// the sensor data (the embedded preview is no transmission).
pub const NO_TRANSMISSION: &str =
    "This RAW file cannot be converted as a negative: its sensor data could not be developed";

/// Loads a RAW source directly in non-negative sensor-linear camera RGB
/// (`raw_transmission = true`) together with its sensor-level clipping data
/// (`SensorClip`, with exact pre-demosaic clip mask when `with_clip_mask` is
/// true). Non-RAW files decode normally with `None` for `SensorClip`.
pub fn load_base_image_transmission(
    bytes: &[u8],
    path_for_ext_check: &str,
    options: &BaseImageOptions,
    with_clip_mask: bool,
    cancel_token: Option<rawtonic_runtime::CancelToken>,
) -> Result<(
    DynamicImage,
    Option<rawtonic_rawdecode::raw_processing::SensorClip>,
)> {
    if !is_raw_file(path_for_ext_check) {
        let img = load_base_image(bytes, path_for_ext_check, false, options, cancel_token)?;
        return Ok((img, None));
    }
    let BaseImageOptions {
        linear_mode,
        mosaic_denoise,
        dead_test,
        frame,
        black,
        highlights,
        warp_planes,
        ..
    } = options.clone();
    match panic::catch_unwind(panic::AssertUnwindSafe(move || {
        ensure_raw_format_supported(path_for_ext_check)?;
        crate::raw_processing::develop_raw_image_transmission(
            bytes,
            &rawtonic_rawdecode::raw_processing::DecodeOptions {
                fast_demosaic: false,
                linear_mode: linear_mode.into(),
                cancel_token,
                denoise: mosaic_denoise.as_ref(),
                draft: None,
                dead_test,
                frame_version: frame,
                black,
                highlights,
                warp_planes,
                raw_transmission: true,
            },
            with_clip_mask,
        )
    })) {
        Ok(Ok((image, clip))) => {
            crate::allocator::release_freed_memory();
            Ok((image, Some(clip)))
        }
        Ok(Err(e)) => {
            let classified = classify_raw_develop_error(path_for_ext_check, e);
            if classified.to_string().contains("Load cancelled") {
                return Err(classified);
            }
            // No embedded-preview fallback: its rendered JPEG colours are not
            // the sensor's transmission, and a film base or highlight found
            // in them would be saved in the wrong basis (review NG2B r1).
            Err(classified.context(NO_TRANSMISSION))
        }
        Err(_) => {
            log::error!(
                "Panic while processing RAW transmission: {}",
                path_for_ext_check
            );
            Err(anyhow!(
                "{NO_TRANSMISSION}: the RAW decoder failed on {}",
                path_for_ext_check
            ))
        }
    }
}

/// The base a render develops from `pristine` (the decode): a film negative
/// converted first (`negative::apply_for_recipe`, so retouching, red-eye
/// detection and correction work on the positive), then the retouching
/// composited (`composite_patches_for_render`). Render it with
/// `negative::converted_base_recipe`.
pub fn prepare_render_base<'a>(
    pristine: &'a DynamicImage,
    adjustments: &Value,
    is_raw: bool,
) -> Result<Cow<'a, DynamicImage>> {
    match crate::negative::apply_for_recipe(Cow::Borrowed(pristine), adjustments, is_raw) {
        Cow::Borrowed(pristine) => composite_patches_for_render(pristine, adjustments),
        Cow::Owned(positive) => Ok(Cow::Owned(
            match composite_patches_for_render(&positive, adjustments)? {
                Cow::Borrowed(_) => positive,
                Cow::Owned(composited) => composited,
            },
        )),
    }
}

/// `composite_patches_on_image` of a decode: a film negative converted
/// first, as [`prepare_render_base`] does.
pub fn composite_patches_on_source(
    pristine: &DynamicImage,
    adjustments: &Value,
    is_raw: bool,
) -> Result<DynamicImage> {
    let positive = crate::negative::apply_for_recipe(Cow::Borrowed(pristine), adjustments, is_raw);
    composite_patches_on_image(&positive, adjustments)
}

/// Keep the decoded source available for parametric mask sampling while patches
/// affect only the render image. Ordinary edits borrow the source pixel buffer.
pub fn composite_patches_for_render<'a>(
    pristine_source: &'a DynamicImage,
    adjustments: &Value,
) -> Result<Cow<'a, DynamicImage>> {
    let has_visible_patch = adjustments
        .get("aiPatches")
        .and_then(Value::as_array)
        .is_some_and(|patches| {
            patches.iter().any(|patch| {
                patch
                    .get("visible")
                    .and_then(Value::as_bool)
                    .unwrap_or(true)
                    && patch
                        .get("patchData")
                        .and_then(|data| data.get("color"))
                        .and_then(Value::as_str)
                        .is_some_and(|color| !color.is_empty())
            })
        });
    if has_visible_patch
        || crate::red_eye::is_active(adjustments)
        || crate::spot_removal::has_spots(adjustments)
        || crate::face_retouch::is_active(adjustments)
    {
        composite_patches_on_image(pristine_source, adjustments).map(Cow::Owned)
    } else {
        Ok(Cow::Borrowed(pristine_source))
    }
}

/// Whether the base image is retouched before adjustments: AI/cleanup
/// patches, red eye correction, spot removal or face retouch. Such recipes
/// need the full-resolution source.
pub fn has_base_retouch(adjustments: &Value) -> bool {
    adjustments
        .get("aiPatches")
        .and_then(Value::as_array)
        .is_some_and(|patches| !patches.is_empty())
        || crate::red_eye::is_active(adjustments)
        || crate::spot_removal::has_spots(adjustments)
        || crate::face_retouch::is_active(adjustments)
}

/// The base image with the recipe's patches, then its red eye correction
/// (`red_eye.rs`), spot removal (`spot_removal.rs`) and face retouch
/// (`face_retouch.rs`), applied.
pub fn composite_patches_on_image(
    base_image: &DynamicImage,
    current_adjustments: &Value,
) -> Result<DynamicImage> {
    let patched = composite_ai_patches(base_image, current_adjustments)?;
    let patched = crate::red_eye::apply_red_eyes(&patched, current_adjustments).unwrap_or(patched);
    let spotted =
        crate::spot_removal::apply_spots(&patched, current_adjustments).unwrap_or(patched);
    if !crate::face_retouch::is_active(current_adjustments) {
        return Ok(spotted);
    }
    let mut image = spotted.into_rgb32f();
    crate::face_retouch::apply_face_retouch(&mut image, current_adjustments);
    Ok(DynamicImage::ImageRgb32F(image))
}

/// `composite_patches_on_image` for a reduced copy of the base image at
/// `scale` (its pixels per full-resolution pixel), such as an offline
/// photograph's Standard preview or a fit-view preview: patches, spots and
/// faces, whose positions are in full-resolution pixels, are placed and
/// sized accordingly.
pub fn composite_patches_on_scaled_image(
    base_image: &DynamicImage,
    current_adjustments: &Value,
    scale: f32,
) -> Result<DynamicImage> {
    if scale == 1.0 {
        return composite_patches_on_image(base_image, current_adjustments);
    }
    let patched = composite_ai_patches_at(base_image, current_adjustments, scale)?;
    // Lightroom's spots and red eyes not yet placed render on full-resolution
    // bases only, where they are placed exactly as the editor will place them
    // (`lightroom_retouch`); a reduced copy shows them once they are placed.
    let current_adjustments = &crate::lightroom_retouch::without_pending(current_adjustments);
    // Red eyes are kept in units of the photo's long edge: they fit as they are.
    let patched = crate::red_eye::apply_red_eyes(&patched, current_adjustments).unwrap_or(patched);
    let spots = crate::spot_removal::scaled_spots_recipe(current_adjustments, f64::from(scale));
    let spotted = crate::spot_removal::apply_spots(&patched, &spots).unwrap_or(patched);
    if !crate::face_retouch::is_active(current_adjustments) {
        return Ok(spotted);
    }
    let mut image = spotted.into_rgb32f();
    let faces = crate::face_retouch::scaled_recipe(current_adjustments, f64::from(scale));
    crate::face_retouch::apply_face_retouch(&mut image, &faces);
    Ok(DynamicImage::ImageRgb32F(image))
}

/// Whether the base retouch needs the full-resolution source even for a
/// reduced preview: AI patches and spots do (reduced spots include
/// the warp but sample and round offsets on a coarser grid), and red eyes (a small pupil measured on a
/// reduced copy is corrected less than at full resolution); face retouch
/// scales exactly (`face_retouch::scaled_recipe`).
pub fn retouch_needs_full_resolution(adjustments: &Value) -> bool {
    adjustments
        .get("aiPatches")
        .and_then(Value::as_array)
        .is_some_and(|patches| !patches.is_empty())
        || crate::red_eye::is_active(adjustments)
        || crate::spot_removal::has_spots(adjustments)
}

pub fn composite_ai_patches(
    base_image: &DynamicImage,
    current_adjustments: &Value,
) -> Result<DynamicImage> {
    composite_ai_patches_at(base_image, current_adjustments, 1.0)
}

/// The recipe's AI patches over `base_image`, a copy of the base image at
/// `scale` of its full resolution (1: the full image).
fn composite_ai_patches_at(
    base_image: &DynamicImage,
    current_adjustments: &Value,
    scale: f32,
) -> Result<DynamicImage> {
    // Full-resolution pixels at this scale.
    let scaled = |v: u32| ((v as f32 * scale).round() as u32).max(1);
    let patches_val = match current_adjustments.get("aiPatches") {
        Some(val) => val,
        None => return Ok(base_image.clone()),
    };

    let patches_arr = match patches_val.as_array() {
        Some(arr) if !arr.is_empty() => arr,
        _ => return Ok(base_image.clone()),
    };

    let visible_patches: Vec<&Value> = patches_arr
        .par_iter()
        .filter(|patch_obj| {
            let is_visible = patch_obj
                .get("visible")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            if !is_visible {
                return false;
            }
            patch_obj
                .get("patchData")
                .and_then(|data| data.get("color"))
                .and_then(|color| color.as_str())
                .is_some_and(|s| !s.is_empty())
        })
        .collect();

    if visible_patches.is_empty() {
        return Ok(base_image.clone());
    }

    let (base_w, base_h) = base_image.dimensions();

    struct DecodedPatch {
        offset_x: Option<u32>,
        offset_y: Option<u32>,
        mask: image::GrayImage,
        color: image::RgbImage,
        is_srgb_encoded: bool,
    }

    let decoded_patches: Result<Vec<DecodedPatch>> = visible_patches
        .par_iter()
        .map(|patch_obj| {
            let patch_data = patch_obj.get("patchData").context("Missing patchData")?;
            let offset_x = patch_data
                .get("offsetX")
                .and_then(|v| v.as_u64())
                .map(|v| v as u32);
            let offset_y = patch_data
                .get("offsetY")
                .and_then(|v| v.as_u64())
                .map(|v| v as u32);
            let is_cropped = offset_x.is_some() && offset_y.is_some();
            // A cropped patch's position and pixels are full-resolution ones.
            let resize_cropped = |image: image::DynamicImage| {
                if scale == 1.0 || !is_cropped {
                    return image;
                }
                let (w, h) = (image.width(), image.height());
                image.resize_exact(scaled(w), scaled(h), imageops::FilterType::Triangle)
            };
            let (offset_x, offset_y) = if scale == 1.0 {
                (offset_x, offset_y)
            } else {
                (
                    offset_x.map(|v| (v as f32 * scale).round() as u32),
                    offset_y.map(|v| (v as f32 * scale).round() as u32),
                )
            };

            let is_srgb_encoded = patch_data
                .get("isSrgbEncoded")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);

            let mask_bitmap = if let Some(mask_b64) = patch_data
                .get("mask")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
            {
                let mask_bytes = general_purpose::STANDARD.decode(mask_b64)?;
                let mask_img = resize_cropped(image::load_from_memory(&mask_bytes)?).to_luma8();
                if !is_cropped && (mask_img.width() != base_w || mask_img.height() != base_h) {
                    imageops::resize(&mask_img, base_w, base_h, imageops::FilterType::Lanczos3)
                } else {
                    mask_img
                }
            } else {
                let patch_info: PatchMaskInfo = serde_json::from_value((*patch_obj).clone())
                    .context("Failed to deserialize patch info for mask generation")?;

                let mask_def = MaskDefinition {
                    id: patch_info.id,
                    name: patch_info.name,
                    visible: true,
                    invert: patch_info.invert,
                    opacity: 100.0,
                    mask_version: None,
                    refine_edge: None,
                    adjustments: Value::Null,
                    sub_masks: patch_info.sub_masks,
                };

                let orientation_steps = current_adjustments
                    .get(geometry::ORIENTATION_STEPS.name())
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0) as u8;
                let (trans_w, trans_h) = if orientation_steps % 2 == 1 {
                    (base_h, base_w)
                } else {
                    (base_w, base_h)
                };

                let mut gen_mask = generate_mask_bitmap(
                    &mask_def,
                    trans_w,
                    trans_h,
                    scale,
                    (0.0, 0.0),
                    &PhotoGeometry::from_adjustments(current_adjustments).with_photo_size(
                        base_w as f64 / scale as f64,
                        base_h as f64 / scale as f64,
                    ),
                    None,
                )
                .context("Failed to generate mask from sub_masks for compositing")?;

                gen_mask =
                    crate::image_processing::inverse_transform_mask(gen_mask, current_adjustments);

                if let (Some(ox), Some(oy)) = (offset_x, offset_y) {
                    let w = patch_data
                        .get("width")
                        .and_then(|v| v.as_u64())
                        .map(|v| {
                            if scale == 1.0 {
                                v as u32
                            } else {
                                scaled(v as u32)
                            }
                        })
                        .unwrap_or(base_w);
                    let h = patch_data
                        .get("height")
                        .and_then(|v| v.as_u64())
                        .map(|v| {
                            if scale == 1.0 {
                                v as u32
                            } else {
                                scaled(v as u32)
                            }
                        })
                        .unwrap_or(base_h);
                    let crop_w = w.min(base_w.saturating_sub(ox));
                    let crop_h = h.min(base_h.saturating_sub(oy));
                    gen_mask = imageops::crop_imm(&gen_mask, ox, oy, crop_w, crop_h).to_image();
                }
                gen_mask
            };

            let color_b64 = patch_data
                .get("color")
                .and_then(|v| v.as_str())
                .context("Missing color data")?;
            let color_bytes = general_purpose::STANDARD.decode(color_b64)?;
            let color_image_u8 = resize_cropped(image::load_from_memory(&color_bytes)?).to_rgb8();

            let (patch_w, patch_h) = color_image_u8.dimensions();
            let final_color = if !is_cropped && (base_w != patch_w || base_h != patch_h) {
                imageops::resize(
                    &color_image_u8,
                    base_w,
                    base_h,
                    imageops::FilterType::Lanczos3,
                )
            } else {
                color_image_u8
            };

            // The colour is read at the mask's pixel indices: a damaged
            // recipe with a smaller colour image fails here, not by panic.
            let (mask_w, mask_h) = mask_bitmap.dimensions();
            let (color_w, color_h) = final_color.dimensions();
            ensure!(
                color_w as u64 * color_h as u64 >= mask_w as u64 * mask_h as u64,
                "Patch colour {color_w}x{color_h} is smaller than its mask {mask_w}x{mask_h}"
            );

            Ok(DecodedPatch {
                offset_x,
                offset_y,
                mask: mask_bitmap,
                color: final_color,
                is_srgb_encoded,
            })
        })
        .collect();

    let decoded_patches = decoded_patches?;

    let mut composited_image = base_image.clone();
    let lut = srgb_to_linear_lut();

    let get_color = |patch: &DecodedPatch, r: u8, g: u8, b: u8| -> (f32, f32, f32) {
        if patch.is_srgb_encoded {
            (lut[r as usize], lut[g as usize], lut[b as usize])
        } else {
            (r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0)
        }
    };

    match &mut composited_image {
        DynamicImage::ImageRgb32F(img_buf) => {
            for patch in decoded_patches {
                let mask_raw = patch.mask.as_raw();
                let color_raw = patch.color.as_raw();
                let patch_w = patch.mask.width() as usize;

                if let (Some(ox), Some(oy)) = (patch.offset_x, patch.offset_y) {
                    let max_x = (ox + patch.mask.width()).min(base_w);
                    let max_y = (oy + patch.mask.height()).min(base_h);

                    let crop_w = max_x.saturating_sub(ox) as usize;
                    let crop_h = max_y.saturating_sub(oy) as usize;

                    if crop_w == 0 || crop_h == 0 {
                        continue;
                    }

                    let base_w_usize = base_w as usize;
                    let ox_usize = ox as usize;
                    let oy_usize = oy as usize;

                    img_buf
                        .par_chunks_mut(base_w_usize * 3)
                        .enumerate()
                        .skip(oy_usize)
                        .take(crop_h)
                        .for_each(|(y, row)| {
                            let py = y - oy_usize;
                            let patch_row_start = py * patch_w;

                            for x in ox_usize..(ox_usize + crop_w) {
                                let px = x - ox_usize;
                                let mask_idx = patch_row_start + px;
                                let mask_value = mask_raw[mask_idx];

                                if mask_value > 0 {
                                    let color_idx = mask_idx * 3;
                                    let pr_u8 = color_raw[color_idx];
                                    let pg_u8 = color_raw[color_idx + 1];
                                    let pb_u8 = color_raw[color_idx + 2];

                                    let (pr, pg, pb) = get_color(&patch, pr_u8, pg_u8, pb_u8);

                                    let alpha = mask_value as f32 / 255.0;
                                    let one_minus_alpha = 1.0 - alpha;

                                    let base_idx = x * 3;
                                    row[base_idx] = pr * alpha + row[base_idx] * one_minus_alpha;
                                    row[base_idx + 1] =
                                        pg * alpha + row[base_idx + 1] * one_minus_alpha;
                                    row[base_idx + 2] =
                                        pb * alpha + row[base_idx + 2] * one_minus_alpha;
                                }
                            }
                        });
                } else {
                    img_buf
                        .par_chunks_mut((base_w * 3) as usize)
                        .enumerate()
                        .for_each(|(y, row)| {
                            let patch_row_start = y * patch_w;
                            for x in 0..base_w as usize {
                                let mask_idx = patch_row_start + x;
                                let mask_value = mask_raw[mask_idx];
                                if mask_value > 0 {
                                    let color_idx = mask_idx * 3;
                                    let pr_u8 = color_raw[color_idx];
                                    let pg_u8 = color_raw[color_idx + 1];
                                    let pb_u8 = color_raw[color_idx + 2];

                                    let (pr, pg, pb) = get_color(&patch, pr_u8, pg_u8, pb_u8);

                                    let alpha = mask_value as f32 / 255.0;
                                    let one_minus_alpha = 1.0 - alpha;

                                    row[x * 3] = pr * alpha + row[x * 3] * one_minus_alpha;
                                    row[x * 3 + 1] = pg * alpha + row[x * 3 + 1] * one_minus_alpha;
                                    row[x * 3 + 2] = pb * alpha + row[x * 3 + 2] * one_minus_alpha;
                                }
                            }
                        });
                }
            }
        }
        DynamicImage::ImageRgba32F(img_buf) => {
            for patch in decoded_patches {
                let mask_raw = patch.mask.as_raw();
                let color_raw = patch.color.as_raw();
                let patch_w = patch.mask.width() as usize;

                if let (Some(ox), Some(oy)) = (patch.offset_x, patch.offset_y) {
                    let max_x = (ox + patch.mask.width()).min(base_w);
                    let max_y = (oy + patch.mask.height()).min(base_h);

                    let crop_w = max_x.saturating_sub(ox) as usize;
                    let crop_h = max_y.saturating_sub(oy) as usize;

                    if crop_w == 0 || crop_h == 0 {
                        continue;
                    }

                    let base_w_usize = base_w as usize;
                    let ox_usize = ox as usize;
                    let oy_usize = oy as usize;

                    img_buf
                        .par_chunks_mut(base_w_usize * 4)
                        .enumerate()
                        .skip(oy_usize)
                        .take(crop_h)
                        .for_each(|(y, row)| {
                            let py = y - oy_usize;
                            let patch_row_start = py * patch_w;

                            for x in ox_usize..(ox_usize + crop_w) {
                                let px = x - ox_usize;
                                let mask_idx = patch_row_start + px;
                                let mask_value = mask_raw[mask_idx];

                                if mask_value > 0 {
                                    let color_idx = mask_idx * 3;
                                    let pr_u8 = color_raw[color_idx];
                                    let pg_u8 = color_raw[color_idx + 1];
                                    let pb_u8 = color_raw[color_idx + 2];

                                    let (pr, pg, pb) = get_color(&patch, pr_u8, pg_u8, pb_u8);
                                    let alpha = mask_value as f32 / 255.0;
                                    let one_minus_alpha = 1.0 - alpha;

                                    let base_idx = x * 4;
                                    row[base_idx] = pr * alpha + row[base_idx] * one_minus_alpha;
                                    row[base_idx + 1] =
                                        pg * alpha + row[base_idx + 1] * one_minus_alpha;
                                    row[base_idx + 2] =
                                        pb * alpha + row[base_idx + 2] * one_minus_alpha;
                                }
                            }
                        });
                } else {
                    img_buf
                        .par_chunks_mut((base_w * 4) as usize)
                        .enumerate()
                        .for_each(|(y, row)| {
                            let patch_row_start = y * patch_w;
                            for x in 0..base_w as usize {
                                let mask_idx = patch_row_start + x;
                                let mask_value = mask_raw[mask_idx];
                                if mask_value > 0 {
                                    let color_idx = mask_idx * 3;
                                    let pr_u8 = color_raw[color_idx];
                                    let pg_u8 = color_raw[color_idx + 1];
                                    let pb_u8 = color_raw[color_idx + 2];

                                    let (pr, pg, pb) = get_color(&patch, pr_u8, pg_u8, pb_u8);

                                    let alpha = mask_value as f32 / 255.0;
                                    let one_minus_alpha = 1.0 - alpha;

                                    row[x * 4] = pr * alpha + row[x * 4] * one_minus_alpha;
                                    row[x * 4 + 1] = pg * alpha + row[x * 4 + 1] * one_minus_alpha;
                                    row[x * 4 + 2] = pb * alpha + row[x * 4 + 2] * one_minus_alpha;
                                }
                            }
                        });
                }
            }
        }
        _ => {
            let mut rgba32_img = composited_image.to_rgba32f();
            for patch in decoded_patches {
                let mask_raw = patch.mask.as_raw();
                let color_raw = patch.color.as_raw();
                let patch_w = patch.mask.width() as usize;

                if let (Some(ox), Some(oy)) = (patch.offset_x, patch.offset_y) {
                    let max_x = (ox + patch.mask.width()).min(base_w);
                    let max_y = (oy + patch.mask.height()).min(base_h);

                    let crop_w = max_x.saturating_sub(ox) as usize;
                    let crop_h = max_y.saturating_sub(oy) as usize;

                    if crop_w == 0 || crop_h == 0 {
                        continue;
                    }

                    let base_w_usize = base_w as usize;
                    let ox_usize = ox as usize;
                    let oy_usize = oy as usize;

                    rgba32_img
                        .par_chunks_mut(base_w_usize * 4)
                        .enumerate()
                        .skip(oy_usize)
                        .take(crop_h)
                        .for_each(|(y, row)| {
                            let py = y - oy_usize;
                            let patch_row_start = py * patch_w;

                            for x in ox_usize..(ox_usize + crop_w) {
                                let px = x - ox_usize;
                                let mask_idx = patch_row_start + px;
                                let mask_value = mask_raw[mask_idx];

                                if mask_value > 0 {
                                    let color_idx = mask_idx * 3;
                                    let pr_u8 = color_raw[color_idx];
                                    let pg_u8 = color_raw[color_idx + 1];
                                    let pb_u8 = color_raw[color_idx + 2];

                                    let (pr, pg, pb) = get_color(&patch, pr_u8, pg_u8, pb_u8);
                                    let alpha = mask_value as f32 / 255.0;
                                    let one_minus_alpha = 1.0 - alpha;

                                    let base_idx = x * 4;
                                    row[base_idx] = pr * alpha + row[base_idx] * one_minus_alpha;
                                    row[base_idx + 1] =
                                        pg * alpha + row[base_idx + 1] * one_minus_alpha;
                                    row[base_idx + 2] =
                                        pb * alpha + row[base_idx + 2] * one_minus_alpha;
                                }
                            }
                        });
                } else {
                    rgba32_img
                        .par_chunks_mut((base_w * 4) as usize)
                        .enumerate()
                        .for_each(|(y, row)| {
                            let patch_row_start = y * patch_w;
                            for x in 0..base_w as usize {
                                let mask_idx = patch_row_start + x;
                                let mask_value = mask_raw[mask_idx];
                                if mask_value > 0 {
                                    let color_idx = mask_idx * 3;
                                    let pr_u8 = color_raw[color_idx];
                                    let pg_u8 = color_raw[color_idx + 1];
                                    let pb_u8 = color_raw[color_idx + 2];

                                    let (pr, pg, pb) = get_color(&patch, pr_u8, pg_u8, pb_u8);
                                    let alpha = mask_value as f32 / 255.0;
                                    let one_minus_alpha = 1.0 - alpha;

                                    row[x * 4] = pr * alpha + row[x * 4] * one_minus_alpha;
                                    row[x * 4 + 1] = pg * alpha + row[x * 4 + 1] * one_minus_alpha;
                                    row[x * 4 + 2] = pb * alpha + row[x * 4 + 2] * one_minus_alpha;
                                }
                            }
                        });
                }
            }
            composited_image = DynamicImage::ImageRgba32F(rgba32_img);
        }
    }

    Ok(composited_image)
}

#[cfg(test)]
pub(crate) mod private_preview_tests {
    use super::*;
    use crate::file_io::read_file_mapped;
    use std::fs;

    /// OpenEXR holds linear light: loaded sRGB-encoded (the renderer's
    /// input), so the renderer gets the stored values back, also above 1.
    #[test]
    fn exr_loads_as_encoded_linear_light() {
        let linear = [0.18f32, 1.0, 4.0];
        let image = image::Rgb32FImage::from_fn(2, 1, |_, _| image::Rgb(linear));
        let mut bytes = Vec::new();
        DynamicImage::ImageRgb32F(image)
            .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::OpenExr)
            .unwrap();
        let loaded = load_image_with_orientation(&bytes, None)
            .unwrap()
            .into_rgb32f();
        let decode = |v: f32| {
            if v <= 0.040_45 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        for (stored, expected) in loaded.get_pixel(0, 0).0.iter().zip(linear) {
            assert!(
                (decode(*stored) - expected).abs() < 1e-3 * expected.max(1.0),
                "{stored} → {expected}"
            );
        }
    }

    /// JPEG XL decodes without the desktop app registering the decoder
    /// first (the CLI and headless export load through here too).
    #[test]
    fn jpeg_xl_loads_without_the_app() {
        let pixels: Vec<u8> = (0..4 * 4 * 3).map(|i| (i * 5) as u8).collect();
        let bytes = jxl_encoder::LosslessConfig::new()
            .encode(&pixels, 4, 4, jxl_encoder::PixelLayout::Rgb8)
            .unwrap();
        let image = load_image_with_orientation(&bytes, None).unwrap();
        assert_eq!((image.width(), image.height()), (4, 4));
    }

    /// Lossless JPEG XL exports up to 0.1.0-alpha.14 (jxl-encoder, ANS, more
    /// than one 256 × 256 group) end the empty global Modular stream without
    /// an ANS state, which jxl-oxide read before vendor/jxl-modular.
    #[test]
    fn multi_group_ans_jpeg_xl_reopens() {
        let (width, height) = (515, 300);
        let mut state = 7u32;
        let pixels: Vec<u8> = (0..width * height * 3)
            .map(|i| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                (i % 251 + (state & 31)) as u8
            })
            .collect();
        let bytes = jxl_encoder::LosslessConfig::new()
            .with_effort(4)
            .encode(&pixels, width, height, jxl_encoder::PixelLayout::Rgb8)
            .unwrap();
        let image = load_image_with_orientation(&bytes, None).unwrap();
        assert_eq!(image.to_rgb8().into_raw(), pixels);
    }

    fn orientation_tiff(orientation: u16) -> Vec<u8> {
        let mut bytes = b"II\x2a\x00\x08\x00\x00\x00\x01\x00".to_vec();
        bytes.extend_from_slice(&0x112u16.to_le_bytes());
        bytes.extend_from_slice(&3u16.to_le_bytes());
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(&orientation.to_le_bytes());
        bytes.extend_from_slice(&[0; 6]);
        bytes
    }

    fn jpeg_with_orientation(jpeg: &[u8], orientation: u16) -> Vec<u8> {
        let mut exif = b"Exif\0\0".to_vec();
        exif.extend(orientation_tiff(orientation));
        let mut bytes = jpeg[..2].to_vec();
        bytes.extend_from_slice(&[0xff, 0xe1]);
        bytes.extend_from_slice(&((exif.len() + 2) as u16).to_be_bytes());
        bytes.extend(exif);
        bytes.extend_from_slice(&jpeg[2..]);
        bytes
    }

    pub(crate) fn raf_with_jpeg(jpeg: &[u8]) -> Vec<u8> {
        let mut bytes = vec![0; 148];
        let magic = b"FUJIFILMCCD-RAW ";
        bytes[..magic.len()].copy_from_slice(magic);
        bytes[84..88].copy_from_slice(&148u32.to_be_bytes());
        bytes[88..92].copy_from_slice(&(jpeg.len() as u32).to_be_bytes());
        bytes.extend_from_slice(jpeg);
        bytes
    }

    fn assert_oriented_pixels(actual: &DynamicImage, original: &DynamicImage, orientation: u16) {
        let (width, height) = original.dimensions();
        let expected_dimensions = if (5..=8).contains(&orientation) {
            (height, width)
        } else {
            (width, height)
        };
        assert_eq!(actual.dimensions(), expected_dimensions);
        for (x, y, pixel) in actual.pixels() {
            // Independent EXIF destination-to-source mapping, including mirrors.
            let (sx, sy) = match orientation {
                2 => (width - 1 - x, y),
                3 => (width - 1 - x, height - 1 - y),
                4 => (x, height - 1 - y),
                5 => (y, x),
                6 => (y, height - 1 - x),
                7 => (width - 1 - y, height - 1 - x),
                8 => (width - 1 - y, x),
                _ => (x, y),
            };
            assert_eq!(pixel, original.get_pixel(sx, sy));
        }
    }

    #[test]
    fn embedded_raw_previews_apply_camera_orientation_once_without_recipe_rotation() {
        let image = DynamicImage::ImageRgb8(image::ImageBuffer::from_fn(7, 3, |x, y| {
            image::Rgb([(x * 29) as u8, (y * 83) as u8, ((x + y) * 21) as u8])
        }));
        let mut jpeg = Cursor::new(Vec::new());
        image.write_to(&mut jpeg, image::ImageFormat::Jpeg).unwrap();
        let jpeg = jpeg.into_inner();
        let decoded = image::load_from_memory(&jpeg).unwrap();
        for orientation in 1..=8 {
            let embedded = jpeg_with_orientation(&jpeg, orientation);
            let raf = raf_with_jpeg(&embedded);
            // Reproduces the old bug: the generic EXIF reader cannot read RAF.
            assert_eq!(exif_orientation(&raf), None);
            assert_eq!(exif_orientation(&embedded), Some(orientation));
            let actual = embedded_preview_fallback(&raf, "synthetic.raf").unwrap();
            assert_oriented_pixels(&actual, &decoded, orientation);
            let priority = priority_embedded_jpeg(&raf).unwrap();
            assert_eq!(priority, embedded, "RAF JPEG bytes need no transcoding");
            assert_eq!(exif_orientation(&priority), Some(orientation));

            // TIFF-based RAW previews retain their primary camera orientation.
            let mut tiff = orientation_tiff(orientation);
            tiff[8..10].copy_from_slice(&3u16.to_le_bytes());
            tiff.truncate(22);
            for (tag, value) in [(513u16, 50u32), (514, jpeg.len() as u32)] {
                tiff.extend_from_slice(&tag.to_le_bytes());
                tiff.extend_from_slice(&4u16.to_le_bytes());
                tiff.extend_from_slice(&1u32.to_le_bytes());
                tiff.extend_from_slice(&value.to_le_bytes());
            }
            tiff.extend_from_slice(&0u32.to_le_bytes());
            tiff.extend_from_slice(&jpeg);
            let actual = embedded_preview_fallback(&tiff, "synthetic.dng").unwrap();
            assert_oriented_pixels(&actual, &decoded, orientation);
            let priority = priority_embedded_jpeg(&tiff).unwrap();
            assert_eq!(exif_orientation(&priority), Some(orientation));
            assert_eq!(
                image::load_from_memory(&priority).unwrap().to_rgb8(),
                decoded.to_rgb8(),
                "orientation metadata must not re-encode camera JPEG pixels"
            );
        }
    }

    #[test]
    fn preview_without_exif_gets_orientation_without_changing_jpeg_pixels() {
        let image = DynamicImage::new_rgb8(7, 3);
        let mut jpeg = Cursor::new(Vec::new());
        image.write_to(&mut jpeg, image::ImageFormat::Jpeg).unwrap();
        let jpeg = jpeg.into_inner();
        assert!(!jpeg.windows(6).any(|bytes| bytes == b"Exif\0\0"));
        let raw = raf_with_jpeg(&jpeg);
        let preview = priority_embedded_jpeg(&raw).unwrap();
        assert_eq!(exif_orientation(&preview), Some(1));
        assert_eq!(
            image::load_from_memory(&preview).unwrap().to_rgb8(),
            image::load_from_memory(&jpeg).unwrap().to_rgb8()
        );
        assert_eq!(raf_embedded_jpeg(&raw), Some(jpeg.as_slice()));
    }

    /// A little-endian ORF: IFD0 (orientation, EXIF pointer), the EXIF IFD
    /// with a maker note of `header` whose IFD holds CameraSettings
    /// (`settings_type`) with the preview's valid flag, start and length,
    /// and with `processing` an ImageProcessing IFD: AspectFrame (left, top,
    /// right, bottom) and the image area (CropWidth, CropHeight).
    pub(crate) fn orf_with_jpeg(
        jpeg: &[u8],
        header: &[u8],
        settings_type: u16,
        valid: u32,
        processing: Option<([u16; 4], (u32, u32))>,
    ) -> Vec<u8> {
        fn ifd(entries: &[(u16, u16, u32, u32)]) -> Vec<u8> {
            let mut out = (entries.len() as u16).to_le_bytes().to_vec();
            for &(tag, kind, count, value) in entries {
                out.extend(tag.to_le_bytes());
                out.extend(kind.to_le_bytes());
                out.extend(count.to_le_bytes());
                out.extend(value.to_le_bytes());
            }
            out.extend(0u32.to_le_bytes());
            out
        }
        // The maker note, offsets from its own start.
        let entries = 1 + usize::from(processing.is_some());
        let note_ifd = header.len() + 4;
        let settings = note_ifd + 2 + entries * 12 + 4;
        let processing_at = settings + 2 + 3 * 12 + 4;
        let frame_values = processing_at + 2 + 3 * 12 + 4;
        let preview = if processing.is_some() {
            frame_values + 8
        } else {
            processing_at
        };
        let mut main = vec![(0x2020, settings_type, 1, settings as u32)];
        if processing.is_some() {
            main.push((0x2040, 13, 1, processing_at as u32));
        }
        let mut note = header.to_vec();
        note.extend([b'I', b'I', 3, 0]);
        note.extend(ifd(&main));
        note.extend(ifd(&[
            (0x0100, 4, 1, valid),
            (0x0101, 4, 1, preview as u32),
            (0x0102, 4, 1, jpeg.len() as u32),
        ]));
        if let Some((frame, (width, height))) = processing {
            note.extend(ifd(&[
                (0x0614, 4, 1, width),
                (0x0615, 4, 1, height),
                (0x1113, 3, 4, frame_values as u32),
            ]));
            note.extend(frame.iter().flat_map(|v| v.to_le_bytes()));
        }
        note.extend(jpeg);
        let ifd0 = 8;
        let exif = ifd0 + 2 + 2 * 12 + 4;
        let note_at = exif + 2 + 12 + 4;
        let mut raw = b"IIRO".to_vec();
        raw.extend((ifd0 as u32).to_le_bytes());
        raw.extend(ifd(&[(0x0112, 3, 1, 8), (0x8769, 4, 1, exif as u32)]));
        // The note's declared length ends before the preview, as in an XZ-10.
        raw.extend(ifd(&[(0x927C, 7, preview as u32, note_at as u32)]));
        raw.extend(note);
        raw
    }

    #[test]
    fn orf_maker_note_preview_is_found_with_the_files_orientation() {
        let image = DynamicImage::new_rgb8(8, 6);
        let mut jpeg = Cursor::new(Vec::new());
        image.write_to(&mut jpeg, image::ImageFormat::Jpeg).unwrap();
        let jpeg = jpeg.into_inner();
        for (header, kind, frame) in [
            (&b"OLYMPUS\0"[..], 13, None),
            (
                &b"OLYMPUS\0"[..],
                7,
                Some(([0, 0, 4031, 3023], (4032, 3024))),
            ),
            (
                &b"OM SYSTEM\0\0\0"[..],
                4,
                Some(([0, 0, 5183, 3887], (5184, 3888))),
            ),
        ] {
            let orf = orf_with_jpeg(&jpeg, header, kind, 1, frame);
            assert_eq!(orf_embedded_jpeg(&orf), Some((jpeg.as_slice(), Some(8))));
            // Rotated by the file's orientation (8: 90 degrees).
            let preview = embedded_preview_fallback(&orf, "synthetic.orf").unwrap();
            assert_eq!(preview.dimensions(), (6, 8));
        }
        // A 16:9 frame set in the camera (E-M10 Mark IV: 0 484 5183 3403 of
        // 5184 x 3888) is cut from the 4:3 JPEG where it is decoded; the JPEG
        // itself is not handed out as the photo's preview.
        let image = DynamicImage::new_rgb8(320, 240);
        let mut big = Cursor::new(Vec::new());
        image.write_to(&mut big, image::ImageFormat::Jpeg).unwrap();
        let big = big.into_inner();
        let wide = orf_with_jpeg(
            &big,
            b"OLYMPUS\0",
            13,
            1,
            Some(([0, 484, 5183, 3403], (5184, 3888))),
        );
        assert!(orf_embedded_jpeg(&wide).is_none());
        let (cut, orientation) = orf_embedded_image(&wide).unwrap();
        // 484 / 3888 * 240 = 29.9, 2920 / 3888 * 240 = 180.2.
        assert_eq!((cut.dimensions(), orientation), ((320, 180), Some(8)));
        let preview = embedded_preview_fallback(&wide, "synthetic.orf").unwrap();
        assert_eq!(preview.dimensions(), (180, 320));
        // A JPEG of another shape than the image area is not used.
        let square = orf_with_jpeg(
            &jpeg,
            b"OLYMPUS\0",
            13,
            1,
            Some(([0, 0, 4031, 4031], (4032, 4032))),
        );
        assert!(orf_embedded_image(&square).is_none());
        // Marked invalid, an older maker note, a value beyond the file, not a
        // JPEG, a TIFF: none.
        assert!(orf_embedded_jpeg(&orf_with_jpeg(&jpeg, b"OLYMPUS\0", 13, 0, None)).is_none());
        assert!(orf_embedded_jpeg(&orf_with_jpeg(&jpeg, b"OLYMP\0\0\0", 13, 1, None)).is_none());
        let mut cut = orf_with_jpeg(&jpeg, b"OLYMPUS\0", 13, 1, None);
        cut.truncate(cut.len() - 1);
        assert!(orf_embedded_jpeg(&cut).is_none());
        assert!(
            orf_embedded_jpeg(&orf_with_jpeg(b"not a jpeg", b"OLYMPUS\0", 13, 1, None)).is_none()
        );
        let mut tiff = orf_with_jpeg(&jpeg, b"OLYMPUS\0", 13, 1, None);
        tiff[2..4].copy_from_slice(&[0x2A, 0]);
        assert!(orf_embedded_jpeg(&tiff).is_none());
    }

    #[test]
    fn raf_preview_bounds_and_missing_orientation_are_safe() {
        let image = DynamicImage::new_rgb8(7, 3);
        let mut jpeg = Cursor::new(Vec::new());
        image.write_to(&mut jpeg, image::ImageFormat::Jpeg).unwrap();
        let raf = raf_with_jpeg(jpeg.get_ref());
        let preview = embedded_preview_fallback(&raf, "synthetic.raf").unwrap();
        assert_eq!(preview.dimensions(), (7, 3));
        assert!(raf_embedded_jpeg(b"FUJIFILMCCD-RAW ").is_none());
        let mut raf = raf_with_jpeg(&[0xff, 0xd8, 0xff, 0xd9]);
        raf[84..88].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(raf_embedded_jpeg(&raf).is_none());
        let mut raf = raf_with_jpeg(&[0xff, 0xd8, 0xff, 0xd9]);
        raf[88..92].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(raf_embedded_jpeg(&raf).is_none());
        assert_eq!(exif_orientation(&orientation_tiff(0)), None);
        assert_eq!(exif_orientation(&orientation_tiff(9)), None);
    }

    #[test]
    fn a_patch_colour_smaller_than_its_mask_fails_instead_of_panicking() {
        use image::{ImageBuffer, Luma, Rgb};
        use serde_json::json;

        let encode_png = |image: DynamicImage| {
            let mut bytes = Cursor::new(Vec::new());
            image.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
            general_purpose::STANDARD.encode(bytes.into_inner())
        };
        // A damaged recipe: a 20x10 mask with a 4x2 colour.
        let color = encode_png(DynamicImage::ImageRgb8(ImageBuffer::from_pixel(
            4,
            2,
            Rgb([255, 0, 0]),
        )));
        let mask = encode_png(DynamicImage::ImageLuma8(ImageBuffer::from_pixel(
            20,
            10,
            Luma([255]),
        )));
        let adjustments = json!({"aiPatches":[{"visible":true,"patchData":{
            "color":color,"mask":mask,"offsetX":40,"offsetY":20,"width":20,"height":10}}]});
        let black = DynamicImage::ImageRgb32F(ImageBuffer::new(100, 60));
        let error = composite_patches_on_image(&black, &adjustments).unwrap_err();
        assert!(
            error.to_string().contains("smaller than its mask"),
            "{error}"
        );
    }

    #[test]
    fn patches_land_in_place_on_a_reduced_copy() {
        use image::{ImageBuffer, Luma, Rgb};
        use serde_json::json;

        let encode_png = |image: DynamicImage| {
            let mut bytes = Cursor::new(Vec::new());
            image.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
            general_purpose::STANDARD.encode(bytes.into_inner())
        };
        // A 20x10 red patch at (40, 20) of a 100x60 photograph.
        let color = encode_png(DynamicImage::ImageRgb8(ImageBuffer::from_pixel(
            20,
            10,
            Rgb([255, 0, 0]),
        )));
        let mask = encode_png(DynamicImage::ImageLuma8(ImageBuffer::from_pixel(
            20,
            10,
            Luma([255]),
        )));
        let adjustments = json!({"aiPatches":[{"visible":true,"patchData":{
            "color":color,"mask":mask,"offsetX":40,"offsetY":20,"width":20,"height":10}}]});
        let black = |w, h| DynamicImage::ImageRgb32F(ImageBuffer::new(w, h));
        let full = composite_patches_on_image(&black(100, 60), &adjustments).unwrap();
        assert_eq!(full.get_pixel(45, 25)[0], 255);
        assert_eq!(full.get_pixel(39, 25)[0], 0);
        // At half size it covers (20, 10) to (30, 15).
        let half = composite_patches_on_scaled_image(&black(50, 30), &adjustments, 0.5)
            .unwrap()
            .to_rgb32f();
        assert!(half.get_pixel(25, 12)[0] > 0.9);
        assert!(half.get_pixel(18, 12)[0] < 0.1);
        assert!(half.get_pixel(25, 17)[0] < 0.1);
        // Scale 1 is the full-resolution path itself.
        assert_eq!(
            composite_patches_on_scaled_image(&black(100, 60), &adjustments, 1.0)
                .unwrap()
                .to_rgb32f()
                .as_raw(),
            full.to_rgb32f().as_raw()
        );
    }

    #[test]
    fn render_patches_preserve_pristine_mask_samples_and_borrow_unpatched_pixels() {
        use crate::mask_generation::prepare_parametric_mask_source;
        use image::{ImageBuffer, Luma, Rgb};
        use serde_json::json;

        let pristine = DynamicImage::ImageRgb32F(ImageBuffer::from_fn(2, 1, |x, _| {
            if x == 0 {
                Rgb([1.0, 0.0, 0.0])
            } else {
                Rgb([0.0, 0.0, 1.0])
            }
        }));
        for adjustments in [
            json!({}),
            json!({"aiPatches":[]}),
            json!({"aiPatches":[{"visible":false,"patchData":{"color":"unused"}}]}),
            json!({"aiPatches":[{"visible":true,"patchData":{"color":""}}]}),
        ] {
            assert!(!has_generated_areas(&adjustments));
            let render = composite_patches_for_render(&pristine, &adjustments).unwrap();
            assert!(matches!(render, Cow::Borrowed(_)));
            assert!(std::ptr::eq(render.as_ref(), &pristine));
        }
        let encode_png = |image: DynamicImage| {
            let mut bytes = Cursor::new(Vec::new());
            image.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
            general_purpose::STANDARD.encode(bytes.into_inner())
        };
        let color = encode_png(DynamicImage::ImageRgb8(ImageBuffer::from_pixel(
            2,
            1,
            Rgb([0, 0, 255]),
        )));
        let mask = encode_png(DynamicImage::ImageLuma8(ImageBuffer::from_fn(
            2,
            1,
            |x, _| Luma([if x == 0 { 255 } else { 0 }]),
        )));
        let adjustments =
            json!({"aiPatches":[{"visible":true,"patchData":{"color":color,"mask":mask}}]});
        assert!(has_generated_areas(&adjustments));
        // Clone, heal, liquify and retouch patches are not generated; a
        // patch with any other sub-mask (an object-removal brush) is.
        for kind in ["clone", "heal", "liquify", "retouch"] {
            let hand_made = json!({"aiPatches":[{"visible":true,
                "subMasks":[{"type":kind}],"patchData":{"color":color,"mask":mask}}]});
            assert!(!has_generated_areas(&hand_made), "{kind}");
        }
        let removal = json!({"aiPatches":[{"visible":true,
            "subMasks":[{"type":"heal"},{"type":"brush"}],"patchData":{"color":color,"mask":mask}}]});
        assert!(has_generated_areas(&removal));
        // An object removed with Remove's Detect objects (an object mask
        // filled by the inpainting model) is generated too.
        let object = json!({"aiPatches":[{"visible":true,"name":"Remove",
            "subMasks":[{"type":"quick-eraser"}],"patchData":{"color":color,"mask":mask}}]});
        assert!(has_generated_areas(&object));
        // A refined selection (added to and subtracted from with Shift/Alt)
        // is one patch of several quick-eraser components: still generated.
        let refined = json!({"aiPatches":[{"visible":true,"name":"Remove",
            "subMasks":[{"type":"quick-eraser","mode":"additive"},{"type":"quick-eraser","mode":"additive"},
                {"type":"quick-eraser","mode":"subtractive"}],"patchData":{"color":color,"mask":mask}}]});
        assert!(has_generated_areas(&refined));
        // Fill edges completes from the photo's own pixels, without a model.
        let fill = json!({"aiPatches":[{"visible":true,"name":"Fill edges","generated":false,
            "subMasks":[],"patchData":{"color":color,"mask":mask}}]});
        assert!(!has_generated_areas(&fill));
        let render = composite_patches_for_render(&pristine, &adjustments).unwrap();
        assert!(matches!(render, Cow::Owned(_)));
        assert_eq!(render.get_pixel(0, 0), image::Rgba([0, 0, 255, 255]));
        assert_eq!(pristine.get_pixel(0, 0), image::Rgba([255, 0, 0, 255]));
        let definition: MaskDefinition = serde_json::from_value(json!({
            "id":"color", "name":"Color", "visible":true, "invert":false,
            "adjustments":{}, "subMasks":[{"id":"sample","type":"color",
                "visible":true,"mode":"additive","parameters":{"targetX":0,"targetY":0,"tolerance":20}}]
        })).unwrap();
        let mask_pixels = |source: &DynamicImage| {
            let source = prepare_parametric_mask_source(source, false, 1.0, &adjustments).unwrap();
            generate_mask_bitmap(
                &definition,
                2,
                1,
                1.0,
                (0.0, 0.0),
                &PhotoGeometry::default(),
                Some(&source),
            )
            .unwrap()
        };
        assert_eq!(mask_pixels(&pristine).as_raw(), &[255, 0]);
        // This would select both pixels if the composited render image leaked
        // into the mask source, demonstrating why both inputs stay separate.
        assert_eq!(mask_pixels(&render).as_raw(), &[255, 255]);
    }

    /// The Library's in-place read of a RAW (a shared buffer, rawler reading
    /// the decoder's preview without copying the file: CR3, Panasonic RW2)
    /// gives the preview a copied file gives, on every local camera fixture.
    #[test]
    #[ignore = "requires RAWTONIC_RAW_FIXTURES pointing to a local sample directory"]
    fn private_raw_previews_from_a_shared_buffer() {
        let dir = std::env::var("RAWTONIC_RAW_FIXTURES").expect("local fixture directory");
        let mut count = 0;
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let name = path.to_string_lossy().to_string();
            if !crate::formats::is_raw_file(&name) {
                continue;
            }
            let bytes = std::fs::read(&path).unwrap();
            let copied = safe_embedded_preview_fallback(&bytes, &name);
            let shared = safe_embedded_preview_fallback_shared(Arc::new(bytes), &name);
            let facts = |image: &Option<DynamicImage>| {
                image
                    .as_ref()
                    .map(|i| (i.width(), i.height(), i.color(), i.as_bytes().to_vec()))
            };
            assert!(facts(&copied) == facts(&shared), "{name}");
            count += usize::from(shared.is_some());
        }
        assert!(count > 0, "no RAW fixture with an embedded preview found");
    }

    /// Local camera fixtures only; never check private photographs into the repo.
    #[test]
    #[ignore = "requires RAWTONIC_RAW_FIXTURES pointing to a local sample directory"]
    fn private_raw_previews() {
        let dir = std::env::var("RAWTONIC_RAW_FIXTURES").expect("local fixture directory");
        let mut count = 0;
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if !crate::formats::is_raw_file(path.to_string_lossy().as_ref()) {
                continue;
            }
            let start = std::time::Instant::now();
            let bytes = std::fs::read(&path).unwrap();
            let preview = safe_embedded_preview_fallback(&bytes, &path.to_string_lossy())
                .expect("camera must expose a browser preview without RAW development");
            assert!(preview.width().max(preview.height()) >= 480);
            let priority = priority_embedded_jpeg(&bytes)
                .expect("camera must expose a priority JPEG without RAW development");
            let source = rawler::rawsource::RawSource::new(&path).unwrap();
            let decoder = rawler::get_decoder(&source).unwrap();
            let metadata = decoder
                .raw_metadata(&source, &rawler::decoders::RawDecodeParams::default())
                .unwrap();
            let orientation = metadata.exif.orientation.unwrap_or(1);
            assert_eq!(exif_orientation(&priority), Some(orientation));
            let priority_unoriented = image::load_from_memory(&priority).unwrap();
            assert_oriented_pixels(&preview, &priority_unoriented, orientation);
            if let Some(jpeg) = raf_embedded_jpeg(&bytes) {
                let original = image::load_from_memory(jpeg).unwrap();
                assert_oriented_pixels(&preview, &original, orientation);
            }
            println!(
                "validated oriented preview {}x{} in {:.1} ms",
                preview.width(),
                preview.height(),
                start.elapsed().as_secs_f64() * 1000.0
            );
            count += 1;
        }
        assert!(count > 0);
        println!("{} camera previews verified", count);
    }

    #[test]
    #[ignore = "private CPU extraction probe; excludes file reads, WebKit decoding and presentation"]
    fn priority_preview_timing_probe() {
        let directory = std::env::var("RAWTONIC_RAW_FIXTURES").expect("local fixture directory");
        for (index, entry) in fs::read_dir(directory).unwrap().enumerate() {
            let path = entry.unwrap().path();
            if !is_raw_file(&path) {
                continue;
            }
            let bytes = read_file_mapped(&path).unwrap();
            for sample in 0..12 {
                let start = Instant::now();
                let jpeg = priority_embedded_jpeg(&bytes).expect("priority camera JPEG");
                let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
                println!(
                    "{}",
                    serde_json::json!({
                        "stage": "priority_jpeg_extraction", "fixture": index, "sample": sample,
                        "ms": elapsed_ms, "jpeg_bytes": jpeg.len(), "orientation": exif_orientation(&jpeg)
                    })
                );
            }
        }
    }

    #[test]
    fn other_unsupported_nef_compression_keeps_its_diagnostic() {
        let other = super::classify_raw_develop_error(
            "/photos/DSC_0002.NEF",
            anyhow::anyhow!("NEF compression Some(Lossy) is not supported"),
        )
        .to_string();
        assert!(other.starts_with("Unsupported RAW compression format"));
    }

    #[test]
    fn exports_refuse_raws_shown_through_their_embedded_preview() {
        let path = "/nonexistent/preview-fallback-test.NEF";
        assert!(super::ensure_raw_developed(path).is_ok());
        super::note_preview_fallback(
            path,
            Some(super::PreviewFallback::Other(
                "unsupported compression".into(),
            )),
        );
        let error = super::ensure_raw_developed(path).unwrap_err().to_string();
        assert!(error.contains("unsupported compression") && error.contains("export refused"));
        assert_eq!(
            super::preview_fallback_reason(path),
            Some(super::PreviewFallback::Other(
                "unsupported compression".into()
            ))
        );
        super::note_preview_fallback(
            path,
            Some(super::PreviewFallback::UnsupportedNikonHighEfficiency),
        );
        let error = super::ensure_raw_developed(path).unwrap_err();
        assert!(super::is_nikon_high_efficiency(&error));
        super::note_preview_fallback(path, None);
        assert!(super::ensure_raw_developed(path).is_ok());
        assert_eq!(super::preview_fallback_reason(path), None);
    }
}

#[cfg(test)]
mod ai_denoise_tests {
    use super::{SensorKind, ai_denoise_amount};
    use serde_json::json;

    #[test]
    fn the_amount_follows_the_recipe_and_the_tool_switches() {
        assert_eq!(ai_denoise_amount(&json!({})), 0.0);
        assert_eq!(ai_denoise_amount(&json!({ "aiDenoise": 60 })), 0.6);
        assert_eq!(ai_denoise_amount(&json!({ "aiDenoise": 250 })), 1.0);
        let off = json!({ "aiDenoise": 60, "sectionVisibility": { "noiseReduction": false } });
        assert_eq!(ai_denoise_amount(&off), 0.0);
        let details_off = json!({ "aiDenoise": 60, "sectionVisibility": { "details": false } });
        assert_eq!(ai_denoise_amount(&details_off), 0.0);
    }

    #[test]
    fn fast_quality_runs_the_fast_model_with_the_versions_mapping() {
        use super::{FAST_AI_DENOISE_MODEL, ai_denoise_settings};
        let at = |recipe: serde_json::Value| ai_denoise_settings(&recipe).unwrap();
        // A recipe without the key (every recipe before it) and "full"
        // render the version's MatchFilter model, as before.
        let before = at(json!({ "aiDenoise": 60, "aiDenoiseVersion": 5 }));
        assert!(!before.fast);
        assert_eq!(before.model(), 1);
        assert_eq!(
            at(json!({ "aiDenoise": 60, "aiDenoiseVersion": 5, "aiDenoiseQuality": "full" })),
            before
        );
        assert_eq!(
            at(json!({ "aiDenoise": 60, "aiDenoiseVersion": 5, "aiDenoiseQuality": "other" })),
            before,
            "an unknown quality renders Full"
        );
        // Fast: the same slider mapping and sensor means, the Fast model.
        let fast =
            at(json!({ "aiDenoise": 60, "aiDenoiseVersion": 5, "aiDenoiseQuality": "fast" }));
        assert!(fast.fast);
        assert_eq!(fast.model(), FAST_AI_DENOISE_MODEL);
        assert_eq!(
            (
                fast.version,
                fast.blend,
                fast.noise_scale,
                fast.sensor_means()
            ),
            (
                before.version,
                before.blend,
                before.noise_scale,
                before.sensor_means()
            )
        );
        assert_ne!(
            fast, before,
            "a source developed Full is not reused for Fast"
        );
        // Version 1 recipes switched to Fast keep version 1's blend.
        let v1 = at(json!({ "aiDenoise": 40, "aiDenoiseQuality": "fast" }));
        assert_eq!(
            (v1.blend, v1.noise_scale, v1.model()),
            (0.4, 1.0, FAST_AI_DENOISE_MODEL)
        );
        assert_eq!(
            ai_denoise_settings(&json!({ "aiDenoise": 0, "aiDenoiseQuality": "fast" })),
            None
        );
    }

    #[test]
    fn ai_denoise_version_2_maps_the_slider_to_the_noise_scale() {
        use super::{
            AI_DENOISE_MODELS, AiDenoiseSettings, FAST_AI_DENOISE_MODEL, XTRANS_AI_DENOISE_MODEL,
            ai_denoise_settings,
        };
        assert_eq!(
            ai_denoise_settings(&json!({ "aiDenoise": 0, "aiDenoiseVersion": 2 })),
            None
        );
        // Without the key: version 1, the slider is the blend.
        let v1 = ai_denoise_settings(&json!({ "aiDenoise": 60 })).unwrap();
        assert_eq!((v1.version, v1.blend, v1.noise_scale), (1, 0.6, 1.0));
        let at = |v: f64| {
            ai_denoise_settings(&json!({ "aiDenoise": v, "aiDenoiseVersion": 2 })).unwrap()
        };
        assert_eq!(
            at(25.0),
            AiDenoiseSettings {
                version: 2,
                blend: 0.5,
                noise_scale: 0.8,
                fast: false,
            }
        );
        assert_eq!(
            at(50.0),
            AiDenoiseSettings {
                version: 2,
                blend: 1.0,
                noise_scale: 0.8,
                fast: false,
            }
        );
        assert!(
            (at(75.0).noise_scale - 1.0).abs() < 1e-6,
            "75 = the network as trained"
        );
        assert!((at(100.0).noise_scale - 1.25).abs() < 1e-6);
        // Unknown later versions read as the newest known.
        assert_eq!(
            ai_denoise_settings(&json!({ "aiDenoise": 50, "aiDenoiseVersion": 9 }))
                .unwrap()
                .version,
            6
        );
        // Version 3: the same mapping on the mixed-precision model.
        let v3 = ai_denoise_settings(&json!({ "aiDenoise": 50, "aiDenoiseVersion": 3 })).unwrap();
        assert_eq!((v3.blend, v3.noise_scale, v3.model()), (1.0, 0.8, 1));
        assert_eq!((at(50.0).model(), v1.model()), (0, 0));
        // Version 4: version 3 with the sensor's local means kept; no
        // earlier version keeps them.
        let v4 = ai_denoise_settings(&json!({ "aiDenoise": 50, "aiDenoiseVersion": 4 })).unwrap();
        assert_eq!((v4.blend, v4.noise_scale, v4.model()), (1.0, 0.8, 1));
        assert!(v4.sensor_means());
        assert!(!v3.sensor_means() && !at(50.0).sensor_means() && !v1.sensor_means());
        // Version 5: version 4 with 50 at 0.955 × the photo's noise; below
        // 50 a blend of that result, 100 still 1.25 ×.
        let v5 = |v: f64| {
            ai_denoise_settings(&json!({ "aiDenoise": v, "aiDenoiseVersion": 5 })).unwrap()
        };
        assert_eq!((v5(50.0).blend, v5(50.0).noise_scale), (1.0, 0.955));
        assert_eq!((v5(25.0).blend, v5(25.0).noise_scale), (0.5, 0.955));
        assert!((v5(100.0).noise_scale - 1.25).abs() < 1e-6);
        assert!((v5(75.0).noise_scale - (0.955f32 * 1.25).sqrt()).abs() < 1e-6);
        assert!(v5(50.0).sensor_means());
        assert_eq!(v5(50.0).model(), 1);
        // Versions 2 to 4 keep their mapping.
        assert!((at(75.0).noise_scale - 1.0).abs() < 1e-6 && v4.noise_scale == 0.8);
        // Version 6: version 5 on Bayer mosaics (same model, mapping and
        // means), the X-Trans network on X-Trans ones whatever the quality;
        // earlier versions keep their model there (the decoder skips it).
        for amount in [10.0, 25.0, 50.0, 75.0, 100.0] {
            let mut six =
                ai_denoise_settings(&json!({ "aiDenoise": amount, "aiDenoiseVersion": 6 }))
                    .unwrap();
            assert_eq!(six.version, 6);
            six.version = 5;
            assert_eq!(six, v5(amount));
        }
        let six = |quality: &str| {
            ai_denoise_settings(
                &json!({ "aiDenoise": 50, "aiDenoiseVersion": 6, "aiDenoiseQuality": quality }),
            )
            .unwrap()
        };
        assert_eq!(
            (
                six("full").models_for_sensor(SensorKind::Bayer)[0].unwrap(),
                six("fast").models_for_sensor(SensorKind::Bayer)[0].unwrap()
            ),
            (1, FAST_AI_DENOISE_MODEL)
        );
        assert_eq!(
            six("full").models_for_sensor(SensorKind::XTrans),
            [Some(XTRANS_AI_DENOISE_MODEL), None]
        );
        assert_eq!(
            six("fast").models_for_sensor(SensorKind::XTrans),
            [Some(XTRANS_AI_DENOISE_MODEL), None]
        );
        assert!(six("full").sensor_means());
        for older in [v1, at(50.0), v3, v4, v5(50.0)] {
            assert_eq!(
                older.models_for_sensor(SensorKind::XTrans),
                [Some(older.model()), None],
                "{older:?}"
            );
            assert!(!older.denoises_xtrans());
        }
        const { assert!(XTRANS_AI_DENOISE_MODEL < AI_DENOISE_MODELS) };
    }
}

#[cfg(test)]
mod color_noise_option_tests {
    use super::BaseImageOptions;
    use serde_json::{Value, json};

    fn preferences() -> BaseImageOptions {
        BaseImageOptions::from_preferences("auto".to_string(), Some(0.5), Some(0.35), Some(false))
    }

    #[test]
    fn the_multiscale_filter_skips_only_the_decode_time_chroma_clean_up() {
        let today = preferences();
        assert!(today.color_nr_amount > 0.0);
        let multiscale = preferences().for_color_noise(true);
        assert_eq!(multiscale.color_nr_amount, 0.0);
        assert_eq!(multiscale.sharpening_amount, today.sharpening_amount);
        let old = preferences().for_color_noise(false);
        assert_eq!(old.color_nr_amount, today.color_nr_amount);
        assert_eq!(old.sharpening_amount, today.sharpening_amount);
    }

    /// The chroma clean-up amount for `recipe`.
    fn amount(recipe: &Value, is_raw: bool) -> f32 {
        let source = if is_raw { "/p/A.NEF" } else { "/p/A.jpg" };
        preferences().for_recipe(recipe, source).color_nr_amount
    }

    #[test]
    fn a_v1_recipe_keeps_todays_base_and_a_v2_recipe_skips_the_clean_up() {
        let today = preferences().color_nr_amount;
        let v1 = json!({ "colorNoiseReduction": 25, "colorNoiseVersion": 1 });
        let legacy = json!({ "colorNoiseReduction": 25 });
        let v2 = json!({ "colorNoiseReduction": 25, "colorNoiseVersion": 2 });
        let v3 = json!({ "colorNoiseReduction": 25, "colorNoiseVersion": 3 });
        let v5 = json!({ "colorNoiseReduction": 25, "colorNoiseVersion": 5 });
        let v6 = json!({ "colorNoiseReduction": 25, "colorNoiseVersion": 6 });
        let v7 = json!({ "colorNoiseReduction": 25, "colorNoiseVersion": 7 });
        let v8 = json!({ "colorNoiseReduction": 25, "colorNoiseVersion": 8 });
        let v9 = json!({ "colorNoiseReduction": 25, "colorNoiseVersion": 9 });
        let v10 = json!({ "colorNoiseReduction": 25, "colorNoiseVersion": 10 });
        let v11 = json!({ "colorNoiseReduction": 25, "colorNoiseVersion": 11 });
        for recipe in [&v1, &legacy] {
            assert_eq!(amount(recipe, true), today);
        }
        // Every multi-scale version shares the base without the clean-up.
        assert_eq!(amount(&v2, true), 0.0);
        assert_eq!(amount(&v3, true), 0.0);
        assert_eq!(amount(&v5, true), 0.0);
        assert_eq!(amount(&v6, true), 0.0);
        assert_eq!(amount(&v7, true), 0.0);
        assert_eq!(amount(&v8, true), 0.0);
        assert_eq!(amount(&v9, true), 0.0);
        assert_eq!(amount(&v10, true), 0.0);
        assert_eq!(amount(&v11, true), 0.0);
        // Never-edited RAWs develop with the multi-scale filter.
        assert_eq!(amount(&Value::Null, true), 0.0);
        assert_eq!(amount(&json!({}), true), 0.0);
        // Non-RAW files without a version keep the old filter.
        assert_eq!(amount(&json!({}), false), today);
    }
}

#[cfg(test)]
mod decode_variant_tests {
    use super::{BlackLevels, DeadTest, HighlightRebuild, WarpPlanes, decode_variant};
    use serde_json::json;

    #[test]
    fn the_render_version_decides_the_dead_photosite_test() {
        let test = |recipe| decode_variant(&recipe, "/p/A.NEF").dead_test;
        // Saved edits before render version 3 keep the first test.
        assert_eq!(test(json!({ "exposure": 1 })), DeadTest::SameColour);
        assert_eq!(test(json!({ "renderVersion": 2 })), DeadTest::SameColour);
        assert_eq!(test(json!({ "renderVersion": 3 })), DeadTest::Adjacent);
        assert_eq!(test(json!({ "renderVersion": 9 })), DeadTest::Adjacent);
        assert_eq!(test(json!({ "renderVersion": 14 })), DeadTest::Adjacent);
        assert_eq!(test(json!({ "renderVersion": 15 })), DeadTest::Isolated);
        assert_eq!(
            test(json!({ "renderVersion": 16 })),
            DeadTest::IsolatedTexture
        );
        assert_eq!(
            test(json!({ "renderVersion": 17 })),
            DeadTest::IsolatedBlack
        );
        assert_eq!(
            test(json!({ "renderVersion": 18 })),
            DeadTest::IsolatedCross
        );
        assert_eq!(
            test(json!({ "renderVersion": 19 })),
            DeadTest::IsolatedMedian
        );
        // A never-edited photo renders as a new edit.
        assert_eq!(test(serde_json::Value::Null), DeadTest::IsolatedMedian);
        assert_eq!(test(json!({})), DeadTest::IsolatedMedian);
        let black = |recipe| decode_variant(&recipe, "/p/A.NEF").black;
        assert_eq!(black(json!({ "exposure": 1 })), BlackLevels::Clipped);
        assert_eq!(black(json!({ "renderVersion": 7 })), BlackLevels::Clipped);
        assert_eq!(black(json!({ "renderVersion": 8 })), BlackLevels::Unbiased);
        assert_eq!(black(json!({ "renderVersion": 10 })), BlackLevels::Unbiased);
        assert_eq!(
            black(json!({ "renderVersion": 11 })),
            BlackLevels::UnbiasedBorder
        );
        assert_eq!(
            black(json!({ "renderVersion": 25 })),
            BlackLevels::UnbiasedBorder
        );
        assert_eq!(
            black(json!({ "renderVersion": 26 })),
            BlackLevels::UnbiasedWide
        );
        assert_eq!(black(json!({})), BlackLevels::UnbiasedWide);
        let highlights = |recipe| decode_variant(&recipe, "/p/A.NEF").highlights;
        assert_eq!(
            highlights(json!({ "exposure": 1 })),
            HighlightRebuild::Offsets
        );
        assert_eq!(
            highlights(json!({ "renderVersion": 8 })),
            HighlightRebuild::Offsets
        );
        assert_eq!(
            highlights(json!({ "renderVersion": 9 })),
            HighlightRebuild::Ratios
        );
        assert_eq!(highlights(json!({})), HighlightRebuild::Ratios);
        let warp = |recipe| decode_variant(&recipe, "/p/A.DNG").warp_planes;
        assert_eq!(warp(json!({ "exposure": 1 })), WarpPlanes::Output);
        assert_eq!(warp(json!({ "renderVersion": 13 })), WarpPlanes::Output);
        assert_eq!(warp(json!({ "renderVersion": 14 })), WarpPlanes::Camera);
        assert_eq!(warp(json!({})), WarpPlanes::Camera);
        assert_eq!(
            decode_variant(&json!({}), "/p/A.dng").warp_planes,
            WarpPlanes::Camera
        );
        assert_eq!(
            decode_variant(&json!({}), "/p/A.NEF").warp_planes,
            WarpPlanes::Output
        );
        // A TIFF counts only when the RAW path takes it by its content.
        assert_eq!(
            decode_variant(&json!({}), "/p/missing.tif").warp_planes,
            WarpPlanes::Output
        );
        // The colour noise filter is decided as before.
        assert!(decode_variant(&json!({}), "/p/A.NEF").multiscale);
        assert!(!decode_variant(&json!({ "colorNoiseReduction": 25 }), "/p/A.NEF").multiscale);
    }

    /// `decode_alike` answers as comparing the two `decode_variant`s, also
    /// where the file's frames make versions develop alike.
    #[test]
    fn recipes_decode_alike_as_their_variants_compare() {
        let path = "/offline/decode-alike.CR3";
        let newest = crate::source_frame::VERSION;
        // Versions 0 and 1 develop one frame, 2 and 3 another.
        crate::source_facts::register(
            path,
            crate::source_facts::SourceFacts {
                version: crate::source_facts::VERSION,
                frames: Some((0..=newest).map(|v| v / 2 * 2).collect()),
                ..Default::default()
            },
        );
        let mut recipes = vec![
            serde_json::Value::Null,
            json!({}),
            json!({ "exposure": 1 }),
            json!({ "renderVersion": 8 }),
            json!({ "colorNoiseReduction": 25 }),
        ];
        recipes.extend((0..=newest).map(|v| json!({ "sourceFrameVersion": v, "exposure": 1 })));
        for a in &recipes {
            for b in &recipes {
                assert_eq!(
                    super::decode_alike(a, b, path),
                    decode_variant(a, path) == decode_variant(b, path),
                    "{a} / {b}"
                );
            }
        }
        crate::source_facts::forget(path);
    }
}

#[cfg(test)]
mod lossless_jpeg_tests {
    use super::lossless_jpeg;

    /// A CR2's raw image data (lossless JPEG, SOF3) is told from a preview
    /// (baseline SOF0, progressive SOF2) by its frame header, past the
    /// tables before it.
    #[test]
    fn only_a_lossless_frame_header_is_lossless() {
        let with = |sof: u8| {
            let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xC4, 0x00, 0x04, 0x00, 0x00];
            jpeg.extend([0xFF, sof, 0x00, 0x02]);
            jpeg
        };
        assert!(lossless_jpeg(&with(0xC3)));
        assert!(lossless_jpeg(&with(0xC7)));
        assert!(!lossless_jpeg(&with(0xC0)));
        assert!(!lossless_jpeg(&with(0xC2)));
        assert!(!lossless_jpeg(&[0xFF, 0xD8, 0xFF, 0xDA, 0x00, 0x02]));
        assert!(!lossless_jpeg(&[0x49, 0x49, 0x2A, 0x00]));
        assert!(!lossless_jpeg(&[0xFF, 0xD8, 0xFF]));
    }

    /// A TIFF RAW's lossless raw strip is no preview: the import dialog's
    /// probes (`priority_embedded_jpeg`, the grid's size check) would
    /// otherwise hand it to the image decoder, which copies the whole strip,
    /// i.e. most of the file, before it fails on the frame header.
    #[test]
    fn lossless_raw_data_is_no_preview_candidate() {
        let image = image::DynamicImage::new_rgb8(8, 6);
        let mut preview = std::io::Cursor::new(Vec::new());
        image
            .write_to(&mut preview, image::ImageFormat::Jpeg)
            .unwrap();
        let preview = preview.into_inner();
        // SOI, SOF3 (lossless), then the "raw data": larger than the preview.
        let mut raw = vec![0xFF, 0xD8, 0xFF, 0xC3, 0x00, 0x02];
        raw.resize(preview.len() * 4, 0x55);
        // One IFD: Compression 6, a strip (the raw data) and an old-style
        // JPEGInterchangeFormat (the preview).
        let entries: [(u16, u16, u32); 5] = [
            (259, 3, 6),
            (273, 4, 0),
            (279, 4, raw.len() as u32),
            (513, 4, 0),
            (514, 4, preview.len() as u32),
        ];
        let data_at = 8 + 2 + entries.len() * 12 + 4;
        let mut tiff = vec![0x49, 0x49, 0x2A, 0x00, 8, 0, 0, 0];
        tiff.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        for (tag, kind, value) in entries {
            let value = match tag {
                273 => data_at as u32,
                513 => (data_at + raw.len()) as u32,
                _ => value,
            };
            tiff.extend_from_slice(&tag.to_le_bytes());
            tiff.extend_from_slice(&kind.to_le_bytes());
            tiff.extend_from_slice(&1u32.to_le_bytes());
            tiff.extend_from_slice(&value.to_le_bytes());
        }
        tiff.extend_from_slice(&0u32.to_le_bytes());
        tiff.extend_from_slice(&raw);
        tiff.extend_from_slice(&preview);
        assert_eq!(
            super::tiff_jpeg_candidates(&tiff).unwrap(),
            vec![raw.as_slice(), preview.as_slice()]
        );
        let previews = || super::tiff_jpeg_previews(&tiff).unwrap();
        assert_eq!(previews().collect::<Vec<_>>(), vec![preview.as_slice()]);
        assert_eq!(
            previews().rev().collect::<Vec<_>>(),
            vec![preview.as_slice()]
        );
        assert_eq!(
            super::priority_embedded_jpeg(&tiff)
                .map(|jpeg| image::load_from_memory(&jpeg).unwrap().to_rgb8()),
            Some(image.to_rgb8())
        );
    }
}

#[cfg(test)]
mod transmission_fallback_tests {
    use super::*;

    /// DEVLOSS2: a RAW whose demosaic met a lost graphics device is not
    /// replaced by its camera JPEG.
    #[test]
    fn a_lost_device_ends_the_load_without_the_embedded_preview() {
        use rawtonic_rawdecode::demosaic::GivenUp;
        for given_up in [GivenUp::Cancelled, GivenUp::DeviceLost] {
            let error = classify_raw_develop_error("a.raf", given_up.into());
            assert!(ends_the_load(&error), "{error:#}");
        }
        let broken = classify_raw_develop_error("a.raf", anyhow!("truncated strip"));
        assert!(!ends_the_load(&broken));
    }

    #[test]
    fn unsupported_raw_formats_use_the_standard_load_failure() {
        let options = BaseImageOptions::default();
        let bytes = [0; 4096];
        for (path, format) in [
            ("photo.GPR", "GoPro GPR"),
            ("photo.aRq", "Sony Pixel Shift ARQ"),
        ] {
            let expected = format!("Unsupported RAW format: {format}");
            let error = load_base_image(&bytes, path, false, &options, None).unwrap_err();
            assert_eq!(error.to_string(), expected);
            let error =
                load_base_image_transmission(&bytes, path, &options, false, None).unwrap_err();
            assert!(format!("{error:#}").ends_with(&expected));
        }
    }

    /// A RAW whose sensor data cannot be developed has no transmission: the
    /// negative's decode fails with a clear reason instead of standing in a
    /// rendered embedded preview (review NG2B r1). The real case (a RAW
    /// that only opens through its embedded JPEG) needs a camera file the
    /// decoder rejects; this covers the error path the loader takes for it.
    #[test]
    fn an_undevelopable_raw_has_no_transmission_and_says_why() {
        let bytes = vec![0u8; 4096];
        let err = load_base_image_transmission(
            &bytes,
            "/scratch/undevelopable.NEF",
            &BaseImageOptions::default(),
            false,
            None,
        )
        .expect_err("no transmission");
        assert!(format!("{err:#}").contains(NO_TRANSMISSION), "{err:#}");
    }

    /// A RAF container whose embedded JPEG decodes but whose sensor data
    /// does not: the browser preview exists, the transmission does not.
    fn raf_with_only_a_jpeg() -> Vec<u8> {
        let mut jpeg = Vec::new();
        DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            64,
            48,
            image::Rgb([200, 120, 60]),
        ))
        .write_to(
            &mut std::io::Cursor::new(&mut jpeg),
            image::ImageFormat::Jpeg,
        )
        .unwrap();
        let mut bytes = vec![0u8; 128];
        bytes[..16].copy_from_slice(b"FUJIFILMCCD-RAW ");
        bytes[84..88].copy_from_slice(&128u32.to_be_bytes());
        bytes[88..92].copy_from_slice(&(jpeg.len() as u32).to_be_bytes());
        bytes.extend_from_slice(&jpeg);
        bytes
    }

    /// Review NG2B r2: every transmission loader, also the measured one a
    /// pasted Negative recipe reaches, refuses the embedded JPEG; the
    /// ordinary decode keeps its preview fallback.
    #[test]
    fn no_transmission_loader_stands_in_the_embedded_jpeg() {
        let bytes = raf_with_only_a_jpeg();
        let path = "/scratch/undevelopable.RAF";
        assert!(
            safe_embedded_preview_fallback(&bytes, path).is_some(),
            "the fixture's JPEG is usable"
        );
        let transmission = BaseImageOptions {
            raw_transmission: true,
            ..Default::default()
        };
        let err = load_base_image_measured(&bytes, path, false, &transmission, None)
            .expect_err("measured: no transmission");
        assert!(format!("{err:#}").contains(NO_TRANSMISSION), "{err:#}");
        let err = load_base_image_transmission(&bytes, path, &transmission, false, None)
            .expect_err("direct: no transmission");
        assert!(format!("{err:#}").contains(NO_TRANSMISSION), "{err:#}");
        let (shown, _) =
            load_base_image_measured(&bytes, path, false, &BaseImageOptions::default(), None)
                .expect("the ordinary decode shows the embedded preview");
        assert_eq!((shown.width(), shown.height()), (64, 48));
    }
}
