//! The develop recipe's version keys, read once (plan 2.1, notes:
//! plans/architecture-cleanup-2026-11.md).
//!
//! A recipe records which response of a tool it was made with
//! (`renderVersion`, `toneVersion`, …) so saved edits keep rendering as they
//! were made. Each key has one type here that reads it exactly as the
//! renderer always has (its default when missing, its clamp to the versions
//! this build knows) and names every gate a version opens, so no caller
//! compares a version with a bare number. The key names and the newest
//! versions stay with the tools they describe (`image_processing`,
//! `color_noise`, `edge_fringe`, …); their documentation is the history of
//! each response.
//!
//! [`RecipeVersions`] holds the photo-wide keys of one recipe; keys that
//! belong to a part of the recipe (a mask, a brush line, a light, a
//! selection) have their own types, read from that part.

use serde_json::Value;

use crate::image_processing as ip;

/// Reads `key` of `recipe` as a version: `missing` when absent (or not an
/// unsigned integer).
fn read(recipe: &Value, key: &str, missing: u64) -> u64 {
    recipe.get(key).and_then(Value::as_u64).unwrap_or(missing)
}

/// One step of a [`delta_chain`]: the version it starts at and how it
/// changes the tuning of the version before.
pub type DeltaStep<T> = (u64, fn(T) -> T);

/// Tuning values that a version selects, each version a change of the one
/// before: `first` for versions up to the first step, then every step
/// `(since, change)` with `since <= version` applied in order. The pattern of
/// `color_noise::Tuning::for_version`.
pub fn delta_chain<T>(version: u64, first: T, steps: &[DeltaStep<T>]) -> T {
    steps
        .iter()
        .filter(|(since, _)| *since <= version)
        .fold(first, |tuning, (_, change)| change(tuning))
}

/// The render version from which a geometry warp or straightening keeps
/// the negative (wide gamut) channels the source has
/// (`GeometryParams::keep_negative`; `renderVersion` 2).
pub const KEEP_NEGATIVE_RENDER_VERSION: u64 = 2;
/// The render version from which the large blur of Clarity, Dehaze and
/// Glow gets its whole radius at tile edges (`PreparedAdjustments::whole_blur_radius`;
/// `renderVersion` 2).
pub const WHOLE_BLUR_RADIUS_RENDER_VERSION: u64 = 2;
/// The render version from which the Classic and AgX looks' Color Grading
/// and Calibration follow their tool switches (`renderVersion` 2).
pub const LOOK_TOOL_SWITCHES_RENDER_VERSION: u64 = 2;

/// `renderVersion`: the render pipeline's fixes a recipe was made with
/// (`image_processing::RENDER_VERSION`). 1 when missing, never newer than
/// this renderer knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RenderVersion(u64);

impl RenderVersion {
    pub fn of(recipe: &Value) -> Self {
        Self(read(recipe, ip::RENDER_VERSION_KEY, 1).clamp(1, ip::RENDER_VERSION))
    }

    /// The version a recipe develops with: a new recipe's
    /// (`is_new_recipe`) is the newest, a saved one keeps its own.
    pub fn effective(recipe: &Value) -> Self {
        if ip::is_new_recipe(recipe) {
            Self(ip::RENDER_VERSION)
        } else {
            Self::of(recipe)
        }
    }

    pub fn get(self) -> u64 {
        self.0
    }

    /// Warps and straightening keep negative (wide gamut) channels.
    pub fn keeps_negative(self) -> bool {
        self.0 >= KEEP_NEGATIVE_RENDER_VERSION
    }

    /// The large blur gets its whole radius at tile edges.
    pub fn whole_blur_radius(self) -> bool {
        self.0 >= WHOLE_BLUR_RADIUS_RENDER_VERSION
    }

    /// The Classic and AgX looks' grading and calibration follow their tool
    /// switches.
    pub fn look_tool_switches(self) -> bool {
        self.0 >= LOOK_TOOL_SWITCHES_RENDER_VERSION
    }

    /// A dead photosite must also be darker than its adjacent samples of
    /// the other colours (`image_loader::DeadTest::Adjacent`).
    pub fn adjacent_dead_test(self) -> bool {
        self.0 >= crate::image_loader::DEAD_TEST_RENDER_VERSION
    }

    /// Hot and dead photosites are found by their isolation from the 5 × 5
    /// neighbourhood (`image_loader::DeadTest::Isolated`).
    pub fn isolated_defect_test(self) -> bool {
        self.0 >= crate::image_loader::ISOLATED_DEFECT_RENDER_VERSION
    }

    /// The isolation test also repairs dead photosites in busy texture
    /// (`image_loader::DeadTest::IsolatedTexture`).
    pub fn texture_dead_test(self) -> bool {
        self.0 >= crate::image_loader::TEXTURE_DEAD_RENDER_VERSION
    }

    /// Dead photosites at black in dark texture are repaired too where
    /// their neighbours stand clear of the photo's noise, and dead
    /// photosites take their neighbours' colour ratio
    /// (`image_loader::DeadTest::IsolatedBlack`).
    pub fn black_dead_test(self) -> bool {
        self.0 >= crate::image_loader::BLACK_DEAD_RENDER_VERSION
    }

    /// The rule for dead photosites at black takes a looser line guard,
    /// and dead green photosites take the other colours' ratio
    /// (`image_loader::DeadTest::IsolatedCross`).
    pub fn cross_dead_test(self) -> bool {
        self.0 >= crate::image_loader::CROSS_DEAD_RENDER_VERSION
    }

    /// A dead photosite takes the median of three repairs
    /// (`image_loader::DeadTest::IsolatedMedian`).
    pub fn median_dead_test(self) -> bool {
        self.0 >= crate::image_loader::MEDIAN_DEAD_RENDER_VERSION
    }

    /// Colours outside the output space keep their hue.
    pub fn gamut_mapping(self) -> bool {
        self.0 >= ip::GAMUT_MAPPING_RENDER_VERSION
    }

    /// The shader's `gamut_mapping`: 0 clipped per channel, 1 clipped at the
    /// colour's own hue, 2 eased towards the edge first. A non-RAW
    /// (`is_raw` false) takes 1 from `SOURCE_GAMUT_RENDER_VERSION`, so a
    /// rendered source's own colours on the edge of its space stay.
    pub fn gamut_mapping_uniform(self, is_raw: bool) -> u32 {
        if !is_raw && self.0 >= ip::SOURCE_GAMUT_RENDER_VERSION {
            1
        } else if self.0 >= ip::GAMUT_KNEE_RENDER_VERSION {
            2
        } else {
            u32::from(self.gamut_mapping())
        }
    }

    /// Exports render with the shader variant specialized for the recipe.
    pub fn specialized_export(self) -> bool {
        self.0 >= ip::SPECIALIZED_EXPORT_RENDER_VERSION
    }

    /// Exports compute the detail stage in a pass of their own.
    pub fn detail_pass_export(self) -> bool {
        self.0 >= ip::DETAIL_PASS_EXPORT_RENDER_VERSION
    }

    /// The geometry warp computes in f32.
    pub fn f32_warp(self) -> bool {
        self.0 >= ip::F32_WARP_RENDER_VERSION
    }

    /// The geometry warp runs on the GPU.
    pub fn gpu_warp(self) -> bool {
        self.0 >= ip::GPU_WARP_RENDER_VERSION
    }

    /// RAW shadows keep their means through the black clip
    /// (`image_loader::BlackLevels::Unbiased`).
    pub fn unbiased_black(self) -> bool {
        self.0 >= crate::image_loader::BLACK_RENDER_VERSION
    }

    /// The masked border's black levels replace a decoder's that spread too
    /// far (`image_loader::BlackLevels::UnbiasedBorder`).
    pub fn border_black(self) -> bool {
        self.0 >= crate::image_loader::BORDER_BLACK_RENDER_VERSION
    }

    /// RAW shadows keep their means over 13 × 13 blocks
    /// (`image_loader::BlackLevels::UnbiasedWide`).
    pub fn wide_black(self) -> bool {
        self.0 >= crate::image_loader::WIDE_BLACK_RENDER_VERSION
    }

    /// Clipped colours in larger partly clipped areas are rebuilt
    /// (`image_loader::HighlightRebuild::Ratios`).
    pub fn highlight_rebuild(self) -> bool {
        self.0 >= crate::image_loader::HIGHLIGHT_RENDER_VERSION
    }

    /// A DNG's embedded lens warp moves each camera plane by its own
    /// coefficients (`image_loader::WarpPlanes::Camera`).
    pub fn camera_plane_warp(self) -> bool {
        self.0 >= crate::image_loader::CAMERA_PLANE_WARP_RENDER_VERSION
    }

    /// RAWs at extended low ISOs get the default exposure of their capture
    /// gain.
    pub fn capture_gain(self) -> bool {
        self.0 >= crate::baseline_exposure::CAPTURE_GAIN_RENDER_VERSION
    }

    /// The neutral look keeps its black point at a scene level.
    pub fn scene_black(self) -> bool {
        self.0 >= crate::baseline_exposure::SCENE_BLACK_RENDER_VERSION
    }

    /// PQ and HLG highlights roll off into SDR white instead of clipping.
    pub fn hdr_rolloff(self) -> bool {
        self.0 >= crate::hdr_source::ROLLOFF_RENDER_VERSION
    }

    /// The neutral RAW look gets the base colour table (`base_colour`).
    pub fn base_colour(self) -> bool {
        self.0 >= crate::base_colour::BASE_COLOUR_RENDER_VERSION
    }

    /// How a white balance set in Kelvin is solved: with the limits of
    /// `WhiteLimits::DngSdk` from `camera_profile::LIMITED_WHITE_RENDER_VERSION`.
    pub fn white_limits(self) -> crate::color_calibration::WhiteLimits {
        if self.0 >= crate::camera_profile::LIMITED_WHITE_RENDER_VERSION {
            crate::color_calibration::WhiteLimits::DngSdk
        } else {
            crate::color_calibration::WhiteLimits::Unlimited
        }
    }

    /// How a white balance set in Kelvin is solved: `white_limits`, and from
    /// `camera_profile::PROFILE_WHITE_RENDER_VERSION` with the matrices of
    /// the camera profile that renders the photo.
    pub fn kelvin_solve(self) -> crate::camera_profile::KelvinSolve {
        crate::camera_profile::KelvinSolve {
            limits: self.white_limits(),
            profile_matrices: self.0 >= crate::camera_profile::PROFILE_WHITE_RENDER_VERSION,
        }
    }

    /// The neutral RAW look's bright warm colours bend towards yellow on
    /// their way to white (`path_to_white`).
    pub fn path_to_white(self) -> bool {
        self.0 >= crate::path_to_white::PATH_TO_WHITE_RENDER_VERSION
    }
}

/// The tone-slider response from which raised Shadows keep their local
/// contrast through a wider base (`toneVersion` 6).
pub const SHADOW_DETAIL_TONE_VERSION: u64 = 6;
/// The tone-slider response from which lowered Whites act at an
/// edge-aware local base (`toneVersion` 10).
pub const WHITES_LOCAL_BASE_TONE_VERSION: u64 = 10;
/// The tone-slider response from which lowered Whites reach only the bright
/// tones (`toneVersion` 12).
pub const WHITES_BRIGHT_REACH_TONE_VERSION: u64 = 12;
/// The tone-slider response from which raised Shadows lift the midtones less
/// and no longer boost the shadows' texture (`toneVersion` 13).
pub const SHADOWS_MIDTONE_CUT_TONE_VERSION: u64 = 13;
/// The tone-slider response from which lowered Highlights take a local base
/// that is edge-aware in log luminance (`toneVersion` 14).
pub const HIGHLIGHTS_EDGE_BASE_TONE_VERSION: u64 = 14;
/// The tone-slider response from which lowered Blacks' black point reaches
/// into the midtones (`toneVersion` 16).
pub const BLACKS_REACH_TONE_VERSION: u64 = 16;
/// The tone-slider response from which raised Whites move at the reference
/// editors' pace (`toneVersion` 17, `image_processing::whites_amount_v17`).
pub const WHITES_TRAVEL_TONE_VERSION: u64 = 17;
/// The tone-slider response from which lowered Blacks move at Capture One's
/// pace and reach its −100 (`toneVersion` 18,
/// `image_processing::blacks_amount_v18`).
pub const BLACKS_TRAVEL_TONE_VERSION: u64 = 18;
/// The tone-slider response from which raised Shadows' level does not fall
/// below the tonal blur's beside a strong edge (`toneVersion` 19).
pub const SHADOWS_EDGE_STOP_TONE_VERSION: u64 = 19;
/// The tone-slider response from which raised Shadows do not lift light
/// tones among thin dark detail (`toneVersion` 20).
pub const SHADOWS_LIGHT_GAPS_TONE_VERSION: u64 = 20;
/// The tone-slider response from which raised Shadows move at Camera Raw's
/// pace (`toneVersion` 21, `image_processing::shadows_amount_v21`).
pub const SHADOWS_TRAVEL_TONE_VERSION: u64 = 21;
/// The tone-slider response from which lowered Whites cap a pixel's offset
/// above its base, so strong edges keep less of a light rim (`toneVersion`
/// 22).
pub const WHITES_EDGE_CAP_TONE_VERSION: u64 = 22;
/// The tone-slider response from which raised Shadows and lowered
/// Highlights add a per-pixel anchor term to their gain, so deep shadows and
/// bright texture keep more local contrast (`toneVersion` 23).
pub const PIXEL_ANCHOR_TONE_VERSION: u64 = 23;
/// The tone-slider response from which lowered Highlights fall back to its
/// per-pixel response beside strong edges, so lit shapes on a dark ground
/// keep no rim (`toneVersion` 24).
pub const HIGHLIGHTS_EDGE_FALLBACK_TONE_VERSION: u64 = 24;
/// The tone-slider response from which raised Blacks and lowered Whites read
/// their level beside strong edges from the pixel's own side: raised Blacks
/// draws no dark line there, lowered Whites a much fainter light inner outline
/// (up to about 1 L* beside soft edges at −100) (`toneVersion` 25).
pub const EDGE_LEVEL_TONE_VERSION: u64 = 25;
/// The tone-slider response from which raised Shadows lifts less after
/// lowered Exposure, as Camera Raw's does (`toneVersion` 26).
pub const SHADOWS_EXPOSURE_TONE_VERSION: u64 = 26;
/// The tone-slider response from which raised Shadows reads its level with
/// the pixel's surroundings in view, so a dark area far below a light ground
/// is lifted up to its edge and the dark band beside that edge is much
/// weaker (`toneVersion` 27).
pub const SHADOWS_REGION_TONE_VERSION: u64 = 27;
/// The tone-slider response from which raised Shadows lifts deep shadows
/// further above +50, adapts to the frame's median luminance, softens its
/// mid-shadow reach and cut, and lifts dark areas up to their edge without
/// version 27's step or near-clip bounds (`toneVersion` 28).
pub const SHADOWS_DEEP_TONE_VERSION: u64 = 28;
/// The tone-slider response from which the RAW look's raised Whites and
/// lowered Blacks act per channel after the tone map, adapted to the photo
/// and to the change the other sliders made (`whites_blacks`;
/// `toneVersion` 29).
pub const ADAPTIVE_WHITES_BLACKS_TONE_VERSION: u64 = 29;
/// The tone-slider response from which the RAW look's lowered Highlights
/// and raised Shadows get a global correction towards Camera Raw: a weaker
/// Highlights pull where raised Exposure brightened the photo and a
/// luminance gain by the pixel's tone before the tone stage
/// (`highlights_shadows`; `toneVersion` 30).
pub const HIGHLIGHTS_SHADOWS_TONE_VERSION: u64 = 30;

/// `toneVersion` (`image_processing::TONE_VERSION`): 1 when missing, never
/// newer than this renderer knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ToneVersion(u64);

impl ToneVersion {
    pub fn of(recipe: &Value) -> Self {
        Self(read(recipe, ip::TONE_VERSION_KEY, 1).clamp(1, ip::TONE_VERSION))
    }

    /// The version the shader uniform (`GlobalAdjustments::tone_version`)
    /// carries.
    pub fn from_uniform(value: f32) -> Self {
        Self(value.round() as u64)
    }

    pub fn get(self) -> u64 {
        self.0
    }

    pub fn uniform(self) -> f32 {
        self.0 as f32
    }

    /// Raised Shadows keep their local contrast (wider base).
    pub fn shadow_detail(self) -> bool {
        self.0 >= SHADOW_DETAIL_TONE_VERSION
    }

    /// Lowered Whites act at an edge-aware local base.
    pub fn whites_local_base(self) -> bool {
        self.0 >= WHITES_LOCAL_BASE_TONE_VERSION
    }

    /// Lowered Whites reach only the bright tones.
    pub fn whites_bright_reach(self) -> bool {
        self.0 >= WHITES_BRIGHT_REACH_TONE_VERSION
    }

    /// Raised Shadows lift the midtones less, without a texture boost.
    pub fn shadows_midtone_cut(self) -> bool {
        self.0 >= SHADOWS_MIDTONE_CUT_TONE_VERSION
    }

    /// Lowered Highlights take a local base that a neighbour across a strong
    /// edge hardly pulls.
    pub fn highlights_edge_base(self) -> bool {
        self.0 >= HIGHLIGHTS_EDGE_BASE_TONE_VERSION
    }

    /// Lowered Blacks' black point reaches into the midtones (up to L* 80).
    pub fn blacks_reach(self) -> bool {
        self.0 >= BLACKS_REACH_TONE_VERSION
    }

    /// Raised Shadows leave no light rim on the bright side of a strong edge.
    pub fn shadows_edge_stop(self) -> bool {
        self.0 >= SHADOWS_EDGE_STOP_TONE_VERSION
    }

    /// Raised Shadows leave light tones among thin dark detail as they are.
    pub fn shadows_light_gaps(self) -> bool {
        self.0 >= SHADOWS_LIGHT_GAPS_TONE_VERSION
    }

    /// Lowered Whites cap a pixel's offset above its base (light rims at
    /// strong edges).
    pub fn whites_edge_cap(self) -> bool {
        self.0 >= WHITES_EDGE_CAP_TONE_VERSION
    }

    /// Raised Shadows and lowered Highlights add a per-pixel anchor term to
    /// their gain (deep-shadow and bright local contrast).
    pub fn pixel_anchor(self) -> bool {
        self.0 >= PIXEL_ANCHOR_TONE_VERSION
    }

    /// Lowered Highlights fall back to its per-pixel response beside strong
    /// edges (no rim inside lit shapes).
    pub fn highlights_edge_fallback(self) -> bool {
        self.0 >= HIGHLIGHTS_EDGE_FALLBACK_TONE_VERSION
    }

    /// Raised Blacks and lowered Whites read their level beside strong edges
    /// from the pixel's own side.
    pub fn edge_level(self) -> bool {
        self.0 >= EDGE_LEVEL_TONE_VERSION
    }

    /// Raised Shadows lifts less after lowered Exposure.
    pub fn shadows_exposure(self) -> bool {
        self.0 >= SHADOWS_EXPOSURE_TONE_VERSION
    }

    /// Raised Shadows reads its level from the pixel's region.
    pub fn shadows_region(self) -> bool {
        self.0 >= SHADOWS_REGION_TONE_VERSION
    }

    /// Raised Shadows uses tone version 28's deep-shadow lift, median-key
    /// adaptation and unbounded dark-area level.
    pub fn shadows_deep(self) -> bool {
        self.0 >= SHADOWS_DEEP_TONE_VERSION
    }

    /// The RAW look's raised Whites and lowered Blacks use tone version
    /// 29's adaptive per-channel model (`whites_blacks`).
    pub fn adaptive_whites_blacks(self) -> bool {
        self.0 >= ADAPTIVE_WHITES_BLACKS_TONE_VERSION
    }

    /// The RAW look's lowered Highlights and raised Shadows get tone
    /// version 30's correction (`highlights_shadows`).
    pub fn highlights_shadows(self) -> bool {
        self.0 >= HIGHLIGHTS_SHADOWS_TONE_VERSION
    }

    /// The Whites amount (recipe units) the renderer applies for the slider
    /// value `value`: from version 17 raised Whites follow the reference
    /// editors' travel.
    pub fn whites_amount(self, value: f64) -> f64 {
        if self.0 >= WHITES_TRAVEL_TONE_VERSION {
            ip::whites_amount_v17(value)
        } else {
            ip::whites_amount_v1(value)
        }
    }

    /// The slider value that renders the Whites amount `amount` (the inverse
    /// of [`Self::whites_amount`]).
    pub fn whites_value(self, amount: f64) -> f64 {
        if self.0 >= WHITES_TRAVEL_TONE_VERSION {
            ip::whites_value_v17(amount)
        } else {
            amount
        }
    }

    /// The Shadows amount (recipe units, version 20's slider value) the
    /// renderer applies for the slider value `value`: from version 21 raised
    /// Shadows follow Camera Raw's travel.
    pub fn shadows_amount(self, value: f64) -> f64 {
        if self.0 >= SHADOWS_TRAVEL_TONE_VERSION {
            ip::shadows_amount_v21(value)
        } else {
            value
        }
    }

    /// The slider value that renders the Shadows amount `amount` (the
    /// inverse of [`Self::shadows_amount`]).
    pub fn shadows_value(self, amount: f64) -> f64 {
        if self.0 >= SHADOWS_TRAVEL_TONE_VERSION {
            ip::shadows_value_v21(amount)
        } else {
            amount
        }
    }

    /// The Blacks amount (recipe units, version 16's slider value; −200 is
    /// the end of version 18's reach) that the RAW look's black point
    /// applies for the slider value `value`: from version 18 lowered Blacks
    /// follow Capture One's travel.
    pub fn blacks_amount(self, value: f64) -> f64 {
        if self.0 >= BLACKS_TRAVEL_TONE_VERSION {
            ip::blacks_amount_v18(value)
        } else {
            value
        }
    }

    /// The slider value that renders the Blacks amount `amount` (the inverse
    /// of [`Self::blacks_amount`]; amounts beyond the version's reach end at
    /// −100).
    pub fn blacks_value(self, amount: f64) -> f64 {
        if self.0 >= BLACKS_TRAVEL_TONE_VERSION {
            ip::blacks_value_v18(amount)
        } else {
            amount.max(-100.0)
        }
    }
}

/// `sharpenVersion` (`image_processing::SHARPEN_VERSION`): 1 when missing,
/// never newer than this renderer knows. Its responses are told apart in
/// the shader.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SharpenVersion(u64);

impl SharpenVersion {
    pub fn of(recipe: &Value) -> Self {
        Self(read(recipe, ip::SHARPEN_VERSION_KEY, 1).clamp(1, ip::SHARPEN_VERSION))
    }

    pub fn get(self) -> u64 {
        self.0
    }
}

/// The luminance noise reduction that also takes out isolated specks
/// (`lumaNoiseVersion` 2).
pub const SPECK_LUMA_NOISE_VERSION: u64 = 2;

/// The luminance noise reduction set by the noise of the flattest blocks
/// (`lumaNoiseVersion` 3, `noise_level::measure_blocks`).
pub const BLOCK_LEVEL_LUMA_NOISE_VERSION: u64 = 3;

/// `lumaNoiseVersion` (`image_processing::LUMA_NOISE_VERSION`): 1 when
/// missing, never newer than this renderer knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LumaNoiseVersion(u64);

impl LumaNoiseVersion {
    pub fn of(recipe: &Value) -> Self {
        Self(read(recipe, ip::LUMA_NOISE_VERSION_KEY, 1).clamp(1, ip::LUMA_NOISE_VERSION))
    }

    pub fn get(self) -> u64 {
        self.0
    }

    /// Isolated luminance specks are taken out.
    pub fn removes_specks(self) -> bool {
        self.0 >= SPECK_LUMA_NOISE_VERSION
    }

    /// The noise level comes from the flattest blocks of every pixel
    /// (`noise_level::measure_blocks`) instead of single-pixel samples.
    pub fn block_level(self) -> bool {
        self.0 >= BLOCK_LEVEL_LUMA_NOISE_VERSION
    }
}

/// `colorNoiseVersion` (`color_noise::VERSION`): never newer than this
/// renderer knows; without the key 1 (the cross-bilateral filter) for
/// recipes that set `colorNoiseReduction` and non-RAW photos; for RAW
/// recipes that leave it to the default the newest when the recipe is new
/// (`image_processing::is_new_recipe`), `color_noise::KEYLESS_EDIT_VERSION`
/// for a saved edit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ColorNoiseVersion(u64);

impl ColorNoiseVersion {
    pub fn of(recipe: &Value, is_raw: bool) -> Self {
        Self(
            match recipe
                .get(crate::color_noise::VERSION_KEY)
                .and_then(Value::as_u64)
            {
                Some(version) => version.clamp(1, crate::color_noise::VERSION),
                None if is_raw
                    && recipe
                        .get(rawtonic_recipe::detail::COLOR_NOISE_REDUCTION.name())
                        .is_none() =>
                {
                    if crate::image_processing::is_new_recipe(recipe) {
                        crate::color_noise::VERSION
                    } else {
                        crate::color_noise::KEYLESS_EDIT_VERSION
                    }
                }
                None => 1,
            },
        )
    }

    pub fn get(self) -> u64 {
        self.0
    }

    /// The multi-scale filter (`color_noise::MULTISCALE_VERSION`), not the
    /// cross-bilateral one.
    pub fn multiscale(self) -> bool {
        self.0 >= crate::color_noise::MULTISCALE_VERSION
    }

    /// The shader's filter selector: the multi-scale filter's version − 1,
    /// 0 for the cross-bilateral filter.
    pub fn uniform(self) -> f32 {
        if self.multiscale() {
            (self.0 - 1) as f32
        } else {
            0.0
        }
    }
}

/// `defringeVersion` (`image_processing::DEFRINGE_VERSION`): 1 when missing,
/// never newer than this renderer knows. Told apart in the shader.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DefringeVersion(u64);

impl DefringeVersion {
    pub fn of(recipe: &Value) -> Self {
        Self(read(recipe, ip::DEFRINGE_VERSION_KEY, 1).clamp(1, ip::DEFRINGE_VERSION))
    }

    pub fn get(self) -> u64 {
        self.0
    }
}

/// `manualCaVersion` (`image_processing::MANUAL_CA_VERSION`): 1 when
/// missing, never newer than this renderer knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ManualCaVersion(u64);

/// The sampling from which the manual chromatic aberration sliders read red
/// and blue at their sub-pixel position (`manualCaVersion` 2).
pub const SUBPIXEL_MANUAL_CA_VERSION: u64 = 2;

impl ManualCaVersion {
    pub fn of(recipe: &Value) -> Self {
        Self(read(recipe, ip::MANUAL_CA_VERSION_KEY, 1).clamp(1, ip::MANUAL_CA_VERSION))
    }

    pub fn get(self) -> u64 {
        self.0
    }

    /// Red and blue are sampled bilinearly at their shifted position;
    /// earlier recipes round it to a whole pixel.
    pub fn subpixel(self) -> bool {
        self.0 >= SUBPIXEL_MANUAL_CA_VERSION
    }
}

/// The B&W mix that lowers more strongly the further a slider is pulled
/// (`bwVersion` 2).
pub const STRONG_PULL_BW_VERSION: u64 = 2;

/// `bwVersion` (`image_processing::BW_VERSION`): 1 when missing, never newer
/// than this renderer knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BwVersion(u64);

impl BwVersion {
    pub fn of(recipe: &Value) -> Self {
        Self(read(recipe, ip::BW_VERSION_KEY, 1).clamp(1, ip::BW_VERSION))
    }

    pub fn get(self) -> u64 {
        self.0
    }

    /// The mix lowers more strongly the further a slider is pulled.
    pub fn strong_pull(self) -> bool {
        self.0 >= STRONG_PULL_BW_VERSION
    }
}

/// `hslVersion` (`image_processing::HSL_VERSION`): the colour mixer's
/// response, 1 when missing, never newer than this renderer knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct HslVersion(u64);

impl HslVersion {
    pub fn of(recipe: &Value) -> Self {
        Self(read(recipe, ip::HSL_VERSION_KEY, 1).clamp(1, ip::HSL_VERSION))
    }

    pub fn get(self) -> u64 {
        self.0
    }

    /// The value the shader reads (`hsl[0]` of the photo's adjustments,
    /// `HslColor::response`): the version − 1, so recipes of the first
    /// response keep their uniform bytes.
    pub fn uniform(self) -> f32 {
        (self.0 - 1) as f32
    }
}

/// `colorGradingVersion` (`image_processing::COLOR_GRADING_VERSION`): the
/// colour grading response (`color_grading::lut`), 1 when missing, never
/// newer than this renderer knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ColorGradingVersion(u64);

impl ColorGradingVersion {
    /// The first response (recipes without the key).
    pub const FIRST: Self = Self(1);

    pub fn of(recipe: &Value) -> Self {
        Self(read(recipe, ip::COLOR_GRADING_VERSION_KEY, 1).clamp(1, ip::COLOR_GRADING_VERSION))
    }

    pub fn get(self) -> u64 {
        self.0
    }

    /// Shadows and Highlights wheels with their own hue directions and
    /// ranges, Balance per wheel, the Highlights luminance that keeps white
    /// (`colorGradingVersion` 2).
    pub fn per_wheel(self) -> bool {
        self.0 >= 2
    }

    /// The graded colour limited per channel to the sRGB cube, the
    /// Luminance sliders as a curve per channel, the change of Shadows and
    /// Highlights tints above saturation 50, own hue tables for Midtones
    /// and Global (`colorGradingVersion` 3).
    pub fn per_channel(self) -> bool {
        self.0 >= 3
    }

    /// The tint also applied to each channel by its own lightness, mixed in
    /// with the shader's `GRADING_CHANNEL_WEIGHT`, so a tint depends on the
    /// colour it lands on as Camera Raw's does; the four atlas hues of every
    /// wheel refitted for it (`colorGradingVersion` 4).
    pub fn tint_per_channel(self) -> bool {
        self.0 >= 4
    }
}

/// The film grain (`grainVersion` 3).
pub const FILM_GRAIN_VERSION: u64 = 3;
/// Film grain with as many dark as bright grains and its shadows raised
/// (`grainVersion` 4).
pub const SYMMETRIC_GRAIN_VERSION: u64 = 4;

/// `lutVersion` (`lut::LUT_VERSION`): 1 when missing, never newer than this
/// renderer knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LutVersion(u64);

/// The reading from which a .cube's own domain and a shaper before
/// `LUT_3D_SIZE` apply (`lut::Lut::file_stage`; `lutVersion` 2).
pub const FILE_STAGE_LUT_VERSION: u64 = 2;

impl LutVersion {
    pub fn of(recipe: &Value) -> Self {
        Self(read(recipe, crate::lut::LUT_VERSION_KEY, 1).clamp(1, crate::lut::LUT_VERSION))
    }

    pub fn get(self) -> u64 {
        self.0
    }

    /// The table is read through the stage the earlier reader ignored.
    pub fn file_stage(self) -> bool {
        self.0 >= FILE_STAGE_LUT_VERSION
    }

    /// A built-in (scene-referred) look on a black-and-white photo reads
    /// the photo's grey and colour grading follows it, so the photo stays
    /// black and white with the look's tint; earlier recipes' looks read
    /// the colour before black and white and replaced the grey and the
    /// grading (BWLUT1).
    pub fn bw_reads_grey(self) -> bool {
        self.0 >= BW_GREY_LUT_VERSION
    }

    /// A built-in (scene-referred) look on a colour photo takes the place
    /// of the base look's colour before colour grading, vignetting and the
    /// layers' grading, which follow it (Camera Raw's order); earlier
    /// recipes' looks came after them and replaced them at Amount 100 %
    /// (BWLUT2, LOOKGR1).
    pub fn colour_look_first(self) -> bool {
        self.0 >= COLOUR_LOOK_FIRST_LUT_VERSION
    }
}

/// The reading from which a scene-referred look on a black-and-white photo
/// reads the grey (`LutVersion::bw_reads_grey`; `lutVersion` 3).
pub const BW_GREY_LUT_VERSION: u64 = 3;
/// The reading from which a scene-referred look on a colour photo comes
/// before colour grading and vignetting (`LutVersion::colour_look_first`;
/// `lutVersion` 4).
pub const COLOUR_LOOK_FIRST_LUT_VERSION: u64 = 4;

/// Colour grading that changes the photo (`color_grading::Grading::is_neutral`
/// on the recipe's wheels).
fn grades_colour(grading: Option<&Value>) -> bool {
    let Some(grading) = grading else {
        return false;
    };
    ["shadows", "midtones", "highlights", "global"]
        .iter()
        .any(|wheel| {
            let value = |key: &str| grading[*wheel][key].as_f64().unwrap_or(0.0);
            value("saturation") > 0.0 || value("luminance") != 0.0
        })
}

/// Whether `recipe`'s built-in look has an older reading that renders it
/// exactly as the current one: no black and white (version 3 changed the
/// look on B&W), colour grading neutral on the photo and every layer and no
/// vignette (version 4 put the look before them). The built-in looks are
/// tables over the unit domain, which versions 1 and 2 read alike.
pub fn look_reading_promotable(recipe: &Value) -> bool {
    let has_look = recipe["lutPath"]
        .as_str()
        .is_some_and(|path| !path.is_empty())
        && recipe["lutIsSceneReferred"].as_bool().unwrap_or(false);
    let layers_grade = recipe["masks"].as_array().is_some_and(|layers| {
        layers
            .iter()
            .any(|layer| grades_colour(layer["adjustments"].get("colorGrading")))
    });
    has_look
        && LutVersion::of(recipe).get() < crate::lut::LUT_VERSION
        && !recipe["blackAndWhite"].as_bool().unwrap_or(false)
        && !grades_colour(recipe.get("colorGrading"))
        && !layers_grade
        && recipe["vignetteAmount"].as_f64().unwrap_or(0.0) == 0.0
}

/// LOOKGR2: a recipe whose built-in look has an older reading moves to the
/// current one (`lut::LUT_VERSION`) where that renders it alike
/// ([`look_reading_promotable`]), before an edit, paste, preset, style or
/// live change applies to it, so black and white, grading and a vignette
/// set afterwards render as on a new edit; the photograph never changes on
/// its own. A recipe whose old reading hides something keeps it (choosing
/// the look again moves it). Returns whether it moved. The editor applies
/// the same rule (`promoteLookReading`, src/utils/adjustments.ts).
pub fn promote_look_reading(recipe: &mut Value) -> bool {
    if !look_reading_promotable(recipe) {
        return false;
    }
    recipe[crate::lut::LUT_VERSION_KEY] = Value::from(crate::lut::LUT_VERSION);
    true
}

/// `grainVersion` (`image_processing::GRAIN_VERSION`): 1 when missing, never
/// newer than this renderer knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GrainVersion(u64);

impl GrainVersion {
    pub fn of(recipe: &Value) -> Self {
        Self(read(recipe, ip::GRAIN_VERSION_KEY, 1).clamp(1, ip::GRAIN_VERSION))
    }

    /// The version the shader uniform (`GlobalAdjustments::grain_version`)
    /// carries.
    pub fn from_uniform(value: u32) -> Self {
        Self(u64::from(value))
    }

    pub fn get(self) -> u64 {
        self.0
    }

    pub fn uniform(self) -> u32 {
        self.0 as u32
    }

    /// Film grain (Boolean-model grains per dye layer).
    pub fn film(self) -> bool {
        self.0 >= FILM_GRAIN_VERSION
    }

    /// Film grain from the symmetric tile (`film_grain::symmetric_grain_tile`)
    /// with the shadow weight (shader `film_shadow_weight`).
    pub fn symmetric(self) -> bool {
        self.0 >= SYMMETRIC_GRAIN_VERSION
    }
}

/// Clarity measured against an edge-aware base (`clarityVersion` 2).
pub const EDGE_AWARE_CLARITY_VERSION: u64 = 2;

/// Clarity's base from a reduced grid (`clarityVersion` 4).
pub const REDUCED_BASE_CLARITY_VERSION: u64 = 4;

/// Clarity's base from level fields, clipped before blurring
/// (`clarityVersion` 5).
pub const LEVEL_FIELD_CLARITY_VERSION: u64 = 5;

/// `clarityVersion` (`image_processing::CLARITY_VERSION`): 1 when missing,
/// never newer than this renderer knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ClarityVersion(u64);

impl ClarityVersion {
    pub fn of(recipe: &Value) -> Self {
        Self(read(recipe, ip::CLARITY_VERSION_KEY, 1).clamp(1, ip::CLARITY_VERSION))
    }

    /// The version the shader uniform (`GlobalAdjustments::clarity_version`)
    /// carries.
    pub fn from_uniform(value: u32) -> Self {
        Self(u64::from(value))
    }

    pub fn get(self) -> u64 {
        self.0
    }

    pub fn uniform(self) -> u32 {
        self.0 as u32
    }

    /// Clarity's band is measured against an edge-aware base.
    pub fn edge_aware(self) -> bool {
        self.0 >= EDGE_AWARE_CLARITY_VERSION
    }

    /// The base's large-scale mean log luminance comes from a reduced grid
    /// (gpu crate `clarity_base`), not from the full-resolution large blur.
    pub fn reduced_base(self) -> bool {
        self.0 >= REDUCED_BASE_CLARITY_VERSION
    }

    /// The base is the pixel's level plus the blurred, clipped offsets of
    /// its surroundings from it, read from level fields (gpu crate
    /// `clarity_base`, `ClarityBasePasses::level_field`).
    pub fn level_field(self) -> bool {
        self.0 >= LEVEL_FIELD_CLARITY_VERSION
    }
}

/// Temperature with the references' brightness and magenta coupling and
/// warm range (`temperatureVersion` 2).
pub const COUPLED_TEMPERATURE_VERSION: u64 = 2;

/// `temperatureVersion` (`image_processing::TEMPERATURE_VERSION`): 1 when
/// missing, never newer than this renderer knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TemperatureVersion(u64);

impl TemperatureVersion {
    pub fn of(recipe: &Value) -> Self {
        Self(read(recipe, ip::TEMPERATURE_VERSION_KEY, 1).clamp(1, ip::TEMPERATURE_VERSION))
    }

    pub fn get(self) -> u64 {
        self.0
    }

    /// The version the shader uniform carries (bits 0–7 of
    /// `GlobalAdjustments::temperature_version`).
    pub fn uniform(self) -> u32 {
        self.0 as u32
    }

    /// The Temperature slider brightens when warming, darkens when cooling
    /// and adds magenta towards the warm end (shader `apply_white_balance_v2`).
    pub fn coupled(self) -> bool {
        self.0 >= COUPLED_TEMPERATURE_VERSION
    }
}

/// `tintVersion` (`image_processing::TINT_VERSION`): 1 when missing, never
/// newer than this renderer knows. 2 = Camera Raw's travel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TintVersion(u64);

impl TintVersion {
    pub fn of(recipe: &Value) -> Self {
        Self(read(recipe, ip::TINT_VERSION_KEY, 1).clamp(1, ip::TINT_VERSION))
    }

    pub fn get(self) -> u64 {
        self.0
    }

    /// The version the shader uniform carries (bits 8–15 of
    /// `GlobalAdjustments::temperature_version`).
    pub fn uniform(self) -> u32 {
        self.0 as u32
    }
}

/// Vibrance weighted by hue and chroma in Oklab (`vibranceVersion` 2).
pub const OKLAB_VIBRANCE_VERSION: u64 = 2;
/// Raised Vibrance limited to the working gamut (`vibranceVersion` 3).
pub const GAMUT_VIBRANCE_VERSION: u64 = 3;

/// `vibranceVersion` (`image_processing::VIBRANCE_VERSION`): 1 when missing,
/// never newer than this renderer knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct VibranceVersion(u64);

impl VibranceVersion {
    pub fn of(recipe: &Value) -> Self {
        Self(read(recipe, ip::VIBRANCE_VERSION_KEY, 1).clamp(1, ip::VIBRANCE_VERSION))
    }

    pub fn get(self) -> u64 {
        self.0
    }

    /// The version the shader uniform (`GlobalAdjustments::vibrance_version`)
    /// carries.
    pub fn uniform(self) -> u32 {
        self.0 as u32
    }

    pub fn from_uniform(value: u32) -> Self {
        Self(u64::from(value))
    }

    /// Vibrance is weighted by Oklab hue and chroma.
    pub fn oklab(self) -> bool {
        self.0 >= OKLAB_VIBRANCE_VERSION
    }

    /// Raised Vibrance stops softly at the working gamut.
    pub fn gamut_limited(self) -> bool {
        self.0 >= GAMUT_VIBRANCE_VERSION
    }
}

/// Lowered Dehaze as a veil fitted to Camera Raw's (`dehazeVersion` 2).
pub const VEIL_DEHAZE_VERSION: u64 = 2;
/// Dehaze adapted to the photo's airlight (`dehazeVersion` 3).
pub const AIRLIGHT_DEHAZE_VERSION: u64 = 3;
/// Dehaze's local band and regional haze from the level fields
/// (`dehazeVersion` 4).
pub const LEVEL_FIELD_DEHAZE_VERSION: u64 = 4;

/// `dehazeVersion` (`image_processing::DEHAZE_VERSION`): 1 when missing,
/// never newer than this renderer knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DehazeVersion(u64);

impl DehazeVersion {
    pub fn of(recipe: &Value) -> Self {
        Self(read(recipe, ip::DEHAZE_VERSION_KEY, 1).clamp(1, ip::DEHAZE_VERSION))
    }

    pub fn get(self) -> u64 {
        self.0
    }

    /// The version the shader uniform (`GlobalAdjustments::dehaze_version`)
    /// carries.
    pub fn uniform(self) -> u32 {
        self.0 as u32
    }

    pub fn from_uniform(value: u32) -> Self {
        Self(u64::from(value))
    }

    /// Lowering Dehaze lays a veil (shader `apply_dehaze_lower_v2`).
    pub fn veil(self) -> bool {
        self.0 >= VEIL_DEHAZE_VERSION
    }

    /// Dehaze adapts to the photo's airlight (shader
    /// `apply_dehaze_lower_v3`, `apply_dehaze_raise_v3`).
    pub fn airlight(self) -> bool {
        self.0 >= AIRLIGHT_DEHAZE_VERSION
    }

    /// Dehaze measures its local band and regional haze against the
    /// surroundings' clipped offsets from the pixel's level (the level
    /// fields Clarity version 5 reads, gpu crate `clarity_base`), not
    /// against a plain blur (shader `apply_dehaze_raise_v4`,
    /// `apply_dehaze_lower_v4`).
    pub fn level_field(self) -> bool {
        self.0 >= LEVEL_FIELD_DEHAZE_VERSION
    }

    /// The version the shader uniform carries beside the recipe's Clarity:
    /// Clarity versions 2–4 keep their own mean log luminance or block field
    /// where the level fields would go (the large blur's alpha), so beside
    /// them a level-field Dehaze renders as version 3, whether or not
    /// Clarity is moved (only a paste of Dehaze onto an older edit makes
    /// such a recipe).
    pub fn uniform_beside(self, clarity: ClarityVersion) -> u32 {
        if self.level_field() && clarity.edge_aware() && !clarity.level_field() {
            AIRLIGHT_DEHAZE_VERSION as u32
        } else {
            self.uniform()
        }
    }
}

/// `structureVersion` (`image_processing::STRUCTURE_VERSION`): 1 when
/// missing, never newer than this renderer knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct StructureVersion(u64);

impl StructureVersion {
    pub fn of(recipe: &Value) -> Self {
        Self(read(recipe, ip::STRUCTURE_VERSION_KEY, 1).clamp(1, ip::STRUCTURE_VERSION))
    }

    pub fn get(self) -> u64 {
        self.0
    }

    /// The Structure amount (recipe units) the renderer applies for the
    /// slider value `value` (`image_processing::structure_amount`).
    pub fn amount(self, value: f64) -> f64 {
        if self.0 >= ip::STRUCTURE_MULTI_SCALE_VERSION {
            ip::structure_amount_v2(value)
        } else if self.0 >= ip::STRUCTURE_EDGE_AWARE_VERSION {
            ip::structure_amount_v3(value)
        } else if self.0 >= ip::STRUCTURE_TRAVEL_VERSION {
            ip::structure_amount_v2(value)
        } else {
            ip::structure_amount_v1(value)
        }
    }

    /// The version the shader uniform (`GlobalAdjustments::structure_version`)
    /// carries.
    pub fn from_uniform(value: u32) -> Self {
        Self(u64::from(value))
    }

    pub fn uniform(self) -> u32 {
        self.0 as u32
    }

    /// Structure's fine band is measured against an edge-aware base (version 3+).
    pub fn edge_aware(self) -> bool {
        self.0 >= ip::STRUCTURE_EDGE_AWARE_VERSION
    }

    /// Structure's band is the fixed-in-pixels two-scale level-field high-pass
    /// (version 4+, shader `apply_structure_v4`).
    pub fn multi_scale(self) -> bool {
        self.0 >= ip::STRUCTURE_MULTI_SCALE_VERSION
    }
}

/// Edge-fringe treatments (`fringeVersion`, `edge_fringe::VERSION`).
pub mod fringe {
    /// 7 × 7 windows (and, from 3, colour lines) on low-noise photos.
    pub const WIDE_WINDOWS: u64 = 2;
    /// The colour-line stage.
    pub const COLOUR_LINES: u64 = 3;
    /// Chromatic aberration across strong edges corrected first.
    pub const AXIAL: u64 = 4;
    /// Computed on the GPU.
    pub const GPU: u64 = 5;
    /// 7 × 7 windows also on photos of moderate noise.
    pub const MODERATE_NOISE_WINDOWS: u64 = 6;
    /// The luminance stage keeps each pixel's luminance.
    pub const KEEP_LUMINANCE: u64 = 7;
}

/// `fringeVersion` (`edge_fringe::VERSION`): 0 (no pass) when missing, never
/// newer than this renderer knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FringeVersion(u64);

impl FringeVersion {
    pub fn of(recipe: &Value) -> Self {
        Self::clamped(read(recipe, crate::edge_fringe::VERSION_KEY, 0))
    }

    /// `version`, never newer than this renderer knows.
    pub fn clamped(version: u64) -> Self {
        Self(version.min(crate::edge_fringe::VERSION))
    }

    /// A version carried along as a number.
    pub fn from_raw(version: u64) -> Self {
        Self(version)
    }

    pub fn get(self) -> u64 {
        self.0
    }

    /// The recipe has the pass.
    pub fn enabled(self) -> bool {
        self.0 > 0
    }

    pub fn wide_windows(self) -> bool {
        self.0 >= fringe::WIDE_WINDOWS
    }

    pub fn colour_lines(self) -> bool {
        self.0 >= fringe::COLOUR_LINES
    }

    pub fn axial(self) -> bool {
        self.0 >= fringe::AXIAL
    }

    pub fn gpu(self) -> bool {
        self.0 >= fringe::GPU
    }

    pub fn moderate_noise_windows(self) -> bool {
        self.0 >= fringe::MODERATE_NOISE_WINDOWS
    }

    pub fn keeps_luminance(self) -> bool {
        self.0 >= fringe::KEEP_LUMINANCE
    }
}

/// The automatic lateral CA estimate refined at full resolution and applied
/// only when trustworthy (`autoCaVersion` 2).
pub const REFINED_AUTO_CA_VERSION: u64 = 2;
/// The estimate that competes with the lens data's own lateral CA
/// correction (`autoCaVersion` 3).
pub const COMPETING_AUTO_CA_VERSION: u64 = 3;

/// `autoCaVersion` (`lateral_ca::VERSION`): 1 when missing, never newer than
/// this renderer knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AutoCaVersion(u64);

impl AutoCaVersion {
    pub fn of(recipe: &Value) -> Self {
        Self(read(recipe, crate::lateral_ca::VERSION_KEY, 1).clamp(1, crate::lateral_ca::VERSION))
    }

    /// A version carried along as a number (`GeometryParams::auto_ca_version`).
    pub fn from_raw(version: u64) -> Self {
        Self(version)
    }

    pub fn get(self) -> u64 {
        self.0
    }

    /// Refined at full resolution, shared from the photo with its reduced
    /// previews, applied by default where the lens has no CA data.
    pub fn refined(self) -> bool {
        self.0 >= REFINED_AUTO_CA_VERSION
    }

    /// Competes with the lens data's own lateral CA correction.
    pub fn competes(self) -> bool {
        self.0 >= COMPETING_AUTO_CA_VERSION
    }
}

/// The camera CA data that include Panasonic's (`cameraCaVersion` 1).
pub const PANASONIC_CAMERA_CA_VERSION: u64 = 1;

/// `cameraCaVersion` (`embedded_lens::CA_VERSION`): 0 when missing, never
/// newer than this renderer knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CameraCaVersion(u64);

impl CameraCaVersion {
    pub fn of(recipe: &Value) -> Self {
        Self(
            read(recipe, crate::embedded_lens::CA_VERSION_KEY, 0)
                .min(crate::embedded_lens::CA_VERSION),
        )
    }

    /// A version carried along as a number.
    pub fn from_raw(version: u64) -> Self {
        Self(version)
    }

    pub fn get(self) -> u64 {
        self.0
    }

    /// Panasonic's lateral CA data are read.
    pub fn panasonic(self) -> bool {
        self.0 >= PANASONIC_CAMERA_CA_VERSION
    }
}

/// `cameraGeometryVersion` (`embedded_lens::GEOMETRY_VERSION`; the gates are
/// `embedded_lens`'s own constants): 0 when missing, never newer than this
/// renderer knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CameraGeometryVersion(u64);

impl CameraGeometryVersion {
    pub fn of(recipe: &Value) -> Self {
        Self(
            read(recipe, crate::embedded_lens::GEOMETRY_VERSION_KEY, 0)
                .min(crate::embedded_lens::GEOMETRY_VERSION),
        )
    }

    pub fn get(self) -> u64 {
        self.0
    }
}

/// `diffractionVersion` (`diffraction::VERSION`): 1 when missing (read as
/// stored, not clamped).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DiffractionVersion(u64);

impl DiffractionVersion {
    pub fn of(recipe: &Value) -> Self {
        Self(read(recipe, crate::diffraction::VERSION_KEY, 1))
    }

    pub fn get(self) -> u64 {
        self.0
    }
}

/// The recipe key of AI Denoise's version.
pub const AI_DENOISE_VERSION_KEY: &str = "aiDenoiseVersion";
/// The AI Denoise that only blends in the network's result (version 1);
/// later versions also set its noise scale.
pub const BLEND_AI_DENOISE_VERSION: u8 = 1;
/// The AI Denoise version that runs the mixed-precision model package.
pub const MIXED_PRECISION_AI_DENOISE_VERSION: u8 = 3;
/// The AI Denoise version whose result keeps the sensor's local means
/// (`MosaicDenoise::sensor_means`).
pub const SENSOR_MEANS_AI_DENOISE_VERSION: u8 = 4;
/// The AI Denoise version whose slider 50 tells the network 0.955 × the
/// photo's noise instead of 0.8 (`image_loader::ai_denoise_settings`).
pub const STRONGER_50_AI_DENOISE_VERSION: u8 = 5;

/// The AI Denoise version that denoises X-Trans mosaics, with Rawtonic's
/// X-Trans network (`rawtonic_denoise::XTransNet`); for Bayer mosaics it is
/// version 5. Earlier versions leave X-Trans photos without AI Denoise, as
/// they always rendered them, so an X-Trans edit saved before denoises only
/// once its AI Denoise is changed (docs/RECIPE_SCHEMA.md).
pub const XTRANS_AI_DENOISE_VERSION: u8 = 6;

/// `aiDenoiseVersion` (`image_loader::AI_DENOISE_VERSION`): 1 when missing,
/// never newer than this renderer knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AiDenoiseVersion(u8);

impl AiDenoiseVersion {
    pub fn of(recipe: &Value) -> Self {
        Self(recipe[AI_DENOISE_VERSION_KEY].as_u64().map_or(1, |v| {
            v.clamp(1, crate::image_loader::AI_DENOISE_LATEST as u64) as u8
        }))
    }

    /// A version carried along as a number (`AiDenoiseSettings::version`).
    pub fn from_raw(version: u8) -> Self {
        Self(version)
    }

    pub fn get(self) -> u8 {
        self.0
    }

    /// Only blends in the network's result.
    pub fn blend_only(self) -> bool {
        self.0 == BLEND_AI_DENOISE_VERSION
    }

    /// Runs the mixed-precision model package.
    pub fn mixed_precision(self) -> bool {
        self.0 >= MIXED_PRECISION_AI_DENOISE_VERSION
    }

    /// Keeps the sensor's local means in the network's result.
    pub fn sensor_means(self) -> bool {
        self.0 >= SENSOR_MEANS_AI_DENOISE_VERSION
    }

    /// Tells the network 0.955 × the photo's noise at slider 50.
    pub fn stronger_50(self) -> bool {
        self.0 >= STRONGER_50_AI_DENOISE_VERSION
    }

    /// Denoises X-Trans mosaics (with the X-Trans network).
    pub fn xtrans(self) -> bool {
        self.0 >= XTRANS_AI_DENOISE_VERSION
    }
}

/// The recipe key of AI Denoise's quality (`AiDenoiseQuality`).
pub const AI_DENOISE_QUALITY_KEY: &str = "aiDenoiseQuality";
/// Its value for the Fast network.
pub const AI_DENOISE_FAST: &str = "fast";
/// Its value for MatchFilter (what a recipe without the key renders).
pub const AI_DENOISE_FULL: &str = "full";

/// `aiDenoiseQuality`: `"fast"` runs the Fast network, anything else
/// (`"full"`, missing) the recipe version's MatchFilter model, so every
/// recipe saved before the key renders as it did. A choice stored in the
/// recipe, never the machine's: an export renders the recipe's quality
/// wherever it runs (docs/RECIPE_SCHEMA.md).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AiDenoiseQuality {
    Full,
    Fast,
}

impl AiDenoiseQuality {
    pub fn of(recipe: &Value) -> Self {
        match recipe[AI_DENOISE_QUALITY_KEY].as_str() {
            Some(AI_DENOISE_FAST) => Self::Fast,
            _ => Self::Full,
        }
    }

    pub fn is_fast(self) -> bool {
        self == Self::Fast
    }

    /// The key's value.
    pub fn name(self) -> &'static str {
        match self {
            Self::Full => AI_DENOISE_FULL,
            Self::Fast => AI_DENOISE_FAST,
        }
    }
}

/// The photo-wide versions of one recipe, each read as its key's type
/// reads it. `is_raw` decides the colour noise default.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecipeVersions {
    pub render: RenderVersion,
    pub tone: ToneVersion,
    pub sharpen: SharpenVersion,
    pub luma_noise: LumaNoiseVersion,
    pub color_noise: ColorNoiseVersion,
    pub defringe: DefringeVersion,
    pub manual_ca: ManualCaVersion,
    pub bw: BwVersion,
    pub hsl: HslVersion,
    pub color_grading: ColorGradingVersion,
    pub grain: GrainVersion,
    pub lut: LutVersion,
    pub clarity: ClarityVersion,
    pub temperature: TemperatureVersion,
    pub tint: TintVersion,
    pub vibrance: VibranceVersion,
    pub structure: StructureVersion,
    pub dehaze: DehazeVersion,
    pub fringe: FringeVersion,
    pub auto_ca: AutoCaVersion,
    pub camera_ca: CameraCaVersion,
    pub camera_geometry: CameraGeometryVersion,
    pub diffraction: DiffractionVersion,
    pub ai_denoise: AiDenoiseVersion,
    /// The frame it develops (`source_frame::requested`).
    pub source_frame: u32,
}

impl RecipeVersions {
    pub fn of(recipe: &Value, is_raw: bool) -> Self {
        Self {
            render: RenderVersion::of(recipe),
            tone: ToneVersion::of(recipe),
            sharpen: SharpenVersion::of(recipe),
            luma_noise: LumaNoiseVersion::of(recipe),
            color_noise: ColorNoiseVersion::of(recipe, is_raw),
            defringe: DefringeVersion::of(recipe),
            manual_ca: ManualCaVersion::of(recipe),
            bw: BwVersion::of(recipe),
            hsl: HslVersion::of(recipe),
            color_grading: ColorGradingVersion::of(recipe),
            grain: GrainVersion::of(recipe),
            lut: LutVersion::of(recipe),
            clarity: ClarityVersion::of(recipe),
            temperature: TemperatureVersion::of(recipe),
            tint: TintVersion::of(recipe),
            vibrance: VibranceVersion::of(recipe),
            structure: StructureVersion::of(recipe),
            dehaze: DehazeVersion::of(recipe),
            fringe: FringeVersion::of(recipe),
            auto_ca: AutoCaVersion::of(recipe),
            camera_ca: CameraCaVersion::of(recipe),
            camera_geometry: CameraGeometryVersion::of(recipe),
            diffraction: DiffractionVersion::of(recipe),
            ai_denoise: AiDenoiseVersion::of(recipe),
            source_frame: crate::source_frame::requested(recipe),
        }
    }
}

/// The frame (`sourceFrameVersion`, `source_frame`) of edits from before the
/// key: the frame every file always developed.
pub const ORIGINAL_SOURCE_FRAME: u32 = 0;

/// Versions of a mask layer (`maskVersion`, missing = none).
pub mod mask {
    /// Computed at 16 bits.
    pub const PRECISE: u32 = 2;
    /// Refine edge decides a thin stroke's subject by the side its colour
    /// is mostly made of.
    pub const REFINE_BOTH_SIDES: u32 = 3;
    /// Selections grow and feather from beyond the crop.
    pub const BEYOND_CROP: u32 = 4;
    /// Components add as a + b − a·b and intersect as a·b instead of max
    /// and min (`mask_generation::fold`).
    pub const SOFT_FOLD: u32 = 5;
    /// AI bitmaps compare the warp they were made in with the current one
    /// by geometry only (`mask_generation::PhotoGeometry`), so a mask made
    /// in the current lens profile correction is not mapped through it
    /// again.
    pub const WARP_BY_GEOMETRY: u32 = 6;
}

/// `maskVersion` of a mask layer: none for masks from before the key, read
/// as stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MaskVersion(Option<u32>);

impl MaskVersion {
    pub fn new(version: Option<u32>) -> Self {
        Self(version)
    }

    fn at_least(self, version: u32) -> bool {
        self.0.is_some_and(|v| v >= version)
    }

    pub fn precise(self) -> bool {
        self.at_least(mask::PRECISE)
    }

    pub fn refine_both_sides(self) -> bool {
        self.at_least(mask::REFINE_BOTH_SIDES)
    }

    pub fn beyond_crop(self) -> bool {
        self.at_least(mask::BEYOND_CROP)
    }

    pub fn soft_fold(self) -> bool {
        self.at_least(mask::SOFT_FOLD)
    }

    pub fn warp_by_geometry(self) -> bool {
        self.at_least(mask::WARP_BY_GEOMETRY)
    }
}

/// Versions of a brush line's automatic mask (`autoMaskVersion`, missing =
/// 1).
pub mod auto_mask {
    /// The edge-aware automatic mask.
    pub const EDGE_AWARE: u32 = 2;
    /// Colour models per dab.
    pub const COLOUR_MODELS: u32 = 3;
}

/// Versions of a radial or linear component's falloff (`gradientVersion` in
/// its parameters, missing = 1: the straight ramp).
pub mod gradient {
    /// The key in a radial or linear component's parameters.
    pub const KEY: &str = "gradientVersion";
    /// Radial: a bell that runs out just beyond the ellipse; linear: eased
    /// at both lines.
    pub const BELL: u32 = 2;
    /// Radial only: full coverage inside radius × (1 − feather), then the
    /// smoothstep of the straight ramp down to zero on the ellipse (Capture
    /// One's radial gradient, measured on its renders; notes:
    /// benchmark-results/c1l1-2026-11-17/).
    pub const SMOOTH: u32 = 3;
}

/// Versions of a brush line's dabs (`dabVersion`, missing = 1).
pub mod dab {
    /// The dab tip that ends at the last point without scallops.
    pub const SMOOTH_END: u32 = 2;
}

/// Versions of a relight light's ranges (`rangeVersion`, missing = 1).
pub mod light_range {
    /// The relight light key of its range version.
    pub const KEY: &str = "rangeVersion";
    pub const SECOND: u64 = 2;
    pub const THIRD: u64 = 3;
    pub const FOURTH: u64 = 4;
}

/// The key of a Select Subject component's version (`subjectVersion`).
pub const SUBJECT_VERSION_KEY: &str = "subjectVersion";

/// The key of a Landscape component's version (`landscapeVersion`).
pub const LANDSCAPE_VERSION_KEY: &str = "landscapeVersion";

/// The key of a Select Sky component's version (`skyVersion`).
pub const SKY_VERSION_KEY: &str = "skyVersion";

/// When a photo-wide version key (`PHOTO_VERSION_KEYS`) is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum NewEdit {
    /// By every new edit, RAW or not (`image_processing::start_new_edit`,
    /// the editor's `initialAdjustmentsFor`).
    All,
    /// By a RAW's new edit only.
    Raw,
    /// Only with its tool's switch, and copied with it (`diffractionVersion`
    /// with `diffractionCorrection`, `withDiffractionVersion`).
    WithSwitch,
}

/// One photo-wide version key of the recipe (VKEY1, docs/RECIPE_SCHEMA.md
/// "Version keys").
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PhotoVersionKey {
    pub key: &'static str,
    /// The version a new edit writes.
    pub current: u64,
    pub new_edit: NewEdit,
    /// The version a saved RAW recipe without the key renders with when it
    /// has no lens mode either (a Library batch edit or Auto of a
    /// never-opened photo from before every key was written, a hand-written
    /// recipe), with settings that leave the key's own default alone (no
    /// `colorNoiseReduction` for `colorNoiseVersion`). A fixed number: a
    /// newer version must never change what such a recipe renders.
    pub keyless_edit: u64,
}

const fn key(
    key: &'static str,
    current: u64,
    new_edit: NewEdit,
    keyless_edit: u64,
) -> PhotoVersionKey {
    PhotoVersionKey {
        key,
        current,
        new_edit,
        keyless_edit,
    }
}

/// Every photo-wide version key of the recipe: the one list of what a new
/// edit writes (`image_processing::start_new_edit`, so every batch edit of a
/// never-opened photo, an import's defaults) and of what a saved recipe
/// without the key renders. The editor's new edit writes the same
/// (`initialAdjustmentsFor`; mirrored in
/// `crates/engine/tests/fixtures/version-keys.json`, checked by
/// `src/utils/versionKeys.test.ts`). A key added to the recipe without an
/// entry here fails `every_version_key_of_the_recipe_is_listed`.
pub const PHOTO_VERSION_KEYS: &[PhotoVersionKey] = &[
    key(ip::RENDER_VERSION_KEY, ip::RENDER_VERSION, NewEdit::All, 1),
    key(
        ip::SHARPEN_VERSION_KEY,
        ip::SHARPEN_VERSION,
        NewEdit::All,
        1,
    ),
    key(
        crate::source_frame::KEY,
        crate::source_frame::VERSION as u64,
        NewEdit::All,
        ORIGINAL_SOURCE_FRAME as u64,
    ),
    key(ip::TONE_VERSION_KEY, ip::TONE_VERSION, NewEdit::All, 1),
    key(
        ip::CLARITY_VERSION_KEY,
        ip::CLARITY_VERSION,
        NewEdit::All,
        1,
    ),
    key(
        ip::TEMPERATURE_VERSION_KEY,
        ip::TEMPERATURE_VERSION,
        NewEdit::All,
        1,
    ),
    key(ip::TINT_VERSION_KEY, ip::TINT_VERSION, NewEdit::All, 1),
    key(
        ip::VIBRANCE_VERSION_KEY,
        ip::VIBRANCE_VERSION,
        NewEdit::All,
        1,
    ),
    key(
        ip::STRUCTURE_VERSION_KEY,
        ip::STRUCTURE_VERSION,
        NewEdit::All,
        1,
    ),
    key(ip::DEHAZE_VERSION_KEY, ip::DEHAZE_VERSION, NewEdit::All, 1),
    key(
        crate::color_noise::VERSION_KEY,
        crate::color_noise::VERSION,
        NewEdit::All,
        crate::color_noise::KEYLESS_EDIT_VERSION,
    ),
    key(
        ip::LUMA_NOISE_VERSION_KEY,
        ip::LUMA_NOISE_VERSION,
        NewEdit::All,
        1,
    ),
    key(
        ip::DEFRINGE_VERSION_KEY,
        ip::DEFRINGE_VERSION,
        NewEdit::All,
        1,
    ),
    key(
        ip::MANUAL_CA_VERSION_KEY,
        ip::MANUAL_CA_VERSION,
        NewEdit::All,
        1,
    ),
    key(ip::BW_VERSION_KEY, ip::BW_VERSION, NewEdit::All, 1),
    key(ip::HSL_VERSION_KEY, ip::HSL_VERSION, NewEdit::All, 1),
    key(
        ip::COLOR_GRADING_VERSION_KEY,
        ip::COLOR_GRADING_VERSION,
        NewEdit::All,
        1,
    ),
    key(ip::GRAIN_VERSION_KEY, ip::GRAIN_VERSION, NewEdit::All, 1),
    key(
        crate::lut::LUT_VERSION_KEY,
        crate::lut::LUT_VERSION,
        NewEdit::All,
        1,
    ),
    key(
        AI_DENOISE_VERSION_KEY,
        crate::image_loader::AI_DENOISE_VERSION as u64,
        NewEdit::Raw,
        1,
    ),
    key(
        crate::edge_fringe::VERSION_KEY,
        crate::edge_fringe::VERSION,
        NewEdit::Raw,
        crate::edge_fringe::KEYLESS_EDIT_VERSION,
    ),
    key(
        crate::lateral_ca::VERSION_KEY,
        crate::lateral_ca::VERSION,
        NewEdit::Raw,
        crate::lateral_ca::KEYLESS_EDIT_VERSION,
    ),
    key(
        crate::embedded_lens::CA_VERSION_KEY,
        crate::embedded_lens::CA_VERSION,
        NewEdit::Raw,
        crate::embedded_lens::KEYLESS_EDIT_CA_VERSION,
    ),
    key(
        crate::embedded_lens::GEOMETRY_VERSION_KEY,
        crate::embedded_lens::GEOMETRY_VERSION,
        NewEdit::Raw,
        crate::embedded_lens::KEYLESS_EDIT_GEOMETRY_VERSION,
    ),
    key(
        crate::diffraction::VERSION_KEY,
        crate::diffraction::VERSION,
        NewEdit::WithSwitch,
        1,
    ),
];

/// Version keys that belong to a part of the recipe (a mask layer, a
/// component, a brush line), written with that part; not photo-wide.
pub const PART_VERSION_KEYS: &[&str] = &[
    "maskVersion",
    "autoMaskVersion",
    "dabVersion",
    "gradientVersion",
    "rangeVersion",
    "subjectVersion",
    "landscapeVersion",
    "skyVersion",
];

/// The photo-wide version keys a new edit of a RAW (`is_raw`) or other photo
/// writes, at their current versions (`PHOTO_VERSION_KEYS`).
pub fn new_edit_versions(is_raw: bool) -> impl Iterator<Item = &'static PhotoVersionKey> {
    PHOTO_VERSION_KEYS
        .iter()
        .filter(move |entry| match entry.new_edit {
            NewEdit::All => true,
            NewEdit::Raw => is_raw,
            NewEdit::WithSwitch => false,
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Only recipes of `lutVersion` 3 give a built-in look on a black and
    /// white photo the grey; recipes saved with 1, 2 or without the key keep
    /// the reading they were made with (and 2 keeps the .cube's own stage).
    /// LOOKGR2: only a built-in look whose older reading renders like the
    /// current one moves, so the photograph never changes on its own.
    #[test]
    fn a_look_moves_to_the_current_reading_only_where_it_renders_alike() {
        let clean = json!({
            "lutPath": "/res/Warm 200.cube", "lutIsSceneReferred": true, "lutVersion": 2,
            "blackAndWhite": false, "vignetteAmount": 0, "vignetteMidpoint": 30,
            "colorGrading": {"midtones": {"hue": 40, "saturation": 0, "luminance": 0}, "balance": 30},
            "masks": [{"id": "l1", "adjustments": {"exposure": 1}}],
        });
        let promoted = |change: Value| {
            let mut recipe = clean.clone();
            for (key, value) in change.as_object().unwrap() {
                recipe[key] = value.clone();
            }
            let before = recipe["lutVersion"].clone();
            let did = promote_look_reading(&mut recipe);
            let want = if did {
                json!(crate::lut::LUT_VERSION)
            } else {
                before
            };
            assert_eq!(recipe["lutVersion"], want, "{change}");
            did
        };
        let grading = json!({"midtones": {"hue": 40, "saturation": 30, "luminance": 0}});
        // Neutral grading (hue without saturation, balance) and a vignette's
        // shape without Amount render alike: it moves, also from 1 and 3.
        assert!(promoted(json!({})));
        assert!(promoted(json!({"lutVersion": 3})));
        let mut keyless = clean.clone();
        keyless.as_object_mut().unwrap().remove("lutVersion");
        assert!(promote_look_reading(&mut keyless));
        // Anything the old reading hides keeps it.
        assert!(!promoted(json!({"blackAndWhite": true})));
        assert!(!promoted(json!({"colorGrading": grading})));
        assert!(!promoted(
            json!({"colorGrading": {"global": {"luminance": -10}}})
        ));
        assert!(!promoted(json!({"vignetteAmount": -30})));
        assert!(!promoted(
            json!({"masks": [{"id": "l1", "adjustments": {"colorGrading": grading}}]})
        ));
        // Display LUTs, no LUT, the current reading: nothing to move.
        assert!(!promoted(json!({"lutIsSceneReferred": false})));
        assert!(!promoted(json!({"lutPath": null})));
        assert!(!promoted(json!({"lutPath": ""})));
        assert!(!promoted(json!({"lutVersion": crate::lut::LUT_VERSION})));
    }

    #[test]
    fn only_lut_version_3_reads_the_grey() {
        let of = |recipe: Value| LutVersion::of(&recipe);
        for (recipe, version, grey, stage, first) in [
            (json!({}), 1, false, false, false),
            (json!({"lutVersion": 1}), 1, false, false, false),
            (json!({"lutVersion": 2}), 2, false, true, false),
            (json!({"lutVersion": 3}), 3, true, true, false),
            (json!({"lutVersion": 4}), 4, true, true, true),
            (
                json!({"lutVersion": 999}),
                crate::lut::LUT_VERSION,
                true,
                true,
                true,
            ),
        ] {
            let v = of(recipe.clone());
            assert_eq!(v.get(), version, "{recipe}");
            assert_eq!(v.bw_reads_grey(), grey, "{recipe}");
            assert_eq!(v.file_stage(), stage, "{recipe}");
            assert_eq!(v.colour_look_first(), first, "{recipe}");
        }
    }

    #[test]
    fn each_key_reads_as_its_accessor_did() {
        let future = json!({
            "renderVersion": 999, "toneVersion": 999, "sharpenVersion": 999,
            "lumaNoiseVersion": 999, "colorNoiseVersion": 999, "defringeVersion": 999, "manualCaVersion": 999,
            "bwVersion": 999, "hslVersion": 999, "colorGradingVersion": 999, "grainVersion": 999, "clarityVersion": 999, "vibranceVersion": 999, "structureVersion": 999, "dehazeVersion": 999,
            "fringeVersion": 999, "autoCaVersion": 999, "cameraCaVersion": 999,
            "cameraGeometryVersion": 999, "diffractionVersion": 999, "aiDenoiseVersion": 999,
            "lutVersion": 999,
        });
        let v = RecipeVersions::of(&future, true);
        assert_eq!(v.render.get(), ip::RENDER_VERSION);
        assert_eq!(v.lut.get(), crate::lut::LUT_VERSION);
        assert_eq!(v.tone.get(), ip::TONE_VERSION);
        assert_eq!(v.vibrance.get(), ip::VIBRANCE_VERSION);
        assert_eq!(v.structure.get(), ip::STRUCTURE_VERSION);
        assert_eq!(v.dehaze.get(), ip::DEHAZE_VERSION);
        assert_eq!(v.hsl.get(), ip::HSL_VERSION);
        assert_eq!(v.color_grading.get(), ip::COLOR_GRADING_VERSION);
        assert_eq!(v.color_noise.get(), crate::color_noise::VERSION);
        assert_eq!(v.fringe.get(), crate::edge_fringe::VERSION);
        assert_eq!(
            v.camera_geometry.get(),
            crate::embedded_lens::GEOMETRY_VERSION
        );
        // Diffraction was never clamped.
        assert_eq!(v.diffraction.get(), 999);
        let missing = RecipeVersions::of(&json!({"exposure": 1}), true);
        assert_eq!(missing.render.get(), 1);
        assert_eq!(missing.structure.get(), 1);
        assert_eq!(missing.hsl.get(), 1);
        assert_eq!(missing.color_grading.get(), 1);
        assert_eq!(missing.fringe.get(), 0);
        assert_eq!(missing.camera_ca.get(), 0);
        assert_eq!(missing.ai_denoise.get(), 1);
        assert_eq!(missing.vibrance.get(), 1);
        assert_eq!(
            missing.color_noise.get(),
            crate::color_noise::KEYLESS_EDIT_VERSION
        );
        assert_eq!(
            RecipeVersions::of(&json!({}), true).color_noise.get(),
            crate::color_noise::VERSION
        );
        assert_eq!(
            RecipeVersions::of(&json!({"exposure": 1}), false)
                .color_noise
                .get(),
            1
        );
        assert_eq!(
            RecipeVersions::of(&json!({"colorNoiseReduction": 25}), true)
                .color_noise
                .get(),
            1
        );
        let zero = json!({"renderVersion": 0, "toneVersion": 0, "aiDenoiseVersion": 0});
        assert_eq!(RenderVersion::of(&zero).get(), 1);
        assert_eq!(ToneVersion::of(&zero).get(), 1);
        assert_eq!(AiDenoiseVersion::of(&zero).get(), 1);
    }

    /// The keys `PHOTO_VERSION_KEYS` and `PART_VERSION_KEYS` list, with the
    /// editor's mirror (`version-keys.json`, read by
    /// src/utils/versionKeys.test.ts). `RAWTONIC_UPDATE_VERSION_KEYS=1`
    /// writes the file after a deliberate change.
    fn version_keys_json() -> String {
        let value = json!({
            "photo": PHOTO_VERSION_KEYS,
            "parts": PART_VERSION_KEYS,
        });
        serde_json::to_string_pretty(&value).unwrap() + "\n"
    }

    const VERSION_KEYS_FIXTURE: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/version-keys.json"
    );

    #[test]
    fn the_editor_mirror_of_the_version_keys_is_current() {
        let expected = version_keys_json();
        if std::env::var_os("RAWTONIC_UPDATE_VERSION_KEYS").is_some() {
            rawtonic_fs::atomic_write(std::path::Path::new(VERSION_KEYS_FIXTURE), &expected)
                .unwrap();
        }
        let actual = std::fs::read_to_string(VERSION_KEYS_FIXTURE).unwrap_or_default();
        assert!(
            actual == expected,
            "tests/fixtures/version-keys.json is stale: run with RAWTONIC_UPDATE_VERSION_KEYS=1"
        );
    }

    /// Every `…Version` key the Rust crates that read recipes spell, and
    /// every one of the editor's `Adjustments`, is listed: a photo-wide key
    /// in `PHOTO_VERSION_KEYS` (so every new edit, and with it every batch
    /// edit of a never-opened photo, writes it, and its keyless meaning is
    /// fixed), a part's in `PART_VERSION_KEYS`.
    #[test]
    fn every_version_key_of_the_recipe_is_listed() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let quoted = regex::Regex::new(r#""([a-z][A-Za-z0-9]*Version)""#).unwrap();
        let field = regex::Regex::new(r"(?m)^\s+([a-z][A-Za-z0-9]*Version)\??:").unwrap();
        let single = regex::Regex::new(r"'([a-z][A-Za-z0-9]*Version)'").unwrap();
        // Spelled with "Version" but not recipe keys.
        let not_recipe = ["requireSignedVersion"];
        let mut found = std::collections::BTreeSet::new();
        for dir in [
            "crates/recipe/src",
            "crates/engine/src",
            "crates/gpu/src",
            "crates/export/src",
            "crates/rawdecode/src",
            "src-tauri/src",
        ] {
            for entry in walkdir::WalkDir::new(root.join(dir)) {
                let entry = entry.unwrap();
                if entry.path().extension().is_some_and(|e| e == "rs") {
                    let text = std::fs::read_to_string(entry.path()).unwrap();
                    found.extend(quoted.captures_iter(&text).map(|c| c[1].to_string()));
                }
            }
        }
        for file in [
            "src/utils/adjustments.ts",
            "src/utils/adjustments.typecheck.ts",
        ] {
            let ts = std::fs::read_to_string(root.join(file)).unwrap();
            found.extend(field.captures_iter(&ts).map(|c| c[1].to_string()));
            found.extend(quoted.captures_iter(&ts).map(|c| c[1].to_string()));
            found.extend(single.captures_iter(&ts).map(|c| c[1].to_string()));
        }
        assert!(found.len() > 25, "{found:?}");
        let unlisted: Vec<_> = found
            .iter()
            .filter(|key| {
                !not_recipe.contains(&key.as_str())
                    && !PART_VERSION_KEYS.contains(&key.as_str())
                    && !PHOTO_VERSION_KEYS
                        .iter()
                        .any(|entry| entry.key == key.as_str())
            })
            .collect();
        assert!(
            unlisted.is_empty(),
            "version keys without an entry in PHOTO_VERSION_KEYS or PART_VERSION_KEYS: {unlisted:?}"
        );
        let mut keys: Vec<_> = PHOTO_VERSION_KEYS.iter().map(|entry| entry.key).collect();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), PHOTO_VERSION_KEYS.len(), "a key listed twice");
    }

    /// A new edit, RAW or not, writes every photo-wide key its table entry
    /// says at the current version, and no other version key.
    #[test]
    fn a_new_edit_writes_every_version_key_at_its_current_version() {
        for is_raw in [true, false] {
            for start in [Value::Null, json!({}), json!({"colorLabel": ""})] {
                let mut recipe = start.clone();
                ip::start_new_edit(&mut recipe, is_raw);
                for entry in PHOTO_VERSION_KEYS {
                    let written = recipe.get(entry.key).and_then(Value::as_u64);
                    let wanted = match entry.new_edit {
                        NewEdit::All => Some(entry.current),
                        NewEdit::Raw => is_raw.then_some(entry.current),
                        NewEdit::WithSwitch => None,
                    };
                    assert_eq!(
                        written, wanted,
                        "{} (RAW {is_raw}, from {start})",
                        entry.key
                    );
                }
                let versions = recipe
                    .as_object()
                    .unwrap()
                    .keys()
                    .filter(|key| key.ends_with("Version"))
                    .count();
                assert_eq!(versions, new_edit_versions(is_raw).count(), "{recipe}");
            }
        }
    }

    /// What a saved RAW recipe without a key and without a lens mode (a
    /// batch edit of a never-opened photo from before every key was
    /// written) renders, key by key: a fixed number per key, here as
    /// literals, so neither a newer version nor a changed pin can change
    /// such a saved edit's export unnoticed.
    #[test]
    fn a_saved_keyless_recipe_renders_its_pinned_versions() {
        let saved = json!({"exposure": 0.5});
        let mut rendered = saved.clone();
        crate::embedded_lens::apply_default(
            &mut rendered,
            std::path::Path::new("/offline/vkey1.NEF"),
        );
        let v = RecipeVersions::of(&rendered, true);
        let (camera_ca, camera_geometry) = crate::embedded_lens::never_edited_versions(
            &saved,
            false,
            crate::embedded_lens::GEOMETRY_VERSION,
        );
        let resolved = |key: &str| -> u64 {
            match key {
                "renderVersion" => v.render.get(),
                "sharpenVersion" => v.sharpen.get(),
                "sourceFrameVersion" => u64::from(v.source_frame),
                "toneVersion" => v.tone.get(),
                "clarityVersion" => v.clarity.get(),
                "temperatureVersion" => v.temperature.get(),
                "tintVersion" => v.tint.get(),
                "vibranceVersion" => v.vibrance.get(),
                "structureVersion" => v.structure.get(),
                "dehazeVersion" => v.dehaze.get(),
                "colorNoiseVersion" => v.color_noise.get(),
                "lumaNoiseVersion" => v.luma_noise.get(),
                "defringeVersion" => v.defringe.get(),
                "manualCaVersion" => v.manual_ca.get(),
                "bwVersion" => v.bw.get(),
                "hslVersion" => v.hsl.get(),
                "colorGradingVersion" => v.color_grading.get(),
                "grainVersion" => v.grain.get(),
                "lutVersion" => v.lut.get(),
                "aiDenoiseVersion" => u64::from(v.ai_denoise.get()),
                "fringeVersion" => v.fringe.get(),
                "autoCaVersion" => v.auto_ca.get(),
                "cameraCaVersion" => camera_ca,
                "cameraGeometryVersion" => camera_geometry,
                "diffractionVersion" => v.diffraction.get(),
                other => panic!("{other}: say how a saved recipe without it renders"),
            }
        };
        let pinned: &[(&str, u64)] = &[
            ("renderVersion", 1),
            ("sharpenVersion", 1),
            ("sourceFrameVersion", 0),
            ("toneVersion", 1),
            ("clarityVersion", 1),
            ("temperatureVersion", 1),
            ("tintVersion", 1),
            ("vibranceVersion", 1),
            ("structureVersion", 1),
            ("dehazeVersion", 1),
            ("colorNoiseVersion", 11),
            ("lumaNoiseVersion", 1),
            ("defringeVersion", 1),
            ("manualCaVersion", 1),
            ("bwVersion", 1),
            ("hslVersion", 1),
            ("colorGradingVersion", 1),
            ("grainVersion", 1),
            ("lutVersion", 1),
            ("aiDenoiseVersion", 1),
            ("fringeVersion", 6),
            ("autoCaVersion", 3),
            ("cameraCaVersion", 1),
            ("cameraGeometryVersion", 11),
            ("diffractionVersion", 1),
        ];
        assert_eq!(pinned.len(), PHOTO_VERSION_KEYS.len());
        for entry in PHOTO_VERSION_KEYS {
            let literal = pinned
                .iter()
                .find(|(key, _)| *key == entry.key)
                .map(|(_, v)| *v);
            assert_eq!(literal, Some(entry.keyless_edit), "{}: pinned", entry.key);
            assert_eq!(
                resolved(entry.key),
                entry.keyless_edit,
                "{}: rendered",
                entry.key
            );
        }
        // A saved recipe that names a version keeps it; the camera's never
        // below the pin (they rendered at that day's versions before VKEY1,
        // whatever they named), never above what the photo's data know.
        let named = json!({"exposure": 0.5, "cameraCaVersion": 0, "cameraGeometryVersion": 10});
        assert_eq!(
            crate::embedded_lens::never_edited_versions(&named, false, 11),
            (1, 11)
        );
        assert_eq!(
            crate::embedded_lens::never_edited_versions(&named, false, 4),
            (1, 4)
        );
        assert_eq!(
            crate::embedded_lens::never_edited_versions(&json!({}), true, 11),
            (crate::embedded_lens::CA_VERSION, 11)
        );
    }

    #[test]
    fn a_delta_chain_applies_the_steps_up_to_the_version() {
        let steps: [DeltaStep<Vec<u64>>; 2] = [
            (3, |mut t| {
                t.push(3);
                t
            }),
            (5, |mut t| {
                t.push(5);
                t
            }),
        ];
        assert_eq!(delta_chain(1, vec![], &steps), Vec::<u64>::new());
        assert_eq!(delta_chain(4, vec![], &steps), vec![3]);
        assert_eq!(delta_chain(9, vec![], &steps), vec![3, 5]);
    }

    #[test]
    fn uniforms_round_trip() {
        for v in 1..=ip::TONE_VERSION {
            let tone = ToneVersion::of(&json!({"toneVersion": v}));
            assert_eq!(ToneVersion::from_uniform(tone.uniform()), tone);
        }
    }
}
