// Specialize preview combinations without reserving the registers and local
// arrays needed by inactive neighborhood and mask operations.
override ENABLE_MASKS: bool = true;
override ENABLE_NOISE_REDUCTION: bool = true;
override ENABLE_SHARPEN: bool = true;
override ENABLE_HIGHLIGHTS: bool = true;
override ENABLE_CURVES: bool = true;
// Contrast, Shadows, Whites, Blacks and the relight stage, idle at zero:
// without them a display variant compiles in 3.3 instead of 5.8 s on a cold
// NVIDIA driver cache (gpu_processing.rs `TONE_PREVIEW_FEATURE`).
override ENABLE_TONE: bool = true;
override ENABLE_RELIGHT: bool = true;
// Range-2 lights (relight.rs RANGE_2_FLAG): compiled only into pipelines for
// recipes that have one, so other recipes' exports keep their bits.
override RELIGHT_RANGE2: bool = false;
// Range-3 lights (relight.rs RANGE_3_FLAG), compiled likewise only into
// pipelines for recipes with such a light.
override RELIGHT_RANGE3: bool = false;
// Range-4 lights (relight.rs RANGE_4_FLAG), likewise.
override RELIGHT_RANGE4: bool = false;
// The luminance noise reduction's edge-preserving pass (LUMA_NR_EDGE_NOISE);
// exports of quieter photos use pipelines without it (gpu_processing.rs
// `LUMA_NR_EDGE_NOISE_START`).
override EDGE_NR: bool = true;
// The refined copy of the noise reduction (other than default Detail,
// Contrast, Color Detail or Smoothness); display variants of default
// refinements leave it out (gpu_processing.rs `REFINED_NR_PREVIEW_FEATURE`).
override NR_REFINED: bool = true;
// The luminance noise reduction's brightness noise profile and even residual
// (recipes of the multi-scale colour noise reduction); exports of earlier
// recipes use pipelines without it, so Metal compiles their arithmetic as
// before (gpu_processing.rs `profile_pipelines`).
override LUMA_PROFILE: bool = true;
// Preview variants read curve control points directly from storage. Keep the
// original path as the default for export and as a pixel-parity reference.
override DIRECT_CURVES: bool = false;
// Prepare curve polynomials and active-layer flags once per preview recipe;
// read scalar and grading values without per-pixel mask-struct copies.
override PREPARED_LAYERS: bool = false;
// Exports of recipes whose global point curves have more than 16 points:
// the curves come from the table in `curve_luts` (layer 0, point_curve.rs).
// Display variants read the same table when the global layer's flags hold 8u.
override LONG_CURVES: bool = false;
// Display frames whose layer slider sums come from one pass (layer_sums.wgsl)
// instead of the per-layer loop (gpu_processing.rs `layer_sums_buffer`).
override LAYER_SUMS: bool = false;
// Masking of sharpening response 7 (`apply_sharpen_v7`): compiled only into
// pipelines for recipes that use it, so other recipes' exports keep their
// bits (gpu_processing.rs `SHARPEN_V7_FEATURE`).
override SHARPEN_V7: bool = false;
// Sharpening response 8 on a RAW photo (`apply_sharpen_v8`), for the same
// reason (gpu_processing.rs `SHARPEN_V8_FEATURE`).
override SHARPEN_V8: bool = false;
// Lowered Whites of tone version 12 (`apply_tonal_adjustments_v12`), for
// the same reason (gpu_processing.rs `WHITES_V12_FEATURE`).
override WHITES_V12: bool = false;
// Raised Shadows of tone version 13 (`apply_tonal_adjustments_v13`), for
// the same reason (gpu_processing.rs `SHADOWS_V13_FEATURE`).
override SHADOWS_V13: bool = false;
// Lowered Highlights of tone version 14 (`apply_highlights_adjustment_v14`),
// for the same reason (gpu_processing.rs `HIGHLIGHTS_V14_FEATURE`).
override HIGHLIGHTS_V14: bool = false;
// Vibrance of `vibranceVersion` 2 (`apply_creative_color_v2`), for the same
// reason (gpu_processing.rs `VIBRANCE_V2_FEATURE`).
override VIBRANCE_V2: bool = false;
// Vibrance of `vibranceVersion` 3 (`apply_creative_color_v3`), for the same
// reason (gpu_processing.rs `VIBRANCE_V3_FEATURE`).
override VIBRANCE_V3: bool = false;
// Lowered Blacks of tone version 16 (`blacks_v16_black_point`), for the
// same reason (gpu_processing.rs `BLACKS_V16_FEATURE`).
override BLACKS_V16: bool = false;
// Raised Shadows' level of tone version 19 (`shadows_v19_level`), for the
// same reason (gpu_processing.rs `SHADOWS_V19_FEATURE`).
override SHADOWS_V19: bool = false;
// Raised Shadows' bounds of tone version 20 (`shadows_v20_gain`), for
// recipes of that version that raise Shadows.
override SHADOWS_V20: bool = false;
// Lowered Whites' offset cap of tone version 22 (`whites_v22_offset`), for
// recipes of that version that lower Whites (gpu_processing.rs
// `WHITES_V22_FEATURE`).
override WHITES_V22: bool = false;
// Raised Shadows' and lowered Highlights' pixel anchor of tone version 23
// (`shadows_v23_gain`, `highlights_v23_target`), for recipes of that version
// that use either (gpu_processing.rs `ANCHOR_V23_FEATURE`).
override ANCHOR_V23: bool = false;
// Lowered Highlights' fall-back to its per-pixel response beside strong
// edges of tone version 24 (`apply_highlights_adjustment_v14`), for recipes
// of that version that lower Highlights (gpu_processing.rs
// `HIGHLIGHTS_V24_FEATURE`).
override HIGHLIGHTS_V24: bool = false;
// Raised Blacks' and lowered Whites' side level beside strong edges of tone
// version 25 (`edge_v25_side`), for recipes of that version that raise
// Blacks or lower Whites (gpu_processing.rs `EDGE_LEVEL_V25_FEATURE`).
override EDGE_LEVEL_V25: bool = false;
// Raised Shadows' smaller lift after lowered Exposure of tone version 26
// (`shadows_v26_exposure`), for recipes of that version that raise Shadows
// and lower Exposure (gpu_processing.rs `SHADOWS_EXPOSURE_V26_FEATURE`).
override SHADOWS_EXPOSURE_V26: bool = false;
// Tone version 27's raised Shadows level (`shadows_v27_level`), compiled
// only for recipes of that version that raise Shadows
// (gpu_processing.rs `SHADOWS_V27_FEATURE`).
override SHADOWS_V27: bool = false;
// Tone version 28's raised Shadows gain (`shadows_v28_gain`), compiled
// only for recipes of that version that raise Shadows
// (gpu_processing.rs `SHADOWS_V28_FEATURE`).
override SHADOWS_V28: bool = false;
// Colour mixer response 2 or 3 (`apply_hsl_panel_v2`, `apply_hsl_panel_v3`)
// with a slider moved, for the same reason (gpu_processing.rs
// `HSL_V2_FEATURE`).
override HSL_V2: bool = false;
// Clarity version 3 and Structure version 3 (`apply_band_contrast_log_v3`,
// `apply_structure_v3`), for the same reason (gpu_processing.rs
// `PRESENCE_V3_FEATURE`).
override PRESENCE_V3: bool = false;
// Structure version 4 (`apply_structure_v4`), compiled only for recipes that
// use it so older recipes keep their bits (gpu_processing.rs
// `STRUCTURE_V4_FEATURE`).
override STRUCTURE_V4: bool = false;
// Lowered Clarity of `clarityVersion` 5 (`clarity_lower_gain`), compiled only
// for recipes that lower Clarity so other recipes keep their bits
// (gpu_processing.rs `CLARITY_LOWER_FEATURE`).
override CLARITY_LOWER: bool = false;
// Tone version 29's raised Whites and lowered Blacks (`whites_blacks_v29`),
// compiled into display variants only for recipes that use them
// (gpu_processing.rs `WHITES_BLACKS_V29_FEATURE`); the other pipelines,
// which pass no value, keep them.
override WHITES_BLACKS_V29: bool = true;
// Tone version 30's lowered Highlights and raised Shadows (`hlsh_v30_q`,
// `hlsh_v30_apply`), compiled into display variants only for recipes that
// use them (gpu_processing.rs `HLSH_V30_FEATURE`); the other pipelines, which
// pass no value, keep them.
override HLSH_V30: bool = true;
// Lowered Dehaze of `dehazeVersion` 2 (`apply_dehaze_lower_v2`), for the
// same reason (gpu_processing.rs `DEHAZE_V2_FEATURE`).
override DEHAZE_V2: bool = false;
// Dehaze of `dehazeVersion` 3 (`apply_dehaze_lower_v3`, `apply_dehaze_raise_v3`),
// for the same reason (gpu_processing.rs `DEHAZE_V3_FEATURE`).
override DEHAZE_V3: bool = false;
// The base colour table of renderVersion 22 (`apply_base_colour`), compiled
// only for recipes that use it, so older recipes' pipelines keep the code
// they had (gpu_processing.rs `BASE_COLOUR_FEATURE`).
override BASE_COLOUR: bool = false;
// Colour noise version 12's exact luminance base (`apply_color_noise_multiscale`,
// `nr_base_for_luma`), compiled only into pipelines of recipes that use it,
// so older recipes' pipelines keep the code they had (gpu_processing.rs
// `COLOR_NR_V12_FEATURE`; Metal compiled even code after the old result
// into the general pipeline differently, 1 code in up to 47 pixels).
override COLOR_NR_V12: bool = false;
// The path to white of renderVersion 25 (`path_to_white`), compiled only
// for recipes that use it, so older recipes' pipelines keep the code they
// had (gpu_processing.rs `PATH_TO_WHITE_FEATURE`).
override PATH_TO_WHITE: bool = false;
// A built-in (scene-referred) look before colour grading and vignetting
// (`lut_is_scene_referred` 2): on a black-and-white photo of `lutVersion` 3
// the look tints the photo's grey (`bw_scene_look`), on a colour photo of
// `lutVersion` 4 it takes the base look's place (`colour_scene_look`);
// grading and vignetting follow it. Compiled only for recipes that use it,
// so other pipelines keep the code they had (gpu_processing.rs
// `SCENE_LOOK_FIRST_FEATURE`).
override SCENE_LOOK_FIRST: bool = false;
// Manual chromatic aberration of `manualCaVersion` 2 (`ca_subpixel`): red
// and blue read bilinearly. Compiled only for recipes that move the
// sliders, so other pipelines keep the code they had (gpu_processing.rs
// `CA_SUBPIXEL_FEATURE`).
override CA_SUBPIXEL: bool = false;
// The sharpening view (Lightroom's Option-drag on the Sharpening sliders):
// compiled only into display pipelines made for it (gpu_processing.rs
// `sharpen_view_pipeline`); exports and other frames never have it, so their
// code is unchanged. `show_clipping` says what it shows: SHARPEN_VIEW_MASK
// the Masking mask (white = sharpened), SHARPEN_VIEW_GREY the photo in grey.
override SHARPEN_VIEW: bool = false;
// The clipping view (Lightroom's Option-drag on the tone sliders): compiled
// only into the view variants (`sharpen_view_pipeline`) and into finish
// passes of display frames that show it (effect_passes.rs
// `finish_pipeline`); exports and the finish passes of every other frame
// never have it, so their code is unchanged. `show_clipping` says which
// side: CLIPPING_VIEW_HIGHLIGHTS or CLIPPING_VIEW_SHADOWS.
override CLIPPING_VIEW: bool = false;
// Sharpening and luminance noise reduction in reduced renders as up to
// 0.1.0-alpha.13: the kernels' σ and the noise level scaled directly with
// `detail_scale` (σ floored at 0.25 px), without the reduced renders'
// variance-matched kernels and full-resolution noise level (`sharpen_sigma`,
// `sharpen_fir`, `luma_nr_sigma`). Set only for the general high-precision
// pipelines (gpu_processing.rs `LEGACY_DETAIL`), which render the CPU
// exports of recipes older than renderVersion 5. At full size the maths is
// the same either way, but Metal compiled the newer expressions to other
// bytes (±1 of 65,535 in 9–64 pixels of 24 MP 16-bit TIFFs, 72 of 120
// saved-recipe exports; notes: parity-gaps/G16), and exports stay
// byte-identical across changes.
override LEGACY_DETAIL_SCALE: bool = false;
// The colour mixer's and B&W mix's input probes (the targeted adjustment's
// sample, `output_space.w` = MIXER_INPUT_PROBE or BW_INPUT_PROBE): compiled
// only into display variants (gpu_processing.rs `variant_constants`), so
// exports and the general shader keep their code.
override MIXER_PROBES: bool = false;
// Glow, halation and grain: left out of display variants of recipes without
// them (gpu_processing.rs `EFFECTS_FEATURE`), so the driver compiles far less
// code for a first preview (each of glow and halation carries the complete
// tone stage); exports and the general shader keep them (the default).
override ENABLE_EFFECTS: bool = true;
// Tone version 5 and older (`apply_tonal_adjustments_v5`): left out of display
// variants of recipes with a newer tone version (gpu_processing.rs
// `TONE_V5_FEATURE`); exports and the general shader keep it (the default).
override TONE_V5: bool = true;
const MIXER_INPUT_PROBE: u32 = 2u;
const BW_INPUT_PROBE: u32 = 3u;
// The colour editor's input probe (also MIXER_PROBES): `output_space.w` =
// COLOR_RANGE_INPUT_PROBE | part << 4 | slot << 8 (crates/engine
// `color_range_input_probe`), see `color_range_probe_pixel`.
const COLOR_RANGE_INPUT_PROBE: u32 = 4u;
// The Levels pickers' precise probe (also MIXER_PROBES): `output_space.w` =
// LEVELS_PRECISE_PROBE | part << 4 (crates/engine `levels_precise_probe`),
// see `levels_precise_probe_pixel`.
const LEVELS_PRECISE_PROBE: u32 = 5u;
// Tone version 29's anchor probe (crates/engine `WHITES_BLACKS_PROBE`), see
// `whites_blacks_probe_pixel`.
const WHITES_BLACKS_PROBE: u32 = 6u;
// Tone version 30's guard probe (engine `HLSH_GUARD_PROBE`, `hlsh_v30_probe_pixel`).
const HLSH_GUARD_PROBE: u32 = 7u;
const SHARPEN_VIEW_MASK: u32 = 0x40000004u;
const SHARPEN_VIEW_GREY: u32 = 0x40000008u;
// The clipping view's sides (`CLIPPING_VIEW`): crates/engine `CLIPPING_VIEW_*`.
const CLIPPING_VIEW_HIGHLIGHTS: u32 = 0x40000010u;
const CLIPPING_VIEW_SHADOWS: u32 = 0x40000020u;
// In the mask view the sharpening returns its Masking factor m (0–1) as
// SHARPEN_VIEW_MARK - m, below any colour, and `main` reads it from there.
const SHARPEN_VIEW_MARK: f32 = -4.0;

fn sharpen_view_mark(mask: f32) -> vec3<f32> {
    return vec3<f32>(SHARPEN_VIEW_MARK - clamp(mask, 0.0, 1.0));
}

struct CurveSegment {
    endpoints: vec4<f32>,
    coefficients: vec4<f32>,
}
struct PreparedCurve {
    segments: array<CurveSegment, 15>,
    endpoints: vec4<f32>,
    count: u32,
    bypass: u32,
    padding: vec2<u32>,
    segment_starts: array<u32, 16>,
}
// curves: luma, red, green, blue, Luminance (preview_layers.rs). flags.x
// bits 256: the RGB curves are neutral (skipped, exactly), 512: the
// Luminance curve reads its prepared segments, 1024: its sampled table
// (display frames only).
struct PreparedLayer {
    curves: array<PreparedCurve, 5>,
    flags: vec4<u32>,
}
@group(0) @binding(12) var<storage, read> prepared_layers: array<PreparedLayer, 33>;
// Display-only sampled curves: 1,025 RGB entries per mask layer, used when the
// layer's flags contain 8u (built on the CPU within a quarter 8-bit level).
@group(0) @binding(13) var<storage, read> curve_luts: array<vec4<f32>>;

struct Point {
    x: f32,
    y: f32,
    _pad1: f32,
    _pad2: f32,
}

struct HslColor {
    hue: f32,
    saturation: f32,
    luminance: f32,
    // hsl[0] of the photo's adjustments: the colour mixer's response
    // (`hslVersion`) − 1, which its layers render with too; 0 elsewhere.
    response: f32,
}

struct ColorGradeSettings {
    hue: f32,
    saturation: f32,
    luminance: f32,
    _pad: f32,
}

struct ColorCalibrationSettings {
    shadows_tint: f32,
    red_hue: f32,
    red_saturation: f32,
    green_hue: f32,
    green_saturation: f32,
    blue_hue: f32,
    blue_saturation: f32,
    _pad1: f32,
}

struct GlobalAdjustments {
    exposure: f32,
    brightness: f32,
    contrast: f32,
    highlights: f32,
    shadows: f32,
    whites: f32,
    blacks: f32,
    saturation: f32,
    temperature: f32,
    tint: f32,
    vibrance: f32,
    hue: f32,
    // The share of version 7's speck swap applied (color_noise.rs
    // `Tuning::speck_strength`).
    color_noise_speck: f32,
    // 1: the luminance noise reduction also takes out isolated luminance
    // specks (`lumaNoiseVersion` 2, luma_speck).
    luma_speck: f32,
    // 1: the point curves act in the wide working space (wide_curve_input).
    curve_space: u32,

    sharpness: f32,
    luma_noise_reduction: f32,
    color_noise_reduction: f32,
    clarity: f32,
    dehaze: f32,
    structure: f32,
    centre: f32,
    vignette_amount: f32,
    vignette_midpoint: f32,
    vignette_roundness: f32,
    vignette_feather: f32,
    grain_amount: f32,
    grain_size: f32,
    grain_roughness: f32,

    chromatic_aberration_red_cyan: f32,
    chromatic_aberration_blue_yellow: f32,
    show_clipping: u32,
    is_raw_image: u32,
    grain_structure: u32,

    has_lut: u32,
    lut_intensity: f32,
    tonemapper_mode: u32,
    lut_is_scene_referred: u32,
    image_key: f32,
    image_key_low: f32,
    tone_version: f32,

    baseline_exposure: f32,
    noise_level: f32,
    base_curve: f32,
    agx_pipe_to_rendering_matrix: mat3x3<f32>,
    agx_rendering_to_pipe_matrix: mat3x3<f32>,

    // Squared range of the aware expansion of the rebuilt level 1
    // (color_noise.rs `Tuning::finest_aware2`); 0 = plain expansion.
    color_noise_aware2: f32,
    // color_noise.rs `Tuning::aware_far`.
    color_noise_aware_far: f32,
    // The guide of that expansion (color_noise.rs `Tuning::finest_guide_code`):
    // 0 the pixel's chroma, 1 3 x 3 mean, 2 3 x 3 median, 3 switch (median
    // where the pixel is farther than sqrt(k2) noise from it); + 4: the detail
    // kept only by the finest edge guard is the guide's, + 8 edge gate, + 16
    // all detail the guide's; + 32: the detail against the aware expansion
    // of level 1 (version 6, color_noise.rs `Tuning::finest_detail_aware`).
    color_noise_guide: f32,
    color_noise_guide_k2: f32,
    color_grading_shadows: ColorGradeSettings,
    color_grading_midtones: ColorGradeSettings,
    color_grading_highlights: ColorGradeSettings,
    color_grading_global: ColorGradeSettings,
    color_grading_blending: f32,
    color_grading_balance: f32,
    grading_active: u32,
    bw_enabled: u32,

    color_calibration: ColorCalibrationSettings,

    hsl: array<HslColor, 8>,
    luma_curve: array<Point, 16>,
    red_curve: array<Point, 16>,
    green_curve: array<Point, 16>,
    blue_curve: array<Point, 16>,
    luma_curve_count: u32,
    red_curve_count: u32,
    green_curve_count: u32,
    blue_curve_count: u32,
    detail_scale: f32,
    sharpen_radius_offset: f32,
    sharpen_detail_offset: f32,
    sharpen_masking: f32,

    glow_amount: f32,
    halation_amount: f32,
    flare_amount: f32,
    sharpness_threshold: f32,
    profile_curve: array<vec4<f32>, 16>,
    grading_lut: array<vec4<f32>, 32>,
    bw_mix: array<vec4<f32>, 2>,
    levels: array<vec4<f32>, 4>,
    levels_white: vec4<f32>,
    levels_active: vec4<u32>,
    defringe: array<vec4<f32>, 2>,
    color_ranges: array<vec4<f32>, 32>,
    color_range_count: vec4<u32>,
    region_curve: array<vec4<f32>, 64>,
    region_curve_active: vec4<u32>,
    calibration_matrix: mat3x3<f32>,
    calibration_tint: vec4<f32>,
    calibration_active: vec4<u32>,
    vignette_style: vec4<u32>,
    calibration_luma: vec4<f32>,
    sharpen_falloff: vec4<f32>,
    camera_profile: vec4<u32>,
    camera_profile_matrix: mat3x3<f32>,
    camera_profile_hue_sat: vec4<u32>,
    camera_profile_look: vec4<u32>,
    moire: vec4<f32>,
    white_balance: vec4<f32>,
    noise_detail: vec4<f32>,
    output_space: vec4<u32>,
    output_matrix: mat3x3<f32>,
    proof_matrix: mat3x3<f32>,
    proof_inverse: mat3x3<f32>,
    relight: array<vec4<f32>, 20>,
    relight_depth: vec4<u32>,
    relight_surface: vec4<f32>,
    relight_camera: vec4<f32>,
    relight_geometry: vec4<f32>,
    // x = 1: colour noise reduction on the chroma pyramid, y its finest
    // threshold, z the gain's steepness (color_noise.rs).
    color_noise: vec4<f32>,
    // Level-1 window of `chroma_pyramid_texture` (origin) and level 1's size.
    color_noise_window: vec4<u32>,
    // Luminance noise by brightness relative to its median (8 bins of
    // square-root luminance; color_noise.rs `luma_profile`); 0 = none.
    luma_noise_profile: array<vec4<f32>, 2>,
    // Version-five Relight (relight.rs source_uniforms): [0..9] the photo's
    // own lighting (ambient, light, direction), [9] subject texture bound at
    // binding 18, [10] lighting fitted, [11] version five, [12] the
    // subject's median inverse depth.
    relight_source: array<vec4<f32>, 4>,
    // The Luminance curve (apply_luminance_curve); count 0 when it changes
    // nothing.
    luminance_curve: array<Point, 16>,
    luminance_curve_count: u32,
    // The recipe's grain (`grainVersion`): 1 the float-hash grain, 2 the
    // portable grain (apply_portable_grain).
    grain_version: u32,
    // The recipe's Clarity (`clarityVersion`): 1 the band against the plain
    // large blur, 2 against clarity_base.
    clarity_version: u32,
    // The recipe's white balance responses: bits 0–7 Temperature
    // (`temperatureVersion`: 1 luminance kept, 2 coupled), bits 8–15 Tint
    // (`tintVersion`: 1 version 1's travel, 2 Camera Raw's); any 2 uses
    // apply_white_balance_v2, both 1 apply_white_balance.
    temperature_version: u32,
    // Median of the decode's linear luminance (image_key.rs); 0 = unknown.
    image_key_median: f32,
    // 1: colours outside the output space keep their hue (restore_hue).
    gamut_mapping: u32,
    // Film grain colour (`grainColor` / 100): 0 one neutral layer, 1
    // independent dye layers (apply_film_grain).
    grain_color: f32,
    // Read on the CPU only (image_processing.rs `GlobalAdjustments`).
    _capture_gain: u32,
    _scene_black: u32,
    // The recipe's Vibrance (`vibranceVersion`): 1 apply_creative_color's
    // HSV-weighted mix, 2 apply_vibrance_v2.
    vibrance_version: u32,
    // The recipe's Structure (`structureVersion`): 4 fixed-in-pixels two-scale
    // level-field high-pass (`apply_structure_v4`), 3 the fine band against
    // structure3_base (`apply_structure_v3`), older ones against the plain
    // small blur.
    structure_version: u32,
    // The recipe's Dehaze (`dehazeVersion`): 2 lowers with
    // apply_dehaze_lower_v2, 1 with apply_dehaze; raising is apply_dehaze's
    // in both; 3 lowers with apply_dehaze_lower_v3 and raises relative to
    // the airlight.
    dehaze_version: u32,
    // The decode's airlight (airlight.rs, linear, before exposure and
    // baseline); 0 = unknown.
    airlight: f32,
    // 1: bw_toning_lut holds the B&W Toning of a black-and-white photo
    // (apply_bw_toning, bw_toning.rs).
    bw_toning_active: u32,
    // The peak of a PQ/HLG source relative to diffuse white when its
    // highlights roll off into SDR white (renderVersion 20,
    // hdr_source_rolloff); 0 = none.
    hdr_headroom: f32,
    _hdr_rolloff: u32,
    // The noise level the luminance noise reduction is set by where above
    // 0 (lumaNoiseVersion 3: the flattest blocks' level, noise_level.rs
    // measure_blocks), else noise_level (luma_nr_measured). Sharpening
    // keeps noise_level.
    luma_nr_noise: f32,
    _luma_noise_blocks: u32,
    // 1: the manual CA sliders sample red and blue bilinearly (manualCaVersion 2);
    // 0: at the shifted position rounded to a whole pixel.
    ca_subpixel: u32,
    // 1: a phone DNG's Camera Raw defaults (PHONE_WHITES, PHONE_BLACKS)
    // stay out of `whites` / `blacks` (tone version 29, `whites_blacks_split`).
    phone_defaults: u32,
    bw_toning_lut: array<vec4<f32>, 32>,
}

struct MaskAdjustments {
    exposure: f32,
    brightness: f32,
    contrast: f32,
    highlights: f32,
    shadows: f32,
    whites: f32,
    blacks: f32,
    saturation: f32,
    temperature: f32,
    tint: f32,
    vibrance: f32,

    sharpness: f32,
    luma_noise_reduction: f32,
    color_noise_reduction: f32,
    clarity: f32,
    dehaze: f32,
    structure: f32,

    glow_amount: f32,
    halation_amount: f32,
    flare_amount: f32,
    sharpness_threshold: f32,

    hue: f32,
    defringe: f32,
    _pad_cg2: f32,
    color_grading_shadows: ColorGradeSettings,
    color_grading_midtones: ColorGradeSettings,
    color_grading_highlights: ColorGradeSettings,
    color_grading_global: ColorGradeSettings,
    color_grading_blending: f32,
    color_grading_balance: f32,
    grading_active: u32,
    color_range_count: u32,

    hsl: array<HslColor, 8>,
    luma_curve: array<Point, 16>,
    red_curve: array<Point, 16>,
    green_curve: array<Point, 16>,
    blue_curve: array<Point, 16>,
    luma_curve_count: u32,
    red_curve_count: u32,
    green_curve_count: u32,
    blue_curve_count: u32,
    curve_space: u32,
    _pad_end5: f32,
    _pad_end6: f32,
    _pad_end7: f32,
    grading_lut: array<vec4<f32>, 32>,
    color_ranges: array<vec4<f32>, 32>,
    moire: vec4<f32>,
    luminance_curve: array<Point, 16>,
    luminance_curve_count: u32,
    _pad_luminance1: u32,
    _pad_luminance2: u32,
    _pad_luminance3: u32,
}

struct AllAdjustments {
    global: GlobalAdjustments,
    mask_adjustments: array<MaskAdjustments, 32>,
    mask_count: u32,
    tile_offset_x: u32,
    tile_offset_y: u32,
    mask_atlas_cols: u32,
    render_region: vec4<u32>,
    // x != 0: detail_texture holds this tile's detail stage at the global
    // noise-reduction and sharpening amounts (display frames only).
    detail_cache: vec4<u32>,
    // Origin (xy) of the photo window the input and mask textures hold, and
    // the photo's size (zw). Renders larger than the GPU's texture limit go
    // through in windows; coordinates stay in photo pixels.
    source_window: vec4<u32>,
    // Tone version 29's Whites/Blacks (`whites_blacks_v29`): x = 1 when
    // `whites_blacks_table` holds this render's shift tables (engine
    // whites_blacks.rs), y and z the anchors H and T, w the push to white's
    // ramp at H + TOP_REACH (engine `top_cap`).
    whites_blacks: vec4<f32>,
    // Tone version 30's Highlights/Shadows: x = 1 when y holds the photo's
    // guard step (engine `highlights_shadows_guard`, measured by
    // rawtonic_gpu::tone_proxy), the share of the correction it takes.
    highlights_shadows: vec4<f32>,
    // L* 0…100 in steps of 0.1: x = Whites +50, y = Whites +100,
    // z = Blacks −50, w = Blacks −100 (shifts in L*).
    whites_blacks_table: array<vec4<f32>, 1001>,
}

@group(0) @binding(0) var input_texture: texture_2d<f32>;
@group(0) @binding(1) var output_texture: texture_storage_2d<rgba8unorm, write>;
@group(0) @binding(2) var<storage, read> adjustments: AllAdjustments;

@group(0) @binding(3) var mask_textures: texture_2d_array<f32>;

@group(0) @binding(4) var lut_texture: texture_3d<f32>;
@group(0) @binding(5) var lut_sampler: sampler;
// A LUT's shaper stage (`lut_shaper_data`): entry count (0: none), the
// curve's domain minima and maxima, the 3D table's, then the entries.
@group(0) @binding(26) var<storage, read> lut_shaper: array<vec4<f32>>;

@group(0) @binding(6) var sharpness_blur_texture: texture_2d<f32>;
@group(0) @binding(7) var tonal_blur_texture: texture_2d<f32>;
@group(0) @binding(8) var clarity_blur_texture: texture_2d<f32>;
@group(0) @binding(9) var structure_blur_texture: texture_2d<f32>;
// Blur of sigma 1 px for the luminance noise reduction's finest band.
@group(0) @binding(17) var nr_blur_texture: texture_2d<f32>;
// Tone version 25's side level gate per block of the input (`edge_v25_side`,
// edge_gate.wgsl): 1 where it stays shut, 0 where it may open (also the
// placeholder bound when no gate was made).
@group(0) @binding(42) var edge_gate_texture: texture_2d<f32>;
// Structure version 4's medium-scale level fields (`clarity_base::TEXTURE_LEVEL_SHAPE`,
// σ 17 px in source pixels; 1×1×1 placeholder when inactive).
@group(0) @binding(43) var texture_levels_texture: texture_2d_array<f32>;
// Lowered Clarity's fields per block of the input (clarity_lower.wgsl): rows
// of the guided filters' coefficients, then as many rows of the glow
// (`clarity_lower_gain`; a placeholder when Clarity is not lowered).
@group(0) @binding(44) var clarity_lower_texture: texture_2d<f32>;
@group(0) @binding(18) var relight_depth_texture: texture_2d<f32>;
@group(0) @binding(19) var relight_camera_texture: texture_2d<f32>;
@group(0) @binding(20) var relight_scene_texture: texture_2d<f32>;
// Imported patterns, a 2×2 atlas with one slot per light (relight.rs).
@group(0) @binding(21) var relight_pattern_texture: texture_2d<f32>;
// Multi-scale colour noise reduction (color_noise.rs): level 1 of the
// source's chroma pyramid (xy) and its reconstruction (zw), half resolution.
@group(0) @binding(22) var chroma_pyramid_texture: texture_2d<f32>;
// The finest level's local detail energy per input pixel (color_noise.wgsl).
@group(0) @binding(23) var chroma_energy_texture: texture_2d<f32>;

@group(0) @binding(10) var flare_texture: texture_2d<f32>;
@group(0) @binding(11) var flare_sampler: sampler;

// The detail stage (noise reduction and sharpening of the input) depends only
// on the input and the global detail amounts, so display frames compute it
// once per image into a tile-sized cache (addressed like the blur textures).
@group(0) @binding(14) var detail_texture: texture_2d<f32>;
@group(0) @binding(15) var detail_output: texture_storage_2d<rgba32float, write>;

// x of element 0: the number of regions; then the tile-local regions (origin,
// size) one dispatch renders. Workgroups are numbered flat, row by row of a
// RENDER_REGION_GROUPS_X-wide grid, and assigned to the regions in order.
// render_regions[0]: the region count (x) and where the dither reads
// (yz, added to the tile's coordinates): renders in smaller tiles dither
// as in tiles of 2048 (gpu_processing.rs `dither_shift`).
@group(0) @binding(16) var<storage, read> render_regions: array<vec4<u32>>;

// Display frames: the histogram's image, addressed like output_texture. The
// colour before the clipping warnings and the colour range view replaced it
// (as output_texture would hold it without them), and in alpha the clipping
// sides of the pixel (1 shadows, 2 highlights, as bytes; the warnings'
// predicates, whether a warning is on or not). Other renders bind a 1 x 1
// texture, which `main` leaves alone.
@group(0) @binding(28) var analytics_output: texture_storage_2d<rgba8unorm, write>;

// Display frames: the layers' slider sums per pixel (layer_sums.wgsl). Header:
// vec4 0 holds the bit set of the sliders some layer sets (LAYER_SUM_PARAMS,
// two words), unused, and the pixel count; vec4 1 the width, the mask index
// of a layer left out of the sums and whether there is one; vec4s 2-5 that
// layer's values in the slots. The sums follow, one vec4 of four slots per
// pixel (preview_layers.rs `LayerSumsPlan`).
@group(0) @binding(24) var<storage, read> layer_sums: array<vec4<f32>>;

/// The photo's size; the input texture may hold only a window of it. Taken
/// from the texture otherwise: Metal compiled neighbouring arithmetic
/// differently from the uniform alone, and exports with Centré and other
/// tools changed by one level in a few pixels.
fn input_dims() -> vec2<u32> {
    var dims = textureDimensions(input_texture);
    if (any(adjustments.source_window.zw != dims)) {
        dims = adjustments.source_window.zw;
    }
    return dims;
}

/// The input at a photo pixel, which must lie inside the uploaded window.
fn load_input(coord: vec2<i32>) -> vec4<f32> {
    return textureLoad(input_texture, coord - vec2<i32>(adjustments.source_window.xy), 0);
}

override HIGH_PRECISION_OUTPUT: u32 = 0u;

// Several outputs of one render (an export's recipes): `main` stores the
// colour before `encode_output` into an Rgba32Float texture and
// `encode_deferred` encodes it for each output space and precision.
override DEFER_OUTPUT: bool = false;

const LUMA_COEFF = vec3<f32>(0.2126, 0.7152, 0.0722);

fn get_luma(c: vec3<f32>) -> f32 {
    return dot(c, LUMA_COEFF);
}

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    let cutoff = vec3<f32>(0.04045);
    let a = vec3<f32>(0.055);
    let higher = pow((c + a) / (1.0 + a), vec3<f32>(2.4));
    let lower = c / 12.92;
    return select(higher, lower, c <= cutoff);
}

fn linear_to_srgb(c: vec3<f32>) -> vec3<f32> {
    let c_clamped = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));
    let cutoff = vec3<f32>(0.0031308);
    let a = vec3<f32>(0.055);
    let higher = (1.0 + a) * pow(c_clamped, vec3<f32>(1.0 / 2.4)) - a;
    let lower = c_clamped * 12.92;
    return select(higher, lower, c_clamped <= cutoff);
}

fn linear_to_srgb_extended(c: vec3<f32>) -> vec3<f32> {
    let safe_c = max(c, vec3<f32>(0.0));
    let cutoff = vec3<f32>(0.0031308);
    let a = vec3<f32>(0.055);
    let higher = (1.0 + a) * pow(safe_c, vec3<f32>(1.0 / 2.4)) - a;
    let lower = safe_c * 12.92;
    return select(higher, lower, safe_c <= cutoff);
}

// The working gamut (ADR 0010): colours are kept out to the ProPhoto gamut
// as linear sRGB with negative channels, and display values encode them
// with the sRGB curve mirrored below zero. Every output (sRGB, Display P3,
// Adobe RGB, ProPhoto, the display) is this one rendering in its primaries
// and curve, clipped only at the end (encode_output), as Camera Raw clips
// its ProPhoto rendering.
fn outside_unit_cube(c: vec3<f32>) -> bool {
    return any(c < vec3<f32>(0.0)) || any(c > vec3<f32>(1.0));
}

// Scene-linear colour clipped to the ProPhoto gamut from below.
fn gamut_floor(c: vec3<f32>) -> vec3<f32> {
    if (all(c >= vec3<f32>(0.0))) {
        return c;
    }
    return prophoto_to_srgb(max(srgb_to_prophoto(c), vec3<f32>(0.0)));
}

fn below_gamut(c: vec3<f32>) -> bool {
    let p = srgb_to_prophoto(c);
    return min(p.r, min(p.g, p.b)) < 0.0;
}

// Display-referred linear colour clipped to the ProPhoto unit cube.
fn gamut_unit(c: vec3<f32>) -> vec3<f32> {
    if (!outside_unit_cube(c)) {
        return c;
    }
    return prophoto_to_srgb(clamp(srgb_to_prophoto(c), vec3<f32>(0.0), vec3<f32>(1.0)));
}

fn encode_signed(c: vec3<f32>) -> vec3<f32> {
    return sign(c) * linear_to_srgb_extended(abs(c));
}

fn decode_signed(d: vec3<f32>) -> vec3<f32> {
    return sign(d) * srgb_to_linear(abs(d));
}

// Display values → linear, clipped to the gamut.
fn display_to_linear(d: vec3<f32>) -> vec3<f32> {
    return gamut_unit(decode_signed(d));
}

// PQ/HLG highlights rolled off into SDR white (crates/engine hdr_source.rs
// `rolloff`, renderVersion 20): the largest linear ProPhoto channel keeps
// its value up to the knee (0.75 of diffuse white), above it a rational
// shoulder of slope 1 reaches 1.0 at the source's peak `headroom`; the
// colour scales with it, so hue and saturation stay.
fn hdr_source_rolloff(c: vec3<f32>, headroom: f32) -> vec3<f32> {
    const KNEE: f32 = 0.75;
    let p = srgb_to_prophoto(c);
    let m = max(p.r, max(p.g, p.b));
    if (m <= KNEE) {
        return c;
    }
    let a = (headroom - KNEE) / (1.0 - KNEE);
    let t = min((m - KNEE) / (headroom - KNEE), 1.0);
    let rolled = KNEE + (1.0 - KNEE) * (a * t / (1.0 + (a - 1.0) * t));
    return c * (rolled / m);
}

// Linear → display values, clipped to the gamut.
fn linear_to_display(c: vec3<f32>) -> vec3<f32> {
    return encode_signed(gamut_unit(c));
}

// Display values clipped to the gamut.
fn display_unit(d: vec3<f32>) -> vec3<f32> {
    if (!outside_unit_cube(d)) {
        return d;
    }
    return encode_signed(gamut_unit(decode_signed(d)));
}

// A per-channel operation (curves, levels, LUTs) acts on the colour clipped
// to the sRGB cube, `clipped` → `result`; the part of `original` beyond it
// is carried along at the operation's luminance ratio, so colours outside
// sRGB follow the tone change and keep their distance from it. All three
// are display values.
fn carry_beyond_srgb(original: vec3<f32>, clipped: vec3<f32>, result: vec3<f32>) -> vec3<f32> {
    // Nothing beyond the cube to carry (most pixels).
    if (all(original == clipped)) {
        return result;
    }
    let o = decode_signed(original);
    let s = srgb_to_linear(clipped);
    let r = decode_signed(result);
    let ratio = get_luma(max(r, vec3<f32>(0.0))) / max(get_luma(s), 1e-5);
    return display_unit(encode_signed(r + (o - s) * min(ratio, 4.0)));
}

// Point curves of `curves.version` 3 act in the wide working space, as
// Camera Raw's do (notes: reference/point-curve.md): ProPhoto primaries
// encoded with the sRGB curve. Its cube holds the whole working gamut, so
// nothing is carried beyond it. Display values in, curve values out.
fn wide_curve_input(display: vec3<f32>) -> vec3<f32> {
    return linear_to_srgb(srgb_to_prophoto(decode_signed(display)));
}

// Curve values back to display values.
fn wide_curve_output(curved: vec3<f32>) -> vec3<f32> {
    return display_unit(encode_signed(prophoto_to_srgb(srgb_to_linear(curved))));
}

// The same for scene-linear per-channel tone operations: `clipped` is the
// colour floored at zero.
fn carry_scene(original: vec3<f32>, clipped: vec3<f32>, result: vec3<f32>) -> vec3<f32> {
    let ratio = get_luma(max(result, vec3<f32>(0.0))) / max(get_luma(clipped), 1e-6);
    return gamut_floor(result + (original - clipped) * min(ratio, 4.0));
}

// Signed square-root encoding of the colour noise reduction.
fn nr_encode(c: vec3<f32>) -> vec3<f32> {
    return sign(c) * sqrt(abs(c));
}

fn nr_decode(p: vec3<f32>) -> vec3<f32> {
    return p * abs(p);
}

// Lightroom's destination gamut warning colour (linear sRGB).
const PROOF_WARNING_COLOUR: vec3<f32> = vec3<f32>(1.0, 0.0, 0.0);

// Hue space of the gamut mapping: CAM16 (D65, adapting luminance 64 lux / 5π,
// grey background 20 %, complete adaptation), its adapted cone responses
// (linear sRGB in, scaled by F_L / 100) and opponent axes scaled so white
// has lightness 1. Its hue angle is CAM16's hue; the first axis is its
// achromatic response, increasing with lightness. Clipping per channel
// turns saturated blue lights purple or cyan and red-orange flowers red;
// Oklab constant-hue lines turn blue LEDs teal (notes:
// parity-gaps/G01-base-profiles.md, 2026-10-25).
const CAM_IN_R: vec3<f32> = vec3<f32>(0.084755396, 0.168648653, 0.0197274085);
const CAM_IN_G: vec3<f32> = vec3<f32>(0.0413088283, 0.208882542, 0.0229392433);
const CAM_IN_B: vec3<f32> = vec3<f32>(0.00703622307, 0.0372341657, 0.22890093);
const CAM_OUT_R: vec3<f32> = vec3<f32>(19.4533531, -15.6877361, -0.104409575);
const CAM_OUT_G: vec3<f32> = vec3<f32>(-3.85022504, 7.97938598, -0.467827343);
const CAM_OUT_B: vec3<f32> = vec3<f32>(0.0283169887, -0.815738796, 4.44801081);
const CAM_OPP_J: vec3<f32> = vec3<f32>(31.3391443, 15.6695721, 0.783478607);
const CAM_OPP_A: vec3<f32> = vec3<f32>(15.6695721, -17.0940787, 1.42450656);
const CAM_OPP_B: vec3<f32> = vec3<f32>(1.74106357, 1.74106357, -3.48212714);
const CAM_CONE_R: vec3<f32> = vec3<f32>(0.0209239186, 0.0205145376, 0.0131001925);
const CAM_CONE_G: vec3<f32> = vec3<f32>(0.0209239186, -0.0405287206, -0.0118720495);
const CAM_CONE_B: vec3<f32> = vec3<f32>(0.0209239186, -0.0100070915, -0.286566712);
const CAM_KNEE: f32 = 27.13;

fn linear_srgb_to_cam(c: vec3<f32>) -> vec3<f32> {
    let cone = vec3<f32>(dot(CAM_IN_R, c), dot(CAM_IN_G, c), dot(CAM_IN_B, c));
    let y = pow(max(abs(cone), vec3<f32>(1e-12)), vec3<f32>(0.42));
    let r = sign(cone) * y / (y + CAM_KNEE);
    return vec3<f32>(dot(CAM_OPP_J, r), dot(CAM_OPP_A, r), dot(CAM_OPP_B, r));
}

fn cam_to_linear_srgb(p: vec3<f32>) -> vec3<f32> {
    let r = vec3<f32>(dot(CAM_CONE_R, p), dot(CAM_CONE_G, p), dot(CAM_CONE_B, p));
    let a = min(abs(r), vec3<f32>(0.9999));
    let cone = sign(r) * pow(max(CAM_KNEE * a / (1.0 - a), vec3<f32>(1e-12)), vec3<f32>(1.0 / 0.42));
    return vec3<f32>(dot(CAM_OUT_R, cone), dot(CAM_OUT_G, cone), dot(CAM_OUT_B, cone));
}

fn mat3_inverse(m: mat3x3<f32>) -> mat3x3<f32> {
    let a = cross(m[1], m[2]);
    let b = cross(m[2], m[0]);
    let c = cross(m[0], m[1]);
    return transpose(mat3x3<f32>(a, b, c)) * (1.0 / dot(m[0], a));
}

// How far a colour lies outside the unit cube (positive) or inside it
// (negative, the distance to its nearest face).
fn unit_cube_excess(c: vec3<f32>) -> f32 {
    let beyond = max(c - vec3<f32>(1.0), -c);
    return max(beyond.x, max(beyond.y, beyond.z));
}

// A colour outside a space, clipped to its unit cube (`clipped`, the
// space's linear RGB by `to_space`), turned back to the hue of `source`
// (linear sRGB): the clipped colour's lightness and chroma at the source's
// CAM16 hue, its chroma lowered to the gamut where that hue holds less. The
// clip keeps texture and colourfulness; only the hue it bends is restored.
fn restore_hue(source: vec3<f32>, clipped: vec3<f32>, to_space: mat3x3<f32>) -> vec3<f32> {
    let wanted = linear_srgb_to_cam(source);
    let chroma_wanted = length(wanted.yz);
    if (chroma_wanted < 1e-6) {
        return clipped;
    }
    let direction = wanted.yz / chroma_wanted;
    let kept = linear_srgb_to_cam(mat3_inverse(to_space) * clipped);
    let chroma = length(kept.yz);
    let full = to_space * cam_to_linear_srgb(vec3<f32>(kept.x, direction * chroma));
    var high_excess = unit_cube_excess(full);
    if (high_excess <= 0.0) {
        return clamp(full, vec3<f32>(0.0), vec3<f32>(1.0));
    }
    // The chroma where the colour meets the cube: bracketed by halving, then
    // found by false position (Illinois) on the distance to the cube, which
    // is smooth near the root, so neighbouring colours land on neighbouring
    // chromas (halving alone left steps of several output codes).
    var low = 0.0;
    var high = chroma;
    var low_excess = unit_cube_excess(to_space * cam_to_linear_srgb(vec3<f32>(kept.x, vec2<f32>(0.0))));
    for (var i = 0; i < 4; i++) {
        let middle = 0.5 * (low + high);
        let excess = unit_cube_excess(to_space * cam_to_linear_srgb(vec3<f32>(kept.x, direction * middle)));
        if (excess <= 0.0) {
            low = middle;
            low_excess = excess;
        } else {
            high = middle;
            high_excess = excess;
        }
    }
    var side = 0;
    for (var i = 0; i < 3; i++) {
        let guess = low + (high - low) * clamp(-low_excess / max(high_excess - low_excess, 1e-12), 0.0, 1.0);
        let excess = unit_cube_excess(to_space * cam_to_linear_srgb(vec3<f32>(kept.x, direction * guess)));
        if (excess <= 0.0) {
            low = guess;
            low_excess = excess;
            if (side == -1) { high_excess *= 0.5; }
            side = -1;
        } else {
            high = guess;
            high_excess = excess;
            if (side == 1) { low_excess *= 0.5; }
            side = 1;
        }
    }
    let root = low + (high - low) * clamp(-low_excess / max(high_excess - low_excess, 1e-12), 0.0, 1.0);
    return clamp(to_space * cam_to_linear_srgb(vec3<f32>(kept.x, direction * root)), vec3<f32>(0.0), vec3<f32>(1.0));
}

// Where the soft knee of `gamut_mapping` 2 starts: colours from this
// fraction of the way to the gamut's edge on are eased towards it. Of 0.9,
// 0.95 and 0.97 on the slider atlas's 48 frames: from 0.9 saturated colours
// lost enough chroma to show against Camera Raw under lowered Vibrance,
// from 0.97 Temperature +100 clipped more of the photo than Camera Raw
// again (task ATF10F).
const GAMUT_KNEE: f32 = 0.95;
// CAM16 lightness of linear grey 0.5 (linear_srgb_to_cam(vec3(0.5)).x):
// the way to the edge of colours lighter than it is measured from that
// grey.
const KNEE_FOCAL_J: f32 = 0.75139565;
// CAM16 lightness of linear grey 0.05 (about L* 27): the way to the edge
// of colours darker than it is measured from that grey.
const KNEE_DARK_FOCAL_J: f32 = 0.28848386;
// CAM16 chroma (this file's scale) from which the knee acts fully.
const KNEE_FULL_CHROMA: f32 = 0.02;

// How far the point `chroma` along a knee ray lies outside `to_space`'s cube
// (negative: inside). The ray runs from the grey of CAM16 lightness `focal`
// through the colour: lightness `focal + slope * chroma`, hue `direction`.
fn knee_excess(focal: f32, slope: f32, direction: vec2<f32>, chroma: f32, to_space: mat3x3<f32>) -> f32 {
    return unit_cube_excess(to_space * cam_to_linear_srgb(vec3<f32>(focal + slope * chroma, direction * chroma)));
}

// The chroma where that ray meets the cube, between `low` (inside) and
// `high` (outside): `halvings` halvings, then false position (Illinois), as
// restore_hue.
fn knee_crossing(focal: f32, slope: f32, direction: vec2<f32>, low_start: f32, high_start: f32,
                 low_excess_start: f32, high_excess_start: f32, halvings: i32, to_space: mat3x3<f32>) -> f32 {
    var low = low_start;
    var high = high_start;
    var low_excess = low_excess_start;
    var high_excess = high_excess_start;
    for (var i = 0; i < halvings; i++) {
        let middle = 0.5 * (low + high);
        let excess = knee_excess(focal, slope, direction, middle, to_space);
        if (excess <= 0.0) {
            low = middle;
            low_excess = excess;
        } else {
            high = middle;
            high_excess = excess;
        }
    }
    var side = 0;
    for (var i = 0; i < 3; i++) {
        let guess = low + (high - low) * clamp(-low_excess / max(high_excess - low_excess, 1e-12), 0.0, 1.0);
        let excess = knee_excess(focal, slope, direction, guess, to_space);
        if (excess <= 0.0) {
            low = guess;
            low_excess = excess;
            if (side == -1) { high_excess *= 0.5; }
            side = -1;
        } else {
            high = guess;
            high_excess = excess;
            if (side == 1) { low_excess *= 0.5; }
            side = 1;
        }
    }
    return low + (high - low) * clamp(-low_excess / max(high_excess - low_excess, 1e-12), 0.0, 1.0);
}

// The colour restore_hue gives a colour outside `to_space`'s cube, as its
// CAM16 lightness and chroma at the source's hue `direction` (`clipped`:
// the colour clipped to the cube, the space's linear RGB): the clipped
// colour's lightness and chroma, the chroma lowered to the cube where that
// hue holds less. Its own search, so restore_hue of `gamut_mapping` 1
// stays as it was.
fn clipped_lightness_chroma(clipped: vec3<f32>, direction: vec2<f32>, to_space: mat3x3<f32>) -> vec2<f32> {
    let kept = linear_srgb_to_cam(mat3_inverse(to_space) * clipped);
    let chroma = length(kept.yz);
    let full_excess = knee_excess(kept.x, 0.0, direction, chroma, to_space);
    if (full_excess <= 0.0) {
        return vec2<f32>(kept.x, chroma);
    }
    let grey_excess = knee_excess(kept.x, 0.0, direction, 0.0, to_space);
    return vec2<f32>(kept.x, knee_crossing(kept.x, 0.0, direction, 0.0, chroma, grey_excess, full_excess, 4, to_space));
}

// `gamut_mapping` 2 (`renderVersion` 12): saturated colours near or beyond
// the edge of the space that clips (`to_space`, linear RGB from linear
// sRGB) are eased towards it at their own CAM16 hue, so fewer of them end
// on the faces of its cube. How far out a colour lies (u, 1 at the edge):
// inside the space, its chroma over the edge's along a ray from a grey
// through the colour (the grey of its own lightness between linear greys
// 0.05 and 0.5, else the nearer of those two); outside, its chroma over
// the chroma the clip leaves it (restore_hue, `gamut_mapping` 1), which
// is 1 at the edge too, close to the ray's measure beyond it (its excess
// over 1 at a median 0.8 to 1.0 of the ray's on photos) and needs no
// search of its own. From GAMUT_KNEE on, u is squeezed into the rest of
// the way to the edge. A colour inside the space keeps that share of
// its chroma at its own lightness; a colour outside takes the lightness
// and chroma the clip gives it, the chroma short of the clip's by what is
// left of the way: just inside the edge next to it, the clip's
// colourfulness and brightness far outside. (Eased along the ray at their
// own lightness instead, colours beyond the edge came out less colourful
// than the clip's, which is what Camera Raw shows: cyans under Vibrance
// +100 most.) Colours further inside are unchanged, near-neutral ones
// (light highlights) eased less. Clipping and restore_hue handle what is
// left. Linear sRGB in and out. Notes: parity-gaps/G01-base-profiles.md
// (tasks ATF10, ATF10F).
fn ease_into_gamut(colour: vec3<f32>, to_space: mat3x3<f32>) -> vec3<f32> {
    let cam = linear_srgb_to_cam(colour);
    let chroma = length(cam.yz);
    if (chroma < 1e-6) {
        return colour;
    }
    let direction = cam.yz / chroma;
    let in_space = to_space * colour;
    // The lightness and chroma the eased colour starts from, and u.
    var base = vec2<f32>(cam.x, chroma);
    var u = 1.0;
    if (outside_unit_cube(in_space)) {
        base = clipped_lightness_chroma(clamp(in_space, vec3<f32>(0.0), vec3<f32>(1.0)), direction, to_space);
        u = max(chroma / max(base.y, 1e-9), 1.0);
    } else {
        let focal = clamp(cam.x, KNEE_DARK_FOCAL_J, KNEE_FOCAL_J);
        let slope = (cam.x - focal) / chroma;
        let reach = chroma / GAMUT_KNEE;
        let reach_excess = knee_excess(focal, slope, direction, reach, to_space);
        // Further than the knee from the edge (most pixels).
        if (reach_excess <= 0.0) {
            return colour;
        }
        // The edge lies between the colour itself (inside) and `reach`: a
        // narrow bracket, so the crossing is found closely also where the
        // ray leaves the cube near one of its edges (two faces at once;
        // searched from the grey on, u was off there by enough to show as
        // a step between neighbouring colours).
        let edge = knee_crossing(focal, slope, direction, chroma, reach, unit_cube_excess(in_space), reach_excess, 4, to_space);
        u = min(chroma / max(edge, 1e-9), 1.0);
        if (u <= GAMUT_KNEE) {
            return colour;
        }
    }
    // In units of the edge: u from GAMUT_KNEE on is squeezed into
    // GAMUT_KNEE to 1 by a rational knee of slope 1 at its start that
    // approaches the edge as u grows.
    let past = u - GAMUT_KNEE;
    let squeezed = GAMUT_KNEE + past / (1.0 + past / (1.0 - GAMUT_KNEE));
    // Near-neutral colours (light highlights beyond white) are left to the
    // clip, which turns them white; the knee comes in smoothly up to
    // KNEE_FULL_CHROMA.
    let strength = smoothstep(0.0, KNEE_FULL_CHROMA, chroma);
    // The share of the chroma that is kept: of the colour's own inside the
    // space, of the clip's outside it (the same at the edge, where the
    // clip leaves the colour as it is).
    let kept = mix(1.0, squeezed / min(u, 1.0), strength);
    return cam_to_linear_srgb(vec3<f32>(base.x, direction * (base.y * kept)));
}

// The last step: display values → the output space's primaries and curve
// (output_color_space.rs; sRGB for the display), clipped to its gamut
// (with `gamut_mapping`, at the colour's own hue; with 2 eased towards it
// first, ease_into_gamut; non-RAWs from renderVersion 21 take 1, so a
// rendered photo's own colours on its space's edge stay). ProPhoto holds the working gamut, so nothing is
// eased into it.
fn encode_output(d: vec3<f32>) -> vec3<f32> {
    if (adjustments.global.gamut_mapping >= 2u) {
        let proof = adjustments.global.output_space.y;
        var space = adjustments.global.output_space.x;
        var to_space = adjustments.global.output_matrix;
        if (proof != 0u) {
            space = proof - 1u;
            to_space = adjustments.global.proof_matrix;
        }
        if (space != 3u) {
            let colour = decode_signed(d);
            // The gamut warning marks the colours the proofed space does
            // not hold: judged before they are eased into it, as
            // encode_output_v4 judges them, which then marks them.
            var warned = false;
            if (proof != 0u && adjustments.global.output_space.z != 0u) {
                let proofed = to_space * colour;
                warned = any(abs(proofed - clamp(proofed, vec3<f32>(0.0), vec3<f32>(1.0))) > vec3<f32>(1.0 / 255.0));
            }
            if (!warned) {
                let eased = ease_into_gamut(colour, to_space);
                // Colours the knee leaves keep their exact display values.
                if (any(eased != colour)) {
                    return encode_output_v4(encode_signed(eased));
                }
            }
        }
    }
    return encode_output_v4(d);
}

// Clipped to the output space's gamut (`gamut_mapping` 0 and 1).
fn encode_output_v4(d: vec3<f32>) -> vec3<f32> {
    let proof = adjustments.global.output_space.y;
    // sRGB output of a colour inside the sRGB cube: already its encoding.
    if (adjustments.global.output_space.x == 0u && proof == 0u && !outside_unit_cube(d)) {
        return d;
    }
    var colour = decode_signed(d);
    // Soft proofing: the display shows the colour the proofed space keeps
    // (clipped to its gamut, as its export would be), optionally marking
    // colours outside it, as Lightroom's destination gamut warning does.
    if (proof != 0u) {
        let proofed = adjustments.global.proof_matrix * colour;
        var kept = clamp(proofed, vec3<f32>(0.0), vec3<f32>(1.0));
        if (adjustments.global.output_space.z != 0u && any(abs(proofed - kept) > vec3<f32>(1.0 / 255.0))) {
            colour = PROOF_WARNING_COLOUR;
        } else {
            if (adjustments.global.gamut_mapping != 0u && any(proofed != kept)) {
                kept = restore_hue(colour, kept, adjustments.global.proof_matrix);
            }
            colour = adjustments.global.proof_inverse * kept;
        }
    }
    let unclipped = adjustments.global.output_matrix * colour;
    var linear = clamp(unclipped, vec3<f32>(0.0), vec3<f32>(1.0));
    if (adjustments.global.gamut_mapping != 0u && any(unclipped != linear)) {
        linear = restore_hue(colour, linear, adjustments.global.output_matrix);
    }
    switch (adjustments.global.output_space.x) {
        case 2u: { return pow(linear, vec3<f32>(256.0 / 563.0)); }
        case 3u: { return pow(linear, vec3<f32>(256.0 / 461.0)); }
        default: { return linear_to_srgb(linear); }
    }
}

// The clipping warnings' tests (x highlights, y shadows) on display values,
// judged in the space the output clips in: the proofed space while soft
// proofing, otherwise the output space, with encode_output's matrices.
// Thresholds 0.998 and 0.002 are encoded values; in a wide space they are
// compared as that space's linear values. sRGB tests the display values.
// The wide spaces hold sRGB (their matrices from it are non-negative with
// rows summing to one) and their thresholds are no tighter in linear, so a
// colour sRGB does not clip clips in none of them.
/// The channels that clip, as the clipping warnings judge them: bits 0–2
/// red, green, blue beyond the highlight limit, bits 3–5 below the shadow
/// limit, in the output space (or the proofed one).
fn clipping_channels(d: vec3<f32>) -> u32 {
    let srgb_high = d > vec3<f32>(0.998);
    let srgb_low = d < vec3<f32>(0.002);
    let proof = adjustments.global.output_space.y;
    var space = adjustments.global.output_space.x;
    var to_space = adjustments.global.output_matrix;
    if (proof != 0u) {
        space = proof - 1u;
        to_space = adjustments.global.proof_matrix;
    }
    var high = srgb_high;
    var low = srgb_low;
    if (space != 0u && (any(srgb_high) || any(srgb_low))) {
        let linear = to_space * decode_signed(d);
        var limits = srgb_to_linear(vec3<f32>(0.998, 0.002, 0.0)).xy;
        switch (space) {
            case 2u: { limits = pow(vec2<f32>(0.998, 0.002), vec2<f32>(563.0 / 256.0)); }
            case 3u: { limits = pow(vec2<f32>(0.998, 0.002), vec2<f32>(461.0 / 256.0)); }
            default: {}
        }
        high = linear > vec3<f32>(limits.x);
        low = linear < vec3<f32>(limits.y);
    }
    let bits = vec3<u32>(1u, 2u, 4u);
    return dot(select(vec3<u32>(0u), bits, high), vec3<u32>(1u))
        | (dot(select(vec3<u32>(0u), bits, low), vec3<u32>(1u)) << 3u);
}

fn linear_to_vlog(c: vec3<f32>) -> vec3<f32> {
    let safe_c = max(c, vec3<f32>(0.0));
    let low = 5.6 * safe_c + 0.125;
    let log10_val = log2(safe_c + 0.00873) * 0.30102999566398;
    let high = 0.241514 * log10_val + 0.598206;
    return select(high, low, safe_c <= vec3<f32>(0.01));
}

fn rgb_to_hsv(c: vec3<f32>) -> vec3<f32> {
    let c_max = max(c.r, max(c.g, c.b));
    let c_min = min(c.r, min(c.g, c.b));
    let delta = c_max - c_min;
    var h: f32 = 0.0;
    if (delta > 0.0) {
        if (c_max == c.r) { h = 60.0 * (((c.g - c.b) / delta) % 6.0); }
        else if (c_max == c.g) { h = 60.0 * (((c.b - c.r) / delta) + 2.0); }
        else { h = 60.0 * (((c.r - c.g) / delta) + 4.0); }
    }
    if (h < 0.0) { h += 360.0; }
    let s = select(0.0, delta / c_max, c_max > 0.0);
    return vec3<f32>(h, s, c_max);
}

fn hsv_to_rgb(c: vec3<f32>) -> vec3<f32> {
    let h = c.x; let s = c.y; let v = c.z;
    let C = v * s;
    let X = C * (1.0 - abs((h / 60.0) % 2.0 - 1.0));
    let m = v - C;
    var rgb_prime: vec3<f32>;
    if (h < 60.0) { rgb_prime = vec3<f32>(C, X, 0.0); }
    else if (h < 120.0) { rgb_prime = vec3<f32>(X, C, 0.0); }
    else if (h < 180.0) { rgb_prime = vec3<f32>(0.0, C, X); }
    else if (h < 240.0) { rgb_prime = vec3<f32>(0.0, X, C); }
    else if (h < 300.0) { rgb_prime = vec3<f32>(X, 0.0, C); }
    else { rgb_prime = vec3<f32>(C, 0.0, X); }
    return rgb_prime + vec3<f32>(m, m, m);
}

// A layer's Hue (Lightroom's local Hue): turns the hue in Oklab LCh by
// `shift_degrees`, keeping lightness and chroma; a colour that leaves the
// gamut keeps its hue and lightness and loses only the chroma it must.
// Camera Raw's turns in an RGB-like space and changes chroma (×1.5 at 63°)
// and lightness on the way (notes: reference/local-hue.md).
fn apply_hue_shift(color: vec3<f32>, shift_degrees: f32) -> vec3<f32> {
    if (abs(shift_degrees) < 0.01) {
        return color;
    }
    let lab = linear_srgb_to_oklab(color);
    let angle = radians(shift_degrees);
    let c = cos(angle);
    let s = sin(angle);
    let ab = vec2<f32>(lab.y * c - lab.z * s, lab.y * s + lab.z * c);
    var turned = oklab_to_linear_srgb(vec3<f32>(lab.x, ab));
    if (below_gamut(turned)) {
        // Largest chroma scale that stays in gamut (bisection).
        var lo = 0.0;
        var hi = 1.0;
        for (var i = 0; i < 12; i = i + 1) {
            let mid = 0.5 * (lo + hi);
            let candidate = oklab_to_linear_srgb(vec3<f32>(lab.x, ab * mid));
            if (below_gamut(candidate)) { hi = mid; } else { lo = mid; }
        }
        turned = oklab_to_linear_srgb(vec3<f32>(lab.x, ab * lo));
    }
    return gamut_floor(turned);
}

fn hash(p: vec2<f32>) -> f32 {
    var p3  = fract(vec3<f32>(p.xyx) * .1031);
    p3 += dot(p3, p3.yzx + 33.33);
    return fract((p3.x + p3.y) * p3.z);
}

fn gradient_noise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);

    let ga = vec2<f32>(hash(i + vec2(0.0, 0.0)), hash(i + vec2(0.0, 0.0) + vec2(11.0, 37.0))) * 2.0 - 1.0;
    let gb = vec2<f32>(hash(i + vec2(1.0, 0.0)), hash(i + vec2(1.0, 0.0) + vec2(11.0, 37.0))) * 2.0 - 1.0;
    let gc = vec2<f32>(hash(i + vec2(0.0, 1.0)), hash(i + vec2(0.0, 1.0) + vec2(11.0, 37.0))) * 2.0 - 1.0;
    let gd = vec2<f32>(hash(i + vec2(1.0, 1.0)), hash(i + vec2(1.0, 1.0) + vec2(11.0, 37.0))) * 2.0 - 1.0;

    let dot_00 = dot(ga, f - vec2(0.0, 0.0));
    let dot_10 = dot(gb, f - vec2(1.0, 0.0));
    let dot_01 = dot(gc, f - vec2(0.0, 1.0));
    let dot_11 = dot(gd, f - vec2(1.0, 1.0));

    let bottom_interp = mix(dot_00, dot_10, u.x);
    let top_interp = mix(dot_01, dot_11, u.x);

    return mix(bottom_interp, top_interp, u.y);
}

// Grain structures (recipe `grainStructure`, notes: reference/grain.md).
// Even is the original grain: evenly spread, the same in every tone. The
// others are Rawtonic's own procedural grains, measured against the grain
// characters other editors offer: Soft has rounded grains with irregular
// clusters, Clumped gathers fine grain into clumps (Roughness sets how
// strongly, from even to strongly mottled), Speckled scatters bright specks
// over a fine grain, Gritty is a coarse, hard-edged grain. Soft, Speckled
// and Gritty are strongest in the midtones and fade towards black and
// white as film grain does; Even and Clumped stay even across the tones.
// Each is scaled to Even's strength at Roughness 50 (Gritty 1.4x), so
// Amount means the same across structures.
const GRAIN_EVEN: u32 = 0u;
const GRAIN_SOFT: u32 = 1u;
const GRAIN_CLUMPED: u32 = 2u;
const GRAIN_SPECKLED: u32 = 3u;
const GRAIN_GRITTY: u32 = 4u;

// Gradient noise for the grain structures: the same as gradient_noise, kept
// separate so the Even grain compiles exactly as before (byte-identical
// exports of recipes without a structure).
fn grain_noise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    let ga = vec2<f32>(hash(i), hash(i + vec2(11.0, 37.0))) * 2.0 - 1.0;
    let gb = vec2<f32>(hash(i + vec2(1.0, 0.0)), hash(i + vec2(12.0, 37.0))) * 2.0 - 1.0;
    let gc = vec2<f32>(hash(i + vec2(0.0, 1.0)), hash(i + vec2(11.0, 38.0))) * 2.0 - 1.0;
    let gd = vec2<f32>(hash(i + vec2(1.0, 1.0)), hash(i + vec2(12.0, 38.0))) * 2.0 - 1.0;
    let bottom = mix(dot(ga, f), dot(gb, f - vec2(1.0, 0.0)), u.x);
    let top = mix(dot(gc, f - vec2(0.0, 1.0)), dot(gd, f - vec2(1.0, 1.0)), u.x);
    return mix(bottom, top, u.y);
}

fn grain_structure_noise(structure: u32, p: vec2<f32>, roughness: f32) -> f32 {
    if (structure == GRAIN_SOFT) {
        let n = grain_noise(p * 0.8 + vec2<f32>(3.1, 7.7));
        let c = grain_noise(p * 0.3 + vec2<f32>(17.0, 9.0));
        let w = 0.35 + 0.65 * roughness;
        return 0.71 * (n + w * c) / sqrt(1.0 + w * w);
    }
    if (structure == GRAIN_CLUMPED) {
        let fine = grain_noise(p);
        let c = 0.6 * grain_noise(p * 0.4 + vec2<f32>(41.0, 3.0))
            + 0.4 * grain_noise(p * 0.13 + vec2<f32>(13.0, 29.0));
        let k = 1.6 * roughness;
        return 0.71 * (fine * (1.0 + 0.8 * k * c) + 0.9 * k * c) / sqrt(1.0 + 0.43 * k * k);
    }
    if (structure == GRAIN_SPECKLED) {
        let base = grain_noise(p * 0.9 + vec2<f32>(1.7, 4.4));
        let s = grain_noise(p * 0.7 + vec2<f32>(23.0, 31.0));
        let c = grain_noise(p * 0.25 + vec2<f32>(7.0, 2.0));
        let speck = max(s - 0.12, 0.0) * (1.6 + 6.0 * roughness * max(c + 0.1, 0.0));
        // The specks' mean is taken off so the grain does not brighten.
        return 0.575 * (base + speck - (0.0418 + 0.0206 * roughness));
    }
    // Gritty
    let n = grain_noise(p * 0.55 + vec2<f32>(2.3, 8.1))
        + 0.45 * grain_noise(p + vec2<f32>(6.6, 1.9))
        + (0.5 + 0.8 * roughness) * grain_noise(p * 0.2 + vec2<f32>(19.0, 5.0));
    return 0.524 * tanh(1.5 * n);
}

// The grain with a structure other than Even (same strength and tone mask
// as Even, see the grain block in main).
fn apply_grain_structure(rgb: vec3<f32>, coord: vec2<f32>, scale: f32) -> vec3<f32> {
    let structure = adjustments.global.grain_structure;
    var amount = adjustments.global.grain_amount * 0.5;
    let grain_frequency = (1.0 / max(adjustments.global.grain_size, 0.1)) / scale;
    let luma = max(0.0, get_luma(rgb));
    var luma_mask = smoothstep(0.0, 0.15, luma) * (1.0 - smoothstep(0.6, 1.0, luma));
    if (adjustments.global.tonemapper_mode >= 2u) {
        amount *= GRAIN_GAIN * (1.0 + GRAIN_FINE_BOOST * max(0.0, 1.0 - adjustments.global.grain_size * 2.0));
        luma_mask = smoothstep(0.0, 0.03, luma) * (1.0 - smoothstep(0.97, 1.0, luma));
    }
    let noise = grain_structure_noise(structure, coord * grain_frequency, adjustments.global.grain_roughness);
    return rgb + vec3<f32>(noise) * amount * luma_mask * grain_tone_weight(structure, luma);
}

// Film-like tone response: full strength around display level 0.45,
// falling off towards black and white (Even and Clumped: 1 everywhere).
fn grain_tone_weight(structure: u32, luma: f32) -> f32 {
    if (structure == GRAIN_CLUMPED) { return 1.0; }
    let d = luma - 0.45;
    if (structure == GRAIN_SOFT) { return max(1.0 - 3.0 * d * d, 0.35); }
    return max(1.0 - 4.0 * d * d, 0.3);
}

// Portable grain (`grainVersion` 2, notes: reference/grain.md "Portable
// grain"). Version 1 hashes float lattice coordinates (`hash`, fractions of
// products of numbers in the thousands), so a one-ulp difference between
// GPUs or drivers (a fused multiply-add, a division's rounding) gives an
// unrelated gradient: its grain pattern differed on 90 % of the pixels
// between an AMD and an NVIDIA GPU. Version 2 is the same gradient noise
// with the same structures, but the lattice cell and the position in it are
// computed exactly in integers (12 fractional bits) and the gradients come
// from an integer hash, so only the smooth interpolation is in floats and
// GPUs differ by rounding at most.
const GRAIN_FRACTION_BITS: u32 = 12u;
const GRAIN_ONE: u32 = 4096u;

// The 3D PCG hash (Jarzynski and Olano, "Hash Functions for GPU Rendering",
// JCGT 2020).
fn pcg3d(v_in: vec3<u32>) -> vec3<u32> {
    var v = v_in * 1664525u + 1013904223u;
    v.x += v.y * v.z;
    v.y += v.z * v.x;
    v.z += v.x * v.y;
    v ^= v >> vec3<u32>(16u);
    v.x += v.y * v.z;
    v.y += v.z * v.x;
    v.z += v.x * v.y;
    return v;
}

// Lattice cells per pixel in 12-bit fixed point, exactly: the version 1
// frequency 1 / (size * scale) with scale = max(0.1, short side / 1080).
// The size is clamped to 0.1 - 4 (Size slider 5 - 200) so the integer
// steps cannot overflow.
fn portable_grain_cells_per_px() -> u32 {
    let size_q = u32(round(clamp(adjustments.global.grain_size, 0.1, 4.0) * f32(GRAIN_ONE)));
    let dims = input_dims();
    let den = size_q * max(min(dims.x, dims.y), 108u);
    // round(1080 * 2^24 / den) by long division (no 64-bit integers).
    var q = 0u;
    var r = 1080u;
    for (var b = 0u; b < 2u * GRAIN_FRACTION_BITS; b++) {
        r = r << 1u;
        q = q << 1u;
        if (r >= den) {
            r -= den;
            q |= 1u;
        }
    }
    return q + select(0u, 1u, 2u * r >= den);
}

// Gradient noise at pixel `coord` on a lattice of `cells` (fixed point) per
// pixel scaled by `k` and shifted by `offset` (both fixed point); `seed`
// keeps the layers of a structure independent.
fn portable_noise(coord: vec2<u32>, cells: u32, k: u32, offset: vec2<u32>, seed: u32) -> f32 {
    let step = (cells * k + GRAIN_ONE / 2u) >> GRAIN_FRACTION_BITS;
    let low = coord * (step & (GRAIN_ONE - 1u)) + (offset & vec2<u32>(GRAIN_ONE - 1u));
    let i = coord * (step >> GRAIN_FRACTION_BITS) + (offset >> vec2<u32>(GRAIN_FRACTION_BITS))
        + (low >> vec2<u32>(GRAIN_FRACTION_BITS));
    let f = vec2<f32>(low & vec2<u32>(GRAIN_ONE - 1u)) * (1.0 / f32(GRAIN_ONE));
    let u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    let ga = portable_gradient(i, seed);
    let gb = portable_gradient(i + vec2<u32>(1u, 0u), seed);
    let gc = portable_gradient(i + vec2<u32>(0u, 1u), seed);
    let gd = portable_gradient(i + vec2<u32>(1u, 1u), seed);
    let bottom = mix(dot(ga, f), dot(gb, f - vec2(1.0, 0.0)), u.x);
    let top = mix(dot(gc, f - vec2(0.0, 1.0)), dot(gd, f - vec2(1.0, 1.0)), u.x);
    return mix(bottom, top, u.y);
}

// A gradient with both components uniform in [-1, 1), as version 1's.
fn portable_gradient(cell: vec2<u32>, seed: u32) -> vec2<f32> {
    let h = pcg3d(vec3<u32>(cell, seed));
    return vec2<f32>(h.xy >> vec2<u32>(8u)) * (1.0 / 8388608.0) - 1.0;
}

// Version 1's grain layers (gradient_noise / grain_noise at the frequency
// times k plus an offset) with the same factors and offsets in fixed point.
fn portable_grain_noise(structure: u32, coord: vec2<u32>, cells: u32, roughness: f32) -> f32 {
    if (structure == GRAIN_SOFT) {
        let n = portable_noise(coord, cells, 3277u, vec2<u32>(12698u, 31539u), 2u);
        let c = portable_noise(coord, cells, 1229u, vec2<u32>(69632u, 36864u), 3u);
        let w = 0.35 + 0.65 * roughness;
        return 0.71 * (n + w * c) / sqrt(1.0 + w * w);
    }
    if (structure == GRAIN_CLUMPED) {
        let fine = portable_noise(coord, cells, GRAIN_ONE, vec2<u32>(0u), 4u);
        let c = 0.6 * portable_noise(coord, cells, 1638u, vec2<u32>(167936u, 12288u), 5u)
            + 0.4 * portable_noise(coord, cells, 532u, vec2<u32>(53248u, 118784u), 6u);
        let k = 1.6 * roughness;
        return 0.71 * (fine * (1.0 + 0.8 * k * c) + 0.9 * k * c) / sqrt(1.0 + 0.43 * k * k);
    }
    if (structure == GRAIN_SPECKLED) {
        let base = portable_noise(coord, cells, 3686u, vec2<u32>(6963u, 18022u), 7u);
        let s = portable_noise(coord, cells, 2867u, vec2<u32>(94208u, 126976u), 8u);
        let c = portable_noise(coord, cells, GRAIN_ONE / 4u, vec2<u32>(28672u, 8192u), 9u);
        let speck = max(s - 0.12, 0.0) * (1.6 + 6.0 * roughness * max(c + 0.1, 0.0));
        return 0.575 * (base + speck - (0.0418 + 0.0206 * roughness));
    }
    if (structure == GRAIN_GRITTY) {
        let n = portable_noise(coord, cells, 2253u, vec2<u32>(9421u, 33178u), 10u)
            + 0.45 * portable_noise(coord, cells, GRAIN_ONE, vec2<u32>(27034u, 7782u), 11u)
            + (0.5 + 0.8 * roughness) * portable_noise(coord, cells, 819u, vec2<u32>(77824u, 20480u), 12u);
        return 0.524 * tanh(1.5 * n);
    }
    // Even
    let base = portable_noise(coord, cells, GRAIN_ONE, vec2<u32>(0u), 0u);
    let rough = portable_noise(coord, cells, 2458u, vec2<u32>(21299u, 5325u), 1u);
    return mix(base, rough, roughness);
}

// The grain of `grainVersion` 2: version 1's strength and tone masks (the
// grain block in main, apply_grain_structure) with the portable noise.
fn apply_portable_grain(rgb: vec3<f32>, coord: vec2<u32>) -> vec3<f32> {
    let structure = adjustments.global.grain_structure;
    var amount = adjustments.global.grain_amount * 0.5;
    let luma = max(0.0, get_luma(rgb));
    var luma_mask = smoothstep(0.0, 0.15, luma) * (1.0 - smoothstep(0.6, 1.0, luma));
    if (adjustments.global.tonemapper_mode >= 2u) {
        amount *= GRAIN_GAIN * (1.0 + GRAIN_FINE_BOOST * max(0.0, 1.0 - adjustments.global.grain_size * 2.0));
        luma_mask = smoothstep(0.0, 0.03, luma) * (1.0 - smoothstep(0.97, 1.0, luma));
    }
    var tone = 1.0;
    if (structure != GRAIN_EVEN) {
        tone = grain_tone_weight(structure, luma);
    }
    let noise = portable_grain_noise(structure, coord, portable_grain_cells_per_px(), adjustments.global.grain_roughness);
    return rgb + vec3<f32>(noise) * amount * luma_mask * tone;
}

// Film grain (`grainVersion` 3, notes: reference/grain.md "Film grain").
// Grains are disks with random radii at random places in each dye layer of
// a negative (a Boolean model, engine film_grain.rs): a layer of
// normalised density u is covered where a developed grain lies, and the
// pixel reads the covered share over its footprint (tile mips). The grain
// changes the negative's density, and the print turns density into the
// display value through a logistic print response, so the grain is
// strongest in the midtones and fades towards black and white like a
// print's. Colour film has three independent layers; Colour (recipe
// `grainColor`) sets how independent they are (0: one neutral layer, like
// black-and-white film).
@group(0) @binding(27) var<storage, read> film_grain_tile: array<u32>;

// Tile layout (gpu_processing.rs `level_pairs` of film_grain.rs's tile):
// TILE² texels per level at mip 0, per texel one word per pair of
// neighbouring levels (k0, k0 + 1; k0 = -1 the empty level) as half floats.
const FILM_TILE: u32 = 512u;
const FILM_LEVELS: u32 = 12u;
const FILM_WORDS: u32 = 12u;
const FILM_U_MAX: f32 = 0.95;
const FILM_MIPS: u32 = 10u;
const FILM_MIP_BIAS: f32 = 0.5;
// Tile texels per pixel = this (12-bit fixed point) times the portable
// grain's lattice cells per pixel, so the grain keeps its size relative to
// the image (Size).
const FILM_TEXELS_PER_CELL: u32 = 38912u;
// Randomly shifted copies of the tile are blended on a triangle grid of
// this many texels (Heitz and Neyret, "High-Performance By-Example Noise
// using a Histogram-Preserving Blending Operator", 2018), so the tile's
// repeat does not show.
const FILM_BLEND_CELL: f32 = 128.0;
// Print response: display value = 1 / (1 + exp(-slope x)) of the negative's
// density x above mid grey (slope 4 × gamma 1.6).
const FILM_PRINT_SLOPE: f32 = 6.4;
// The negative: fog plus mid grey's density (a third of the layer's
// grains developed, as in a normally exposed negative), and the layer's
// density at full coverage.
const FILM_FOG_MID: f32 = 0.9;
const FILM_DMAX: f32 = 2.4;
// Amount (grain_amount = slider / 200) to the density scale of the grain.
const FILM_GAIN: f32 = 0.26;

// Words before mip `j` of the tile: the sides halve, so the texels before
// it are (4^10 - 4^(10 - j)) / 3.
fn film_mip_offset(j: u32) -> u32 {
    return (0x55555u - (0x55555u >> (2u * j))) * FILM_WORDS;
}

// The level-interpolated fluctuation (level k0 to k0 + 1 by w; k0 = -1 is
// the empty level) of texel (x, y), wrapping, of the mip at `base`.
fn film_texel(base: u32, side: u32, x: u32, y: u32, k0: i32, w: f32) -> f32 {
    let t = base + (y & (side - 1u)) * side + (x & (side - 1u));
    let pair = unpack2x16float(film_grain_tile[t + u32(k0 + 1) * side * side]);
    return mix(pair.x, pair.y, w);
}

// Bilinear read of mip `j` at the mip-0 texel position `pi` + `pf` / 4096.
fn film_sample_mip(pi: vec2<u32>, pf: vec2<u32>, j: u32, k0: i32, w: f32) -> f32 {
    let side = FILM_TILE >> j;
    var ii = pi >> vec2<u32>(j);
    var ff = (((pi & vec2<u32>((1u << j) - 1u)) << vec2<u32>(12u)) | pf) >> vec2<u32>(j);
    // Texel centres; the integer part wraps like the tile.
    let below = ff < vec2<u32>(2048u);
    ii = ii - select(vec2<u32>(0u), vec2<u32>(1u), below);
    ff = select(ff - vec2<u32>(2048u), ff + vec2<u32>(2048u), below);
    let f = vec2<f32>(ff) * (1.0 / 4096.0);
    let base = film_mip_offset(j);
    let a = film_texel(base, side, ii.x, ii.y, k0, w);
    let b = film_texel(base, side, ii.x + 1u, ii.y, k0, w);
    let c = film_texel(base, side, ii.x, ii.y + 1u, k0, w);
    let d = film_texel(base, side, ii.x + 1u, ii.y + 1u, k0, w);
    return mix(mix(a, b, f.x), mix(c, d, f.x), f.y);
}

// The tile read over a pixel's footprint: `s_q` texels per pixel (12-bit
// fixed point) picks the mips, trilinear between them.
fn film_sample(pi: vec2<u32>, pf: vec2<u32>, s_q: u32, k0: i32, w: f32) -> f32 {
    // Bilinear reads of a box-filtered mip blur about half a level more
    // than the footprint: half a level finer matches a box over the pixel.
    let m = max(log2(f32(s_q) * (1.0 / 4096.0)) - FILM_MIP_BIAS, 0.0);
    let j = min(u32(floor(m)), FILM_MIPS - 1u);
    let wm = select(m - floor(m), 0.0, j >= FILM_MIPS - 1u);
    var v = film_sample_mip(pi, pf, j, k0, w);
    if (wm > 0.0) {
        v = mix(v, film_sample_mip(pi, pf, j + 1u, k0, w), wm);
    }
    return v;
}

// One grain field at pixel `coord`: the tile at `s_q` texels per pixel,
// three randomly shifted copies blended on a triangle grid with their
// variance kept (`seed` keeps the fields independent).
fn film_field(coord: vec2<u32>, s_q: u32, seed: u32, k0: i32, w: f32) -> f32 {
    // The pixel's centre, (coord + 0.5) × s, in 12-bit fixed point.
    let low = coord * (s_q & 4095u) + vec2<u32>((s_q >> 1u) & 4095u);
    let pi = coord * (s_q >> 12u) + vec2<u32>(s_q >> 13u) + (low >> vec2<u32>(12u));
    let pf = low & vec2<u32>(4095u);
    let q = (vec2<f32>(pi) + vec2<f32>(pf) * (1.0 / 4096.0)) / FILM_BLEND_CELL;
    let sk = vec2<f32>(q.x - q.y * 0.57735027, q.y * 1.15470054);
    let cell = floor(sk);
    let f = sk - cell;
    let base = vec2<i32>(cell);
    var v1 = base;
    var v2 = base + vec2<i32>(1, 0);
    var v3 = base + vec2<i32>(0, 1);
    var w3 = vec3<f32>(1.0 - f.x - f.y, f.x, f.y);
    if (f.x + f.y >= 1.0) {
        v1 = base + vec2<i32>(1, 1);
        v2 = base + vec2<i32>(0, 1);
        v3 = base + vec2<i32>(1, 0);
        w3 = vec3<f32>(f.x + f.y - 1.0, 1.0 - f.x, 1.0 - f.y);
    }
    // Sharper transitions (weights cubed), then the blend's variance restored.
    w3 = w3 * w3 * w3;
    w3 = w3 / (w3.x + w3.y + w3.z);
    let o1 = pcg3d(vec3<u32>(bitcast<vec2<u32>>(v1), seed)).xy & vec2<u32>(FILM_TILE - 1u);
    let o2 = pcg3d(vec3<u32>(bitcast<vec2<u32>>(v2), seed)).xy & vec2<u32>(FILM_TILE - 1u);
    let o3 = pcg3d(vec3<u32>(bitcast<vec2<u32>>(v3), seed)).xy & vec2<u32>(FILM_TILE - 1u);
    let g = w3.x * film_sample(pi + o1, pf, s_q, k0, w)
        + w3.y * film_sample(pi + o2, pf, s_q, k0, w)
        + w3.z * film_sample(pi + o3, pf, s_q, k0, w);
    return g / sqrt(dot(w3, w3));
}

// One dye layer at normalised density u: fine grains, and with Roughness a
// share from a coarser population (2.5 × the radius, a faster emulsion).
fn film_layer(coord: vec2<u32>, s_q: u32, u: f32, roughness: f32, layer: u32) -> f32 {
    let level = u / FILM_U_MAX * f32(FILM_LEVELS) - 1.0;
    var k0 = i32(floor(level));
    var w = level - floor(level);
    if (k0 >= i32(FILM_LEVELS) - 1) {
        k0 = i32(FILM_LEVELS) - 2;
        w = 1.0;
    }
    let coarse = 0.6 * roughness;
    var g = (1.0 - coarse) * film_field(coord, s_q, 31u + 2u * layer, k0, w);
    if (coarse > 0.0) {
        g += coarse * film_field(coord, s_q * 2u / 5u, 32u + 2u * layer, k0, w);
    }
    return g;
}

fn film_density(v: f32) -> f32 {
    return log(v / (1.0 - v)) / FILM_PRINT_SLOPE;
}

fn apply_film_grain(rgb: vec3<f32>, coord: vec2<u32>) -> vec3<f32> {
    // Finer grain averages out over a pixel; Size keeps most of the strength
    // so Amount stays the strength (Size 25 = grain_size 0.5 unchanged).
    let size = clamp(adjustments.global.grain_size, 0.1, 4.0);
    let amount = adjustments.global.grain_amount * FILM_GAIN * sqrt(0.5 / size);
    let roughness = adjustments.global.grain_roughness;
    let vc = clamp(rgb, vec3<f32>(0.002), vec3<f32>(0.998));
    let x = log(vc / (1.0 - vc)) / FILM_PRINT_SLOPE;
    let cells = portable_grain_cells_per_px();
    let s_q = cells * (FILM_TEXELS_PER_CELL >> 12u) + ((cells * (FILM_TEXELS_PER_CELL & 4095u)) >> 12u);
    let rho = 1.0 - clamp(adjustments.global.grain_color, 0.0, 1.0);
    var grain: vec3<f32>;
    if (rho >= 1.0) {
        // One neutral layer at the luminance's density.
        let l = clamp(get_luma(rgb), 0.002, 0.998);
        let u = clamp((FILM_FOG_MID + film_density(l)) / FILM_DMAX, 0.0, FILM_U_MAX);
        grain = vec3<f32>(film_layer(coord, s_q, u, roughness, 0u));
    } else {
        let u = clamp((vec3<f32>(FILM_FOG_MID) + x) / FILM_DMAX, vec3<f32>(0.0), vec3<f32>(FILM_U_MAX));
        // The blue-sensitive layer has larger grains.
        let layers = vec3<f32>(
            film_layer(coord, s_q, u.r, roughness, 0u),
            film_layer(coord, s_q, u.g, roughness, 1u),
            film_layer(coord, s_q * 4u / 5u, u.b, roughness, 2u),
        );
        // Mixed to correlation rho between the layers, each keeping its variance.
        let a = sqrt(1.0 - rho);
        let c = (sqrt(1.0 + 2.0 * rho) - a) / 3.0;
        grain = a * layers + vec3<f32>(c * (layers.r + layers.g + layers.b));
    }
    let printed = 1.0 / (1.0 + exp(-FILM_PRINT_SLOPE * (x + grain * (FILM_DMAX * amount))));
    return rgb + (printed - vc);
}

// Film grain of `grainVersion` 4 (notes: benchmark-results/grn8-2026-11-23/
// REPORT.md): version 3's grain, from the symmetric tile the renderer binds
// for it, raised in the shadows and printed symmetrically. A step after
// `apply_film_grain`, which stays as it was: a branch inside it changed the
// GPU compiler's rounding of version 3's grain by one code in 0.0002 % of an
// export's values. `grained` is version 3's result for `rgb`; the grain's
// density is read back from it through the print response.
//
// The print's toe flattens grain towards black more than a photographer
// expects from grain that should read in every tone (version 3 kept 0.17 of
// the midtones' strength at display value 0.05): the density is raised below
// mid grey by (4 l (1 - l))^-FILM_SHADOW_LIFT of the pixel's luminance l,
// which undoes that share of the print's slope there (fitted on a tone
// patch to a film-like midtone bump); mid grey and everything brighter keep
// version 3's response. Printed symmetrically, half the print of the grain
// minus half the print of its mirror image, so a dark grain prints as
// strongly as an equal bright one in every tone (the curve alone would
// stretch the bright grains below mid grey and the dark ones above).
const FILM_SHADOW_LIFT: f32 = 0.42;
const FILM_SHADOW_WEIGHT_MAX: f32 = 3.0;

fn film_shadow_weight(l: f32) -> f32 {
    let t = clamp(l, 0.002, 0.5);
    return min(pow(4.0 * t * (1.0 - t), -FILM_SHADOW_LIFT), FILM_SHADOW_WEIGHT_MAX);
}

fn symmetric_film_print(rgb: vec3<f32>, grained: vec3<f32>) -> vec3<f32> {
    let vc = clamp(rgb, vec3<f32>(0.002), vec3<f32>(0.998));
    let x = log(vc / (1.0 - vc)) / FILM_PRINT_SLOPE;
    let printed = clamp(grained - rgb + vc, vec3<f32>(1e-6), vec3<f32>(1.0 - 1e-6));
    let d = (log(printed / (1.0 - printed)) / FILM_PRINT_SLOPE - x) * film_shadow_weight(get_luma(rgb));
    let up = 1.0 / (1.0 + exp(-FILM_PRINT_SLOPE * (x + d)));
    let down = 1.0 / (1.0 + exp(-FILM_PRINT_SLOPE * (x - d)));
    return rgb + 0.5 * (up - down);
}

fn dither(coords: vec2<u32>) -> f32 {
    let p = vec2<f32>(coords);
    return fract(sin(dot(p, vec2<f32>(12.9898, 78.233))) * 43758.5453) - 0.5;
}

fn interpolate_cubic_hermite(x: f32, p1: Point, p2: Point, m1: f32, m2: f32) -> f32 {
    let dx = p2.x - p1.x;
    if (dx <= 0.0) { return p1.y; }
    let t = (x - p1.x) / dx;
    let t2 = t * t;
    let t3 = t2 * t;
    let h00 = 2.0 * t3 - 3.0 * t2 + 1.0;
    let h10 = t3 - 2.0 * t2 + t;
    let h01 = -2.0 * t3 + 3.0 * t2;
    let h11 = t3 - t2;
    return h00 * p1.y + h10 * m1 * dx + h01 * p2.y + h11 * m2 * dx;
}

fn apply_curve(val: f32, points: array<Point, 16>, count: u32) -> f32 {
    if (count < 2u) { return val; }
    var local_points = points;
    let x = val * 255.0;
    if (x <= local_points[0].x) { return local_points[0].y / 255.0; }
    if (x >= local_points[count - 1u].x) { return local_points[count - 1u].y / 255.0; }
    for (var i = 0u; i < 15u; i = i + 1u) {
        if (i >= count - 1u) { break; }
        let p1 = local_points[i];
        let p2 = local_points[i + 1u];
        if (x <= p2.x) {
            let p0 = local_points[max(0u, i - 1u)];
            let p3 = local_points[min(count - 1u, i + 2u)];
            let delta_before = (p1.y - p0.y) / max(0.001, p1.x - p0.x);
            let delta_current = (p2.y - p1.y) / max(0.001, p2.x - p1.x);
            let delta_after = (p3.y - p2.y) / max(0.001, p3.x - p2.x);
            var tangent_at_p1: f32;
            var tangent_at_p2: f32;
            if (i == 0u) { tangent_at_p1 = delta_current; } else {
                if (delta_before * delta_current <= 0.0) { tangent_at_p1 = 0.0; } else { tangent_at_p1 = (delta_before + delta_current) / 2.0; }
            }
            if (i + 1u == count - 1u) { tangent_at_p2 = delta_current; } else {
                if (delta_current * delta_after <= 0.0) { tangent_at_p2 = 0.0; } else { tangent_at_p2 = (delta_current + delta_after) / 2.0; }
            }
            if (delta_current != 0.0) {
                let alpha = tangent_at_p1 / delta_current;
                let beta = tangent_at_p2 / delta_current;
                if (alpha * alpha + beta * beta > 9.0) {
                    let tau = 3.0 / sqrt(alpha * alpha + beta * beta);
                    tangent_at_p1 = tangent_at_p1 * tau;
                    tangent_at_p2 = tangent_at_p2 * tau;
                }
            }
            let result_y = interpolate_cubic_hermite(x, p1, p2, tangent_at_p1, tangent_at_p2);
            return clamp(result_y / 255.0, 0.0, 1.0);
        }
    }
    return local_points[count - 1u].y / 255.0;
}

// Whites: the renderer receives slider / 30; calibrated against Capture One 16
// and Lightroom Classic (notes: reference/tone-controls.md).
// Tone sliders under the Standard / Camera Raw base looks (modes 2 and 3),
// whose curves compress the upper tones more than the Classic curve the
// sliders were first calibrated on (notes: reference/tone-controls.md).
const STANDARD_CONTRAST_PIVOT: f32 = 0.31;
const STANDARD_HIGHLIGHTS_PIVOT: f32 = 0.006;
const STANDARD_HIGHLIGHTS_LOWER: f32 = 1.6;
const STANDARD_HIGHLIGHTS_RAISE: f32 = 1.5;
// Camera Raw look: lowering reaches Capture One's Highlight response on
// reconstructed highlights (notes: reference/highlight-recovery-gfx.md).
const CR_HIGHLIGHTS_LOWER: f32 = 2.5;
const CR_HIGHLIGHTS_SHAPE: f32 = 0.3;
const CR_HIGHLIGHTS_BLEND: f32 = 0.26;
const CR_HIGHLIGHTS_DESAT: f32 = 0.5;
// Tone version 2 (recipe `toneVersion`), lowering Highlights under the Camera
// Raw look: pivot and blend width in units of the look's exposure (baseline
// applied, so the response sits at the same display levels on every
// camera; version 1 varied −0.5 … −1.5 EV at −1 EV by camera), the amount
// steeper towards −100 (−50 is about 0.4 of −100's change, as in Camera Raw
// and Capture One), and more bright local detail restored. Fitted on eight
// RAWs against Capture One 16.6 and Camera Raw, checked on six more (notes:
// reference/highlight-recovery-gfx.md, G05): −50 at −1.5 / −1 / −0.5 EV
// −0.28 / −0.37 / −0.27 EV (Capture One −0.22 / −0.33 / −0.30, Camera Raw
// −0.31 / −0.40 / −0.24; version 1 −0.48 / −0.60 / −0.51); −100 −0.69 /
// −0.95 / −0.86 (Camera Raw −0.65 / −0.91 / −0.73).
// Highlights −100 as a renderer value (slider / 120).
const HL_K100: f32 = 0.8333333;
const HL_V2_PIVOT: f32 = 0.07;
const HL_V2_BLEND: f32 = 0.2;
const HL_V2_LOWER: f32 = 3.8;
const HL_V2_SHAPE: f32 = 1.0;
const HL_V2_AMOUNT_EXPONENT: f32 = 1.7;
const HL_V2_RESTORE: f32 = 1.4;
// Tone version 3: lowering Highlights adapts to the image key, as Camera
// Raw's does. In dark frames (night streets, candles, lamps) it treats the
// frame as up to 2 EV brighter (pivot lower by the shift) and compresses
// ×2 harder per EV of shift; the curve's shape is kept (easing it reached
// as far but flattened bright areas to a milky grey, detail 0.7 of neutral
// against Camera Raw's 1.5–2.3). Blend width and the local base's range
// narrow by 4× per EV of shift, which keeps tones in order across the
// edges of bright areas. The shift falls with the frame's median, 90th
// and 10th percentile (in EV over the black point, with the baseline): the
// median tells a night scene from a frame of mid tones with a dark part
// (p10 and p90 alone shifted a lit Christmas star as far as a toy on
// black). It is zero on frames of daylight or mid-tone key (those render
// as with version 2), faded in by amount^0.5 (−50 at least Camera Raw's −50
// on the night frames), none without a measured median, and faded out on
// frames that are nearly black, fully where the 90th percentile is at the
// black point (a moon on a black sky, where lowering darkens the one thing
// shown; Camera Raw turns it black). Fitted against Camera Raw's −100
// change per neutral L* band on 11 dark and mixed raw.pixls.us frames with
// 27 more as a development set, validated on 10 untouched ones (notes:
// G05).
const HL_V3_SHIFT0: f32 = 7.5;
const HL_V3_MEDIAN_SLOPE: f32 = 1.25;
const HL_V3_KEY_SLOPE: f32 = 0.75;
const HL_V3_LOW_SLOPE: f32 = 0.4;
const HL_V3_SHIFT_MAX: f32 = 2.0;
const HL_V3_GAIN: f32 = 1.0;
const HL_V3_AMOUNT_EXPONENT: f32 = 0.5;
const HL_V3_BLACK_K0: f32 = 0.0;
const HL_V3_BLACK_K1: f32 = 2.0;
const HL_V3_BLEND: f32 = 2.0;
const HL_V3_RANGE: f32 = 2.0;
// Tone version 5: the range of the local base lowered Highlights
// compresses, as a share of the pixel's luminance (version 4: 0.22), and how
// fast it narrows back to version 4's as version 3's dark-frame shift grows
// (per EV of shift). Chosen on 42 frames against Camera Raw and Capture One
// (notes: G05, benchmark-results/hlc-c1-highlights-2026-11-02).
const HL_V5_RANGE: f32 = 1.0;
const HL_V5_DARK: f32 = 4.0;
// Tone version 7: version 3's dark-frame shift went 1.5–3.7 times as far
// as Capture One's −100 and up to 1.9 times Camera Raw's on night frames
// (murky night photos: the lights and the upper midtones darkened). The
// shift is now at most HL_V7_SHIFT0 − HL_V7_KEY_SLOPE · 90th percentile −
// HL_V7_MEDIAN_SLOPE · median (EV over the black point with the baseline):
// a dark frame whose lights fill a good part of it (high 90th percentile)
// keeps version 2's response, which already lowers them between Capture
// One's and Camera Raw's; a night frame of small lights keeps part of the
// shift. The local base's range still narrows by the uncapped shift
// (tone order). Chosen on 8 dark frames against Camera Raw and Capture
// One, checked on 11 held out (notes: G05,
// benchmark-results/hln-night-highlights-2026-11-03).
const HL_V7_SHIFT0: f32 = 3.8;
const HL_V7_KEY_SLOPE: f32 = 0.65;
const HL_V7_MEDIAN_SLOPE: f32 = 0.35;
// Tone version 4: lowering Highlights adapts to bright frames too, as
// Camera Raw's does. On frames of bright key (snow, overcast or bright
// skies, white rooms) Camera Raw's −100 lowers broad bright areas only
// 0.2–0.7 times as far as on a frame of mid tones; how far followed the
// frame's 10th percentile and median (log ratio against version 3,
// leave-one-out rmse 0.31 EV against a spread of 0.69). Version 4
// compresses such a frame as if it were up to 2 EV darker (gentler, the
// same mechanism as version 3's shift in the other direction) but keeps
// version 3's pivot and blend width (raising them too left the upper
// midtones untouched where Camera Raw still lowers them a little). The
// shift is HL_V4_BRIGHT0 − HL_V4_BRIGHT_MEDIAN_SLOPE · Km −
// HL_V4_BRIGHT_LOW_SLOPE · Kl where negative (EV over the black point
// with the baseline, as in version 3): none where the 10th percentile is
// at the black point and the median less than 5 EV above it. The local
// base's range keeps version 3's narrowing for its dark-frame shift only.
// Fitted against Camera Raw's −100 and −40 change on 23 raw.pixls.us
// frames, checked on 25 untouched ones (−100: ΔE×100 of the change in
// broad bright areas 7.5 → 2.3; notes:
// benchmark-results/hl-highlights-2026-11-01).
const HL_V4_BRIGHT0: f32 = 0.8;
const HL_V4_BRIGHT_MEDIAN_SLOPE: f32 = 0.157;
const HL_V4_BRIGHT_LOW_SLOPE: f32 = 0.36;
const HL_V4_BRIGHT_MAX: f32 = 2.0;
const CR_HIGHLIGHTS_DESAT_START: f32 = 0.9;
const CR_HIGHLIGHTS_DESAT_END: f32 = 2.5;
const STANDARD_WHITES_RAISE: f32 = 1.7;
const STANDARD_WHITES_LOWER: f32 = 1.9;
const STANDARD_CONTRAST_RAISE: f32 = 1.35;

fn base_look_is_standard() -> bool {
    return adjustments.global.tonemapper_mode >= 2u;
}

fn base_look_is_camera_raw() -> bool {
    return adjustments.global.tonemapper_mode == 3u;
}

// Tone sliders under the Camera Raw look follow Lightroom Classic's measured
// display-EV change by display level (ILCE-7M3 sweeps, notes: reference/
// tone-controls.md), on one grid: −10…−3 EV in 1 EV steps, then 0.5 EV.
// Shadows and Blacks act on the blurred luminance (detail is kept), with the
// ±50 response as an exponent on the amount; Whites and Contrast act per
// channel like a tone curve, linear between their ±50 and ±100 responses.
const CR_SHADOWS_RAISE = array<f32, 14>(1.16, 1.16, 1.81, 2.46, 1.9, 1.34, 0.89, 0.44, 0.28, 0.12, 0.075, 0.03, 0.01, 0.0);
const CR_SHADOWS_LOWER = array<f32, 14>(-3.09, -3.09, -2.615, -2.14, -1.82, -1.5, -0.975, -0.45, -0.29, -0.13, -0.085, -0.04, -0.01, 0.0);
const CR_BLACKS_RAISE = array<f32, 14>(1.14, 1.14, 1.22, 1.3, 1.16, 1.02, 0.81, 0.6, 0.465, 0.33, 0.205, 0.08, 0.02, 0.0);
const CR_BLACKS_LOWER = array<f32, 14>(-10.0, -10.0, -10.0, -10.0, -8.33, -6.66, -4.02, -1.38, -1.025, -0.67, -0.415, -0.16, -0.04, 0.0);
const CR_SHADOWS_RAISE_EXPONENT: f32 = 1.1;
const CR_SHADOWS_LOWER_EXPONENT: f32 = 0.95;
const CR_BLACKS_RAISE_EXPONENT: f32 = 1.0;
const CR_BLACKS_LOWER_EXPONENT: f32 = 2.0;
const CR_WHITES_RAISE_50 = array<f32, 14>(0.01, 0.01, 0.01, 0.026, 0.051, 0.08, 0.115, 0.186, 0.226, 0.245, 0.266, 0.291, 0.5, 0.0);
const CR_WHITES_RAISE_100 = array<f32, 14>(0.03, 0.05, 0.1, 0.17, 0.31, 0.467, 0.682, 1.005, 1.067, 1.112, 1.126, 1.331, 0.562, 0.0);
const CR_WHITES_LOWER_50 = array<f32, 14>(0.0, 0.0, -0.01, -0.02, -0.036, -0.055, -0.082, -0.124, -0.159, -0.178, -0.192, -0.208, -0.164, -0.2);
const CR_WHITES_LOWER_100 = array<f32, 14>(0.0, 0.0, -0.01, -0.02, -0.036, -0.06, -0.094, -0.146, -0.189, -0.223, -0.251, -0.295, -0.278, -0.45);
const CR_CONTRAST_RAISE_50 = array<f32, 14>(-1.33, -1.27, -1.18, -1.129, -0.995, -0.802, -0.581, -0.369, -0.01, 0.099, 0.199, 0.266, 0.187, 0.0);
const CR_CONTRAST_RAISE_100 = array<f32, 14>(-3.67, -3.42, -3.12, -2.813, -2.496, -1.881, -1.268, -0.77, -0.02, 0.195, 0.399, 0.542, 0.354, 0.0);
const CR_CONTRAST_LOWER_50 = array<f32, 14>(0.97, 0.92, 0.88, 0.797, 0.734, 0.607, 0.438, 0.28, 0.01, -0.076, -0.169, -0.243, -0.187, 0.0);
const CR_CONTRAST_LOWER_100 = array<f32, 14>(1.9, 1.8, 1.68, 1.508, 1.382, 1.12, 0.789, 0.492, 0.01, -0.135, -0.302, -0.444, -0.435, 0.0);
// toneVersion 15's Contrast (notes: benchmark-results/
// atf5-contrast-2026-11-08): the tables above put the curve's pivot too
// high for photographs. At equal global contrast (std of blurred L*) their
// +100 left L* 30–40 2.9 / 3.5 darker than Camera Raw / Capture One and
// −100 lifted L* 40–50 1.6 / 2.1 more than either (ATL slider atlas, 48
// frames). These lower the pivot: + darkens less from display −5 to
// −2.5 EV and lifts a little more from −2 to −1 EV; − lifts less around
// −3…−2.5 EV. Other grid points are unchanged. −100's −2.5 EV point stops
// at −0.01: the fitted −0.05 turned tones over there by about 0.014 EV
// (GPU test `camera_raw_tone_sliders_keep_tones_in_order`).
const CR_CONTRAST_V15_RAISE_50 = array<f32, 14>(-1.33, -1.27, -1.18, -1.129, -0.995, -0.802, -0.5, -0.26, 0.04, 0.14, 0.23, 0.266, 0.187, 0.0);
const CR_CONTRAST_V15_RAISE_100 = array<f32, 14>(-3.67, -3.42, -3.12, -2.813, -2.496, -1.76, -1.01, -0.5, 0.1, 0.3, 0.49, 0.57, 0.354, 0.0);
const CR_CONTRAST_V15_LOWER_50 = array<f32, 14>(0.97, 0.92, 0.88, 0.797, 0.734, 0.607, 0.438, 0.23, -0.02, -0.076, -0.169, -0.243, -0.187, 0.0);
const CR_CONTRAST_V15_LOWER_100 = array<f32, 14>(1.9, 1.8, 1.68, 1.508, 1.382, 1.12, 0.789, 0.38, -0.01, -0.135, -0.302, -0.444, -0.435, 0.0);
const CR_DEHAZE_RAISE: f32 = 0.7;
const CR_DEHAZE_LOWER: f32 = 0.9;
const CR_DEHAZE_CHROMA: f32 = 1.9;
const CR_CONTRAST_CHANNEL_MIX: f32 = 0.7;
const CR_ROLLOFF_KNEE: f32 = 0.55;
const CR_ROLLOFF_LIMIT: f32 = 1.02;
// Share of the smallest channel taken from Camera Raw's curve ratio rather
// than from scaling with the largest channel's roll-off.
const CR_ROLLOFF_CONVERGE: f32 = 0.5;

// toneVersion 11's white tail (notes: benchmark-results/
// r23b-white-rolloff-2026-11-07): the roll-off's exponential reached white
// at ramped ≈ 2.03 and clipped there, so the RAW's top ~1 EV (2.5 EV more
// at Exposure +2.5) rendered flat white. From CR_TAIL_START the distance to
// white instead falls as a power of the level (about −2 EV of distance per
// EV of scene light, CR_TAIL_POWER), continuous in value and slope, and
// never reaches white: levels below CR_TAIL_START render as before.
const CR_TAIL_START: f32 = 1.4;
const CR_TAIL_POWER: f32 = 2.0;

fn cr_white_tail() -> bool {
    return adjustments.global.tone_version > 10.5;
}

// The level where the version-10 roll-off reaches white and clips.
fn cr_rolloff_white_level() -> f32 {
    let span = CR_ROLLOFF_LIMIT - CR_ROLLOFF_KNEE;
    return CR_ROLLOFF_KNEE + span * log(span / (CR_ROLLOFF_LIMIT - 1.0));
}

// The roll-off above the knee and its slope (d out / d in).
fn cr_rolloff_slope(x: f32) -> vec2<f32> {
    let span = CR_ROLLOFF_LIMIT - CR_ROLLOFF_KNEE;
    if (!cr_white_tail() || x <= CR_TAIL_START) {
        let falloff = exp(-(x - CR_ROLLOFF_KNEE) / span);
        return vec2<f32>(CR_ROLLOFF_KNEE + span * (1.0 - falloff), falloff);
    }
    let slope = exp(-(CR_TAIL_START - CR_ROLLOFF_KNEE) / span);
    let room = 1.0 - (CR_ROLLOFF_KNEE + span * (1.0 - slope));
    let u = 1.0 + slope * (x - CR_TAIL_START) / (room * CR_TAIL_POWER);
    let falloff = pow(u, -CR_TAIL_POWER);
    return vec2<f32>(1.0 - room * falloff, slope * falloff / u);
}

// The neutral look's highlight roll-off of the largest channel (ramped
// linear).
fn cr_rolloff(x: f32) -> f32 {
    if (x <= CR_ROLLOFF_KNEE) {
        return x;
    }
    return cr_rolloff_slope(x).x;
}

// Position on the tone grid: index and fraction.
fn cr_grid(level: f32) -> vec2<f32> {
    var f: f32;
    if (level < -3.0) {
        f = level + 10.0;
    } else {
        f = 7.0 + (level + 3.0) * 2.0;
    }
    f = clamp(f, 0.0, 13.0);
    let i = min(floor(f), 12.0);
    return vec2<f32>(i, f - i);
}

// The slope below the black ramp: infinite, so tone gains there are 1.
const CR_SLOPE_CRUSHED: f32 = 1e30;

// Slope (display EV per scene EV) of the curve segment `segment` (0..47);
// −1 is the straight extension below the first point.
fn camera_raw_curve_segment_slope(segment: i32, own_curve: bool) -> f32 {
    if (segment < 0) {
        return 1.0;
    }
    let i = u32(min(segment, 47));
    var a = DEFAULT_TONE_CURVE[i];
    var b = DEFAULT_TONE_CURVE[i + 1u];
    if (own_curve) {
        a = profile_curve_value(i);
        b = profile_curve_value(i + 1u);
    }
    return (b - a) * 4.0;
}

// Display EV and its slope against scene EV for a scene luminance under the
// Camera Raw look (black ramp and curve evaluated once, slope analytically).
//
// Both must be continuous in the luminance: the tone sliders turn a
// display-EV change into a gain by dividing by the slope, and Shadows and
// Blacks take it from the blurred luminance, so any step shows as contour
// lines along that blur. Below the black ramp (crushed to black) the slope
// is infinite, which leaves those pixels unchanged as the ramp's toe does
// next to it. A slope of 0 there gave them the largest gain (×14.6 at
// Shadows +100, ×80 per channel at Contrast −100) and lifted near-black
// shadows into grey blobs and speckles.
fn camera_raw_level_slope(luma: f32) -> vec2<f32> {
    return camera_raw_level_slope_black(luma, camera_raw_black());
}

// `camera_raw_level_slope` with the black level given (the sharpening's
// Masking reads the look without the Exposure slider, `sharpen_v7_tone_weight`).
fn camera_raw_level_slope_black(luma: f32, black: f32) -> vec2<f32> {
    let x_in = max(luma, 0.0) * exp2(adjustments.global.baseline_exposure);
    let ramp_slope = 1.0 / (1.0 - black);
    let radius = min(0.5 * black, 0.0625 / ramp_slope);
    var x: f32;
    var dx: f32;
    // The toe's EV slope x_in · dx / x is 2 · x_in / y; taken directly where
    // x falls below the 1e-9 floor of the level, which made the slope
    // collapse right above the toe's bottom (Contrast −100 lifted such a
    // pixel ×80).
    var toe_ev_slope = 0.0;
    if (x_in <= black - radius) {
        return vec2<f32>(-20.0, CR_SLOPE_CRUSHED);
    } else if (x_in >= black + radius) {
        x = (x_in - black) * ramp_slope;
        dx = ramp_slope;
    } else {
        let y = x_in - (black - radius);
        x = ramp_slope / (4.0 * radius) * y * y;
        dx = ramp_slope / (2.0 * radius) * y;
        if (x < 1e-9) {
            toe_ev_slope = 2.0 * x_in / y;
        }
    }
    if (adjustments.global.profile_curve[15].w > 1.5 && x > CR_ROLLOFF_KNEE) {
        let rolled = cr_rolloff_slope(x);
        dx *= rolled.y;
        x = rolled.x;
    }
    let flag = adjustments.global.profile_curve[15].w;
    // 1: the file's own curve; 3: an own curve with neutral colour.
    // 4: a camera profile's curve (5: the profile uses the default curve).
    let own_curve = (flag > 0.5 && flag < 1.5) || (flag > 2.5 && flag < 4.5);
    if (x >= 1.0) {
        // White: the curve's last segment, so the slope (and with it the
        // tone gains) stays continuous where a look without the roll-off
        // clips. A slope of 0 here stepped Whites −100 down by 0.24 EV at
        // white under the file's own curve.
        return vec2<f32>(0.0, camera_raw_curve_segment_slope(47, own_curve) * x_in * dx / x);
    }
    let ev = log2(max(x, 1e-9));
    let position = (ev - DEFAULT_TONE_CURVE_START_EV) * 4.0;
    var level: f32;
    var curve_slope = 1.0;
    if (position <= 0.0) {
        let first = select(DEFAULT_TONE_CURVE[0], profile_curve_value(0u), own_curve);
        level = ev + first - DEFAULT_TONE_CURVE_START_EV;
    } else {
        let index = min(u32(position), 47u);
        let t = position - f32(index);
        var a = DEFAULT_TONE_CURVE[index];
        var b = DEFAULT_TONE_CURVE[index + 1u];
        if (own_curve) {
            a = profile_curve_value(index);
            b = profile_curve_value(index + 1u);
        }
        level = mix(a, b, t);
        // The slope at each curve point is the mean of its two segments,
        // interpolated between the points (a per-segment slope stepped by up
        // to 0.3 EV of gain every 0.25 EV).
        let s = i32(index);
        let before = camera_raw_curve_segment_slope(s - 1, own_curve);
        let segment = (b - a) * 4.0;
        let after = camera_raw_curve_segment_slope(s + 1, own_curve);
        curve_slope = mix(0.5 * (before + segment), 0.5 * (segment + after), t);
    }
    if (toe_ev_slope > 0.0) {
        return vec2<f32>(level, curve_slope * toe_ev_slope);
    }
    return vec2<f32>(level, curve_slope * x_in * dx / max(x, 1e-9));
}

fn cr_gain(delta: f32, slope: f32) -> f32 {
    return exp2(delta / max(slope, 0.3));
}

// The toe: Shadows +, Blacks + and Contrast − around and below the black
// point. Turning a display-EV change into a gain through the slope gives
// ≈ ×1 there (the black ramp's slope in EV grows without bound towards
// black), so the deepest tones stayed black with a steep, darker core next
// to lifted mid-shadows. Camera Raw instead lifts them by a scene gain that
// barely depends on the level in the toe and reveals detail inside crushed
// black. Measured per Camera Raw neutral-L* bin as the scene gain that
// gives Camera Raw's result through our neutral look (notes: reference/
// tone-controls.md, 2026-10-10): first on five cameras against Adobe
// Standard renders, refitted on 60 cameras against Camera Raw's actual
// default (Adobe Standard with the Adobe Color look, darker in the
// shadows), which lowered Blacks + and Contrast − by 0.2–0.3 EV around
// the black point. Log2 gain at ±50 and ±100 by log2(scene / black point)
// from −1 to 5 in 0.5 steps, constant below. It only adds to the
// slope-based lift where that is weaker, so mid-shadows keep their fit.
const CR_TOE_SHADOWS_50 = array<f32, 13>(1.1, 1.07, 0.93, 0.84, 0.73, 0.64, 0.54, 0.48, 0.36, 0.23, 0.14, 0.08, 0.0);
const CR_TOE_SHADOWS_100 = array<f32, 13>(1.6, 1.52, 1.55, 1.46, 1.33, 1.18, 1.0, 0.88, 0.65, 0.46, 0.32, 0.22, 0.0);
const CR_TOE_BLACKS_50 = array<f32, 13>(1.54, 1.24, 0.94, 0.72, 0.63, 0.53, 0.46, 0.42, 0.34, 0.26, 0.19, 0.16, 0.0);
const CR_TOE_BLACKS_100 = array<f32, 13>(1.73, 1.47, 1.17, 1.01, 0.96, 0.89, 0.84, 0.78, 0.68, 0.58, 0.49, 0.42, 0.0);
const CR_TOE_CONTRAST_50 = array<f32, 13>(1.16, 0.98, 0.79, 0.72, 0.59, 0.51, 0.44, 0.42, 0.33, 0.21, 0.08, 0.0, 0.0);
const CR_TOE_CONTRAST_100 = array<f32, 13>(1.56, 1.36, 1.18, 1.11, 0.95, 0.86, 0.78, 0.71, 0.57, 0.38, 0.18, 0.0, 0.0);

// Position on the toe grid for a (blurred or channel) scene luminance.
// Without a black point (DefaultBlackRender = None) there is no toe.
fn cr_toe_position(luma: f32) -> vec2<f32> {
    let black = camera_raw_black();
    var f = 12.0;
    if (black > 0.0) {
        let x_in = max(luma, 0.0) * exp2(adjustments.global.baseline_exposure);
        f = clamp((log2(max(x_in, 1e-12) / black) + 1.0) * 2.0, 0.0, 12.0);
    }
    let i = min(floor(f), 11.0);
    return vec2<f32>(i, f - i);
}

fn cr_toe_shadows(p: vec2<f32>, amount: f32) -> f32 {
    let i = u32(p.x);
    return cr_two_point(
        mix(CR_TOE_SHADOWS_50[i], CR_TOE_SHADOWS_50[i + 1u], p.y),
        mix(CR_TOE_SHADOWS_100[i], CR_TOE_SHADOWS_100[i + 1u], p.y), amount);
}

fn cr_toe_blacks(p: vec2<f32>, amount: f32) -> f32 {
    let i = u32(p.x);
    return cr_two_point(
        mix(CR_TOE_BLACKS_50[i], CR_TOE_BLACKS_50[i + 1u], p.y),
        mix(CR_TOE_BLACKS_100[i], CR_TOE_BLACKS_100[i + 1u], p.y), amount);
}

fn cr_toe_contrast(p: vec2<f32>, amount: f32) -> f32 {
    let i = u32(p.x);
    return cr_two_point(
        mix(CR_TOE_CONTRAST_50[i], CR_TOE_CONTRAST_50[i + 1u], p.y),
        mix(CR_TOE_CONTRAST_100[i], CR_TOE_CONTRAST_100[i + 1u], p.y), amount);
}

// The toe lift added to a log2 gain: up to the toe's gain where the
// slope-based lift is smaller, nothing where it is larger. Continuous in
// both (also where the slope-based gain is negative, e.g. Contrast − above
// its pivot, the toe is 0 there).
fn cr_with_toe(log_gain: f32, toe: f32) -> f32 {
    return log_gain + max(toe - max(log_gain, 0.0), 0.0);
}

// Camera Raw's Shadows adapts to the photograph (Blacks and Contrast do
// not). Fitted per log2(scene / black point) band on 60 raw.pixls.us
// cameras and checked on 29 held-out ones (notes: reference/
// tone-controls.md, 2026-10-10), with K = log2(90th percentile of scene
// luminance with the baseline / 0.006) and R = log2(p90 / p10) of the
// decode (image_key.rs; 0 = unknown: no adaptation):
// - raising lifts more on brighter (K) and wider-ranged (R) frames,
//   ×amount^1.3 and ×amount^0.4 (±50 adapted 0.4 and 0.75 as much); not
//   below the black point, where adapting did worse on held-out cameras;
// - lowering darkens more on brighter frames (K, ×amount^0.8);
// - corrections at the reference key, at ±50 and ±100 (references:
//   Camera Raw's default Adobe Color): lowering (Lightroom's −100 table
//   darkened u 0–1.5 up to 0.45 EV more than Camera Raw) and raising
//   (u 1.5–2 lifted 0.12 EV, ±50 u 0–1.5 0.15 EV too much).
// Tables per unit of K − K0 or R − R0 or of log2 gain, log2 u from −1 to
// 7 in 0.5 steps.
const CR_KEY0: f32 = 5.94;
const CR_KEY_RANGE: f32 = 2.0;
const CR_RANGE0: f32 = 4.1;
const CR_RANGE_RANGE: f32 = 3.0;
// Narrow frames lose at most one range EV of lift: an α7R III frame with a
// narrow range needed more lift than any global statistic predicts (a local
// effect), and the limit cost held-out cameras almost nothing.
const CR_RANGE_LOW: f32 = 1.0;
const CR_RANGE_FLOOR: f32 = 0.000244140625;
const CR_KEY_RAISE_EXPONENT: f32 = 1.3;
const CR_RANGE_RAISE_EXPONENT: f32 = 0.4;
const CR_ADAPT_KEEP: f32 = 0.25;
const CR_SHADOWS_KEY_RAISE = array<f32, 17>(0.0, 0.0, 0.13, 0.26, 0.28, 0.29, 0.31, 0.33, 0.28, 0.27, 0.23, 0.18, 0.1, 0.09, 0.03, 0.0, 0.0);
const CR_SHADOWS_RANGE_RAISE = array<f32, 17>(0.0, 0.0, 0.1, 0.2, 0.16, 0.12, 0.11, 0.09, 0.1, 0.07, 0.04, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
const CR_SHADOWS_KEY_LOWER = array<f32, 17>(0.12, 0.17, 0.22, 0.2, 0.19, 0.19, 0.27, 0.34, 0.38, 0.33, 0.26, 0.18, 0.12, 0.08, 0.03, 0.0, 0.0);
const CR_SHADOWS_RAISE_FIX_50 = array<f32, 17>(0.15, 0.02, -0.14, -0.15, -0.18, -0.17, -0.11, -0.06, -0.02, 0.01, 0.03, 0.05, 0.04, -0.03, 0.0, 0.0, 0.0);
const CR_SHADOWS_RAISE_FIX_100 = array<f32, 17>(0.19, 0.14, -0.08, 0.03, -0.01, -0.12, -0.12, -0.04, -0.01, 0.02, 0.06, 0.06, 0.06, -0.02, 0.0, 0.0, 0.0);
const CR_SHADOWS_LOWER_FIX_50 = array<f32, 17>(0.0, 0.0, 0.0, 0.14, 0.2, 0.15, 0.06, -0.01, -0.03, 0.0, -0.03, -0.02, -0.02, -0.04, 0.0, 0.0, 0.0);
const CR_SHADOWS_LOWER_FIX_100 = array<f32, 17>(0.0, 0.0, 0.0, 0.15, 0.35, 0.36, 0.24, 0.12, 0.03, 0.0, -0.05, -0.05, -0.04, -0.04, 0.0, 0.0, 0.0);
const CR_KEY_LOWER_EXPONENT: f32 = 0.8;

// (K − K0, R − R0), limited; 0 without a key.
fn cr_key_offset() -> vec2<f32> {
    // Without Exposure: Camera Raw's lift at Exposure +1 rose by what the
    // display-level response already gives (20 cameras); adding Exposure
    // to the key doubled that.
    return cr_key_offset_at(0.0);
}

// `cr_key_offset` with `exposure` EV added to the limited key. Lowered
// Shadows reads the key after Exposure, as Camera Raw does (the same final
// brightness from the camera or the slider darkens alike, CRSER1): without
// it Shadows −50 at Exposure +2 darkened the shadows by 2 L*, Camera Raw
// by 11. Added before the limit, a frame already at it gained nothing:
// Shadows −100 at +2.7 EV darkened the midtones by 12 L*, after it 17
// (Camera Raw 22; notes: benchmark-results/tonepost1-2026-12-16).
fn cr_key_offset_at(exposure: f32) -> vec2<f32> {
    let key = adjustments.global.image_key;
    if (key <= 0.0) {
        return vec2<f32>(0.0);
    }
    let k = log2(key) + adjustments.global.baseline_exposure - log2(CAMERA_RAW_BLACK_NEUTRAL);
    let r = log2(key / max(adjustments.global.image_key_low, CR_RANGE_FLOOR));
    return vec2<f32>(
        clamp(k - CR_KEY0, -CR_KEY_RANGE, CR_KEY_RANGE) + exposure,
        clamp(r - CR_RANGE0, -CR_RANGE_LOW, CR_RANGE_RANGE));
}

// Position on the wide grid (log2(scene / black point) −1…7).
fn cr_wide_position(luma: f32) -> vec2<f32> {
    let black = camera_raw_black();
    var f = 16.0;
    if (black > 0.0) {
        let x_in = max(luma, 0.0) * exp2(adjustments.global.baseline_exposure);
        f = clamp((log2(max(x_in, 1e-12) / black) + 1.0) * 2.0, 0.0, 16.0);
    }
    let i = min(floor(f), 15.0);
    return vec2<f32>(i, f - i);
}

// 0: raising per key EV, 1: lowering per key EV, 4: raising per range EV;
// 5/6: raising correction at 50/100, 7/8: lowering correction at 50/100.
fn cr_wide(p: vec2<f32>, table: u32) -> f32 {
    let i = u32(p.x);
    if (table == 0u) {
        return mix(CR_SHADOWS_KEY_RAISE[i], CR_SHADOWS_KEY_RAISE[i + 1u], p.y);
    }
    if (table == 1u) {
        return mix(CR_SHADOWS_KEY_LOWER[i], CR_SHADOWS_KEY_LOWER[i + 1u], p.y);
    }
    if (table == 4u) {
        return mix(CR_SHADOWS_RANGE_RAISE[i], CR_SHADOWS_RANGE_RAISE[i + 1u], p.y);
    }
    if (table == 5u) {
        return mix(CR_SHADOWS_RAISE_FIX_50[i], CR_SHADOWS_RAISE_FIX_50[i + 1u], p.y);
    }
    if (table == 6u) {
        return mix(CR_SHADOWS_RAISE_FIX_100[i], CR_SHADOWS_RAISE_FIX_100[i + 1u], p.y);
    }
    if (table == 7u) {
        return mix(CR_SHADOWS_LOWER_FIX_50[i], CR_SHADOWS_LOWER_FIX_50[i + 1u], p.y);
    }
    return mix(CR_SHADOWS_LOWER_FIX_100[i], CR_SHADOWS_LOWER_FIX_100[i + 1u], p.y);
}

// Display-EV change linear between the ±50 and ±100 responses.
fn cr_two_point(half: f32, full: f32, amount: f32) -> f32 {
    let a = min(abs(amount), 1.0);
    if (a <= 0.5) {
        return half * a * 2.0;
    }
    return mix(half, full, (a - 0.5) * 2.0);
}

fn cr_whites_delta(amount: f32, g: vec2<f32>) -> f32 {
    let i = u32(g.x);
    if (amount > 0.0) {
        let raise = cr_two_point(
            mix(CR_WHITES_RAISE_50[i], CR_WHITES_RAISE_50[i + 1u], g.y),
            mix(CR_WHITES_RAISE_100[i], CR_WHITES_RAISE_100[i + 1u], g.y), amount);
        if (adjustments.global.tone_version > 7.5) {
            return raise * WHITES_V8_TABLE_SCALE;
        }
        return raise;
    }
    return cr_two_point(
        mix(CR_WHITES_LOWER_50[i], CR_WHITES_LOWER_50[i + 1u], g.y),
        mix(CR_WHITES_LOWER_100[i], CR_WHITES_LOWER_100[i + 1u], g.y), amount);
}

fn cr_contrast_delta(amount: f32, g: vec2<f32>) -> f32 {
    if (adjustments.global.tone_version > 14.5) {
        return cr_contrast_delta_v15(amount, g);
    }
    let i = u32(g.x);
    if (amount > 0.0) {
        return cr_two_point(
            mix(CR_CONTRAST_RAISE_50[i], CR_CONTRAST_RAISE_50[i + 1u], g.y),
            mix(CR_CONTRAST_RAISE_100[i], CR_CONTRAST_RAISE_100[i + 1u], g.y), amount);
    }
    return cr_two_point(
        mix(CR_CONTRAST_LOWER_50[i], CR_CONTRAST_LOWER_50[i + 1u], g.y),
        mix(CR_CONTRAST_LOWER_100[i], CR_CONTRAST_LOWER_100[i + 1u], g.y), amount);
}

// toneVersion 15's display-EV change for Contrast (lower pivot, tables above).
fn cr_contrast_delta_v15(amount: f32, g: vec2<f32>) -> f32 {
    let i = u32(g.x);
    if (amount > 0.0) {
        return cr_two_point(
            mix(CR_CONTRAST_V15_RAISE_50[i], CR_CONTRAST_V15_RAISE_50[i + 1u], g.y),
            mix(CR_CONTRAST_V15_RAISE_100[i], CR_CONTRAST_V15_RAISE_100[i + 1u], g.y), amount);
    }
    return cr_two_point(
        mix(CR_CONTRAST_V15_LOWER_50[i], CR_CONTRAST_V15_LOWER_50[i + 1u], g.y),
        mix(CR_CONTRAST_V15_LOWER_100[i], CR_CONTRAST_V15_LOWER_100[i + 1u], g.y), amount);
}

// Tone order. The Camera Raw-look sliders turn a display-EV change into a
// scene gain by dividing it by the slope of the display response; where
// that slope (or a lift table) changes fast, the gain changed faster than
// the level rose and a brighter tone came out darker. On a grey ramp (GPU
// test `camera_raw_tone_sliders_keep_tones_in_order`) this starts at fixed
// levels:
// - lowering, from the black ramp's toe top, where its slope
//   (∝ x / (x − black)) falls fastest (Blacks −50 fell 0.07 EV, Contrast
//   +100 likewise near black), and inside the toe from its bottom (Blacks
//   −100 reversed below black, which Contrast −100 then lifted into view);
// - lowering, from the highlight roll-off's knee, where the slope falls to
//   the 0.3 floor (Whites −100 fell 0.22 EV from scene −0.85 to −0.35 EV);
// - Shadows + and Blacks + together, from the toe tables' last segment,
//   where both lifts end at once (−1.28 EV per EV), and from the Shadows
//   table's peak at display −7 EV, where both lifts fall together.
// From each such level a floor keeps the result rising at least `rise` EV
// per EV from that level's own result. Where the response was in order the
// floor stays below it and the measured response is unchanged. The levels
// are fixed: a tone curve of another shape can reverse elsewhere (a
// straight log-log curve still does above the knee).
const CR_ORDER_RISE_TOE: f32 = 0.1;
// Lowered highlights keep a quarter of their scene gradient. Whites −100
// then changes display −0.3 / −0.2 / −0.1 EV by −0.42 / −0.47 / −0.50 EV
// (it was −0.48 / −0.70 / −0.69), continuing Lightroom's measured −0.38 /
// −0.44 at −1 / −0.5 EV (notes: reference/tone-controls.md).
const CR_ORDER_RISE_SHOULDER: f32 = 0.25;
// The toe tables' last segment starts at 2^4.5 × the black point.
const CR_TOE_LAST_SEGMENT: f32 = 22.627417;

// The gain that keeps `level` rising at least `rise` EV per EV from
// `anchor`'s result (`gain_anchor` there); 0 at and below the anchor.
fn cr_order_gain(level: f32, anchor: f32, gain_anchor: f32, rise: f32) -> f32 {
    if (anchor <= 0.0 || level <= anchor) {
        return 0.0;
    }
    return gain_anchor * pow(anchor / level, 1.0 - rise);
}

// Levels (inputs of `camera_raw_level_slope`) of the black ramp's toe
// bottom and top (0 without a black point) and of the roll-off knee (the
// same ramped level where a look has no roll-off).
fn cr_toe_bottom_level() -> f32 {
    let black = camera_raw_black();
    let radius = min(0.5 * black, 0.0625 * (1.0 - black));
    return max(black - radius, 0.0) / exp2(adjustments.global.baseline_exposure);
}

fn cr_toe_top_level() -> f32 {
    let black = camera_raw_black();
    if (black <= 0.0) {
        return 0.0;
    }
    let radius = min(0.5 * black, 0.0625 * (1.0 - black));
    return (black + radius) / exp2(adjustments.global.baseline_exposure);
}

fn cr_knee_level() -> f32 {
    return cr_knee_level_black(camera_raw_black());
}

fn cr_knee_level_black(black: f32) -> f32 {
    return (black + CR_ROLLOFF_KNEE * (1.0 - black)) / exp2(adjustments.global.baseline_exposure);
}

// Whites reads its tables by the black following Exposure 1:1
// (`camera_raw_black_one_to_one`).
fn cr_whites_gain_unordered(x: f32, amount: f32) -> f32 {
    let ls = camera_raw_level_slope_black(x, camera_raw_black_one_to_one());
    return cr_gain(cr_whites_delta(amount, cr_grid(ls.x)), ls.y);
}

// Display level of the Whites + tables' peak (grid 11): above it the raise
// falls faster than the level rises (+100: 1.331 → 0.562 EV over 0.5 EV),
// which dipped the tones from scene −1.28 to −1.03 EV by 0.002 EV, and by
// 0.011 EV once Highlights −100 and Contrast −100 spread them out.
const CR_WHITES_RAISE_PEAK_DISPLAY: f32 = -1.0;
// The floor above it rises 0.2 EV per EV: 0.1 left the five sliders at
// their extremes 0.011 EV out of order at Exposure +2, and the shoulder's
// 0.25 moves Lightroom's measured +100 response more (display −0.5 EV:
// +0.39 with 0.2, +0.40 with 0.25, +0.37 before; Lightroom +0.27).
const CR_ORDER_RISE_WHITES_RAISE: f32 = 0.2;

// Per channel, anchors included: evaluating the anchor and its gain once for
// all channels (PR #128) moved 0.2 % of the pixels of strong Whites exports by
// 1-7/65535 on Metal (notes: benchmark-results/metal-export-identity-2026-10-19).
// Display variants without Whites leave this code out (TONE_PREVIEW_FEATURE).
fn cr_whites_gain(x: f32, amount: f32) -> f32 {
    let gain = cr_whites_gain_unordered(x, amount);
    if (amount > 0.0) {
        let peak = cr_curve_level_black(CR_WHITES_RAISE_PEAK_DISPLAY, camera_raw_black_one_to_one());
        if (x <= peak) {
            return gain;
        }
        return max(gain, cr_order_gain(x, peak, cr_whites_gain_unordered(peak, amount), CR_ORDER_RISE_WHITES_RAISE));
    }
    let knee = cr_knee_level_black(camera_raw_black_one_to_one());
    if (amount >= 0.0 || knee <= 0.0 || x <= knee) {
        return gain;
    }
    return max(gain, cr_order_gain(x, knee, cr_whites_gain_unordered(knee, amount), CR_ORDER_RISE_SHOULDER));
}

// Tone version 8: raised Whites sets the white point. The tables above were
// measured on a Lightroom grey-ramp sweep, where its image-adaptive Whites
// lifts the midtones by about 1 EV at +100; applied before the highlight
// roll-off they lifted L* 40–70 by +15…+19 on photos (Camera Raw +11…+16,
// adaptive; Capture One +2…+9), squeezed the top into the roll-off (bright
// detail 0.85 of the neutral render's; Capture One 1.11) and never reached
// white (notes: benchmark-results/wh-whites-2026-11-03). Version 8 keeps
// 15 % of the tables' lift and stretches the display luminance above
// WHITES_V8_KNEE so that WHITES_V8_WHITE_POINT reaches white at +100
// (1 − amount² of the way there, so +50 clips about as little as both
// editors): near-white tones go to white as in both editors, while the
// share of the room to white that the stretch adds to a bright saturated
// colour's largest channel rolls off above WHITES_V8_CHROMA_KNEE, so such
// colours keep their gradation.
const WHITES_V8_TABLE_SCALE: f32 = 0.15;
const WHITES_V8_WHITE_POINT: f32 = 0.9;
const WHITES_V8_KNEE: f32 = 0.4;
const WHITES_V8_CHROMA_KNEE: f32 = 0.8;

// The chroma share's roll-off above WHITES_V8_CHROMA_KNEE, towards 1.
fn whites_v8_chroma_roll(share: f32) -> f32 {
    if (share <= WHITES_V8_CHROMA_KNEE) {
        return share;
    }
    let room = 1.0 - WHITES_V8_CHROMA_KNEE;
    return WHITES_V8_CHROMA_KNEE + room * (1.0 - exp(-(share - WHITES_V8_CHROMA_KNEE) / room));
}

// Version 8's white point on the tone-mapped (display linear) colour;
// `amount` is Whites / 100, above 0.
fn whites_v8_white_point(rgb: vec3<f32>, amount: f32) -> vec3<f32> {
    let white_point = 1.0 - amount * amount * (1.0 - WHITES_V8_WHITE_POINT);
    let y = get_luma(max(rgb, vec3<f32>(0.0)));
    if (y <= WHITES_V8_KNEE) {
        return rgb;
    }
    // Quadratic from the knee (slope 1 there) to white at the white point.
    let k = (1.0 - white_point) / ((white_point - WHITES_V8_KNEE) * (white_point - WHITES_V8_KNEE));
    let target_y = y + (y - WHITES_V8_KNEE) * (y - WHITES_V8_KNEE) * k;
    if (target_y >= 1.0) {
        return vec3<f32>(1.0);
    }
    let out = rgb * (target_y / y);
    // The largest channel's distance from the luminance, as a share of the
    // room up to white, before and after the stretch: only the share the
    // stretch adds rolls off (above the chroma knee, towards 1; the
    // saturation falls, the luminance stays), so a colour is unchanged
    // where nothing is stretched (Whites near 0, at the knee) and already
    // saturated bright colours do not jump when Whites leaves 0.
    let share_before = (max(rgb.r, max(rgb.g, rgb.b)) - y) / (1.0 - y);
    let share = (max(out.r, max(out.g, out.b)) - target_y) / (1.0 - target_y);
    if (share <= WHITES_V8_CHROMA_KNEE || share <= share_before) {
        return out;
    }
    let limited = share_before + whites_v8_chroma_roll(share) - whites_v8_chroma_roll(share_before);
    return vec3<f32>(target_y) + (out - vec3<f32>(target_y)) * (limited / share);
}

// Lowered Blacks, tone version 9 (RAW look): a black point on the
// tone-mapped (display) luminance instead of Lightroom's scene gain.
// The scene gain darkened by display level and kept the log contrast, so
// in L* the dark areas lost texture (detail 0.79 of the neutral render's at
// −100, as Camera Raw; Capture One 1.02) and it reached up to L* 30–40
// (−25.6 there; Capture One −6.6). Version 9 moves L* down by
// BLACKS_V9_SHIFT × amount below BLACKS_V9_FULL, fading out (smoothstep)
// up to BLACKS_V9_TOP, so texture in the darks keeps its L* contrast
// (slope 1; steeper in the fade) at about the same darkening of the broad
// dark areas, and tones above L* 30 stay; under an exponential toe
// BLACKS_V9_TOE × √amount wide the tones that would fall below black are
// compressed towards it rather than clipped, and black stays black; its
// width BLACKS_V9_TOE × √amount keeps −50 from pressing the deepest tones
// to black (crushed pixels +0.02 % at −50, +0.3 % at −100; Capture One
// 0.0 / 5.7 %, Camera Raw 4.5 / 19.9 %)
// (notes: benchmark-results/blk-blacks-2026-11-03).
const BLACKS_V9_SHIFT: f32 = 21.0;
const BLACKS_V9_FULL: f32 = 10.0;
const BLACKS_V9_TOP: f32 = 30.0;
const BLACKS_V9_TOE: f32 = 8.0;

// Whether lowered Blacks takes version 9's display black point (and not
// the scene gain) for a pixel whose Blacks is `bl` (renderer value).
fn blacks_v9_active(bl: f32, is_raw: u32) -> bool {
    return bl < 0.0 && adjustments.global.tone_version > 8.5 && base_look_is_camera_raw() && is_raw == 1u;
}

fn lstar_of_luma(y: f32) -> f32 {
    if (y > 0.008856) {
        return 116.0 * pow(y, 1.0 / 3.0) - 16.0;
    }
    return 903.3 * y;
}

fn luma_of_lstar(l: f32) -> f32 {
    if (l > 8.0) {
        let f = (l + 16.0) / 116.0;
        return f * f * f;
    }
    return max(l, 0.0) / 903.3;
}

// Version 9's black point on the tone-mapped (sRGB-encoded) colour, which
// it scales in linear light; `amount` is −Blacks / 100, above 0.
fn blacks_v9_black_point(rgb: vec3<f32>, amount: f32) -> vec3<f32> {
    let lin = decode_signed(rgb);
    let y = get_luma(max(lin, vec3<f32>(0.0)));
    if (amount <= 0.0 || y <= 0.0) {
        return rgb;
    }
    let l = lstar_of_luma(y);
    if (l >= BLACKS_V9_TOP) {
        return rgb;
    }
    let shift = BLACKS_V9_SHIFT * amount;
    let toe = BLACKS_V9_TOE * sqrt(amount);
    let u = clamp((BLACKS_V9_TOP - l) / (BLACKS_V9_TOP - BLACKS_V9_FULL), 0.0, 1.0);
    let v = l - shift * u * u * (3.0 - 2.0 * u);
    var out_l = v;
    if (v < toe) {
        // Slope 1 at the toe; the small rest the exponential leaves at the
        // lowest level (−shift) is taken off linearly, so black maps to black.
        let rest = toe * exp(-shift / toe - 1.0);
        out_l = toe * exp(v / toe - 1.0) - rest * (1.0 - (v + shift) / (toe + shift));
    }
    return encode_signed(lin * (luma_of_lstar(max(out_l, 0.0)) / y));
}

// Lowered Blacks, tone version 16 (RAW look): version 9's black point
// reaches into the midtones as Capture One's Black does. Version 9 changed
// only L* < 30, so at the same darkening of the darkest tenth L* 20–30
// stayed 5–9 L* lighter than both Capture One and Camera Raw, and its steep
// fade from L* 10 to 30 raised the shadows' fine detail to 1.2–1.3 × the
// neutral render's (theirs 0.8–0.9 ×). At −100 version 16 moves L* down by
// BLACKS_V16_SHIFT × w with w the square of a smoothstep falling from 1 at
// black to 0 at BLACKS_V16_TOP (L* 30 −5.6, 40 −3.0, 50 −1.2, 60 −0.3,
// tones from L* 80 unchanged), under version 9's exponential toe
// BLACKS_V16_TOE wide, and clips what ends below BLACKS_V16_CLIP_WIDTH by up
// to BLACKS_V16_CLIP to black (Capture One clips the deepest pixels; without
// it the darkest pixels at −100 stayed 1 point less often black than in
// Capture One at the same darkening). A lower setting takes the share
// 1 − (1 − amount)^BLACKS_V16_EASE of −100's change in L* (−50: 0.8, so −50
// darkens the darkest tenth as much as Capture One's −50; Blacks −1 moves no
// tone by more than 0.25 L*), which keeps every setting monotone and never
// lighter. Chosen on 24 of the slider atlas's 48 frames: at the same
// darkening of the darkest tenth the L* bands stay within 1 L* of Capture
// One's, the shadows' detail 0.1 above its, BLK's dark-area detail 1.05 of
// the neutral render's (version 9 1.14)
// (notes: benchmark-results/atf2-blacks-reach-2026-11-08).
const BLACKS_V16_SHIFT: f32 = 12.0;
const BLACKS_V16_TOP: f32 = 80.0;
const BLACKS_V16_TOE: f32 = 8.0;
const BLACKS_V16_CLIP: f32 = 0.2;
const BLACKS_V16_CLIP_WIDTH: f32 = 2.0;
const BLACKS_V16_EASE: f32 = 2.32;

// Version 16's black point at −100, on L* below BLACKS_V16_TOP.
fn blacks_v16_full(l: f32) -> f32 {
    let u = clamp((BLACKS_V16_TOP - l) / BLACKS_V16_TOP, 0.0, 1.0);
    let s = u * u * (3.0 - 2.0 * u);
    let v = l - BLACKS_V16_SHIFT * s * s;
    var out_l = v;
    if (v < BLACKS_V16_TOE) {
        // As version 9's toe: slope 1 at the toe, black maps to black.
        let rest = BLACKS_V16_TOE * exp(-BLACKS_V16_SHIFT / BLACKS_V16_TOE - 1.0);
        out_l = BLACKS_V16_TOE * exp(v / BLACKS_V16_TOE - 1.0)
            - rest * (1.0 - (v + BLACKS_V16_SHIFT) / (BLACKS_V16_TOE + BLACKS_V16_SHIFT));
    }
    return max(out_l - BLACKS_V16_CLIP * max(1.0 - out_l / BLACKS_V16_CLIP_WIDTH, 0.0), 0.0);
}

// Version 16's black point on the tone-mapped (sRGB-encoded) colour, which
// it scales in linear light; `amount` is −Blacks / 100, above 0.
fn blacks_v16_black_point(rgb: vec3<f32>, amount: f32) -> vec3<f32> {
    let lin = decode_signed(rgb);
    let y = get_luma(max(lin, vec3<f32>(0.0)));
    if (amount <= 0.0 || y <= 0.0) {
        return rgb;
    }
    let l = lstar_of_luma(y);
    if (l >= BLACKS_V16_TOP) {
        return rgb;
    }
    let share = 1.0 - pow(1.0 - amount, BLACKS_V16_EASE);
    let out_l = l - share * (l - blacks_v16_full(l));
    return encode_signed(lin * (luma_of_lstar(max(out_l, 0.0)) / y));
}

// Lowered Blacks, tone version 18 (RAW look): the slider moves at Capture
// One's pace and reaches its −100. Version 16's −100 darkened L* 10–30 by
// 9 / 7 L* where Capture One's Black −100 darkens them by 14 / 15. The
// renderer (image_processing.rs `blacks_amount_v18`) maps the slider to an
// amount of 0…2: up to 1 version 16's black point at that amount (its −50
// unchanged, its −100 at slider −72); beyond 1 the black point moves on
// from version 16's −100 curve to the same curve with BLACKS_V18_SHIFT,
// reached at −100, by the amount over 1 (both curves monotone and never
// lighter, so every mix is too). At −100 L* 20 / 30 / 40 / 50 move by
// −15.8 / −11.2 / −6.0 / −2.4 (version 16: −8.5 / −5.6 / −3.0 / −1.2);
// tones from L* 80 stay. Chosen on 24 of the
// slider atlas's 48 frames, the others held out: at the same slider value
// the darkest tenth and L* 10–30 within 1 L* of Capture One's −100 (L* 30–40
// 2 L* deeper, Camera Raw's 20 deeper), at the same darkening the tone
// bands within 0.9 L* of the references, the shadows' detail 0.19 above
// Capture One's (version 16 0.18) and no more crushed blacks than Capture
// One (notes: benchmark-results/blt-blacks-travel-2026-11-11).
const BLACKS_V18_SHIFT: f32 = 24.0;

// Version 16's −100 curve (`blacks_v16_full`) with the shift `shift`.
fn blacks_v18_curve(l: f32, shift: f32) -> f32 {
    let u = clamp((BLACKS_V16_TOP - l) / BLACKS_V16_TOP, 0.0, 1.0);
    let s = u * u * (3.0 - 2.0 * u);
    let v = l - shift * s * s;
    var out_l = v;
    if (v < BLACKS_V16_TOE) {
        let rest = BLACKS_V16_TOE * exp(-shift / BLACKS_V16_TOE - 1.0);
        out_l = BLACKS_V16_TOE * exp(v / BLACKS_V16_TOE - 1.0)
            - rest * (1.0 - (v + shift) / (BLACKS_V16_TOE + shift));
    }
    return max(out_l - BLACKS_V16_CLIP * max(1.0 - out_l / BLACKS_V16_CLIP_WIDTH, 0.0), 0.0);
}

// Version 18's black point on the tone-mapped (sRGB-encoded) colour;
// `amount` is the renderer's −Blacks / 100, 0…2.
fn blacks_v18_black_point(rgb: vec3<f32>, amount: f32) -> vec3<f32> {
    if (amount <= 1.0) {
        return blacks_v16_black_point(rgb, amount);
    }
    let lin = decode_signed(rgb);
    let y = get_luma(max(lin, vec3<f32>(0.0)));
    if (y <= 0.0) {
        return rgb;
    }
    let l = lstar_of_luma(y);
    if (l >= BLACKS_V16_TOP) {
        return rgb;
    }
    let out_l = mix(blacks_v18_curve(l, BLACKS_V16_SHIFT), blacks_v18_curve(l, BLACKS_V18_SHIFT), min(amount - 1.0, 1.0));
    return encode_signed(lin * (luma_of_lstar(max(out_l, 0.0)) / y));
}

// Tone version 29 (RAW look): raised Whites and lowered Blacks act per sRGB
// channel in L* on the tone-mapped colour, Whites first, then Blacks on the
// whitened value, through four shift tables the renderer builds per photo
// (engine whites_blacks.rs: from the mean L* of the brightest 2 % and the
// darkest 0.1 % of the photo with both at 0, Exposure and Shadows). Whites
// +50's shift scales by WB_WHITE50_SCALE · (1 − WB_FEEDBACK ·
// tanh(change / WB_FEEDBACK_WIDTH)), `change` the channel's L* minus its L*
// in the photo's default rendering (`whites_blacks_default`): a channel
// the other sliders already brightened gets less of Whites' lift, a
// darkened one more. They replace version 8's white point, version 18's
// black point and the scene stage's raised Whites; lowered Whites and
// raised Blacks keep their responses (notes:
// benchmark-results/whites1cn3-2026-12-19, model J1).
const WB_WHITE50_SCALE: f32 = 0.8;
const WB_FEEDBACK: f32 = 0.65;
const WB_FEEDBACK_WIDTH: f32 = 12.0;
// The travel 0 → ±50, t · (1 − k + k · t) with t = slider / 50.
const WB_WHITES_K: f32 = 0.79378326;
const WB_BLACKS_K: f32 = 0.30210208;
// Whites' push to white (engine whites_blacks.rs `TOP_*`, `top_share`): a
// channel at L* x moves the share min(1, (w / 100)^WB_TOP_POWER ·
// (WB_TOP_BASE · ramp(x) + WB_TOP_PER_TEN · (100 − H) / 10 ·
// ramp(min(x, H + TOP_REACH)))) of its way to L* 100; the ramp rises,
// so the last factor is min(ramp(x), ramp(H + TOP_REACH)), which the
// renderer passes in `whites_blacks.w`.
const WB_TOP_RATE: f32 = 0.071;
const WB_TOP_POWER: f32 = 1.6058;
const WB_TOP_BASE: f32 = 1.4741;
const WB_TOP_PER_TEN: f32 = 2.0573;

// exp(−WB_TOP_RATE · (100 − x)) shifted and scaled to run from 0 at L* 0 to
// 1 at L* 100 (engine `top_ramp`).
fn whites_blacks_top_ramp(x: f32) -> f32 {
    let floor = exp(-WB_TOP_RATE * 100.0);
    return clamp((exp(-WB_TOP_RATE * (100.0 - clamp(x, 0.0, 100.0))) - floor) / (1.0 - floor), 0.0, 1.0);
}
// A phone DNG's Camera Raw defaults (engine baseline_exposure.rs
// `PHONE_WHITES`, `PHONE_BLACKS`), from tone version 29 added here to the
// earlier versions' Whites and Blacks (`phone_defaults`).
const PHONE_WHITES: f32 = 8.0 / 30.0;
const PHONE_BLACKS: f32 = -5.0 / 40.0;

fn whites_blacks_v29_on(is_raw: u32) -> bool {
    return WHITES_BLACKS_V29 && is_raw == 1u && base_look_is_camera_raw() && adjustments.global.tone_version > 28.5;
}

// The Whites slider value (0…100) of the renderer's Whites `wh`: the
// inverse of engine `whites_amount_v17` (a monotone cubic Hermite through
// (0, 0), (50, 74), (100, 100)), which the model must not shape a second
// time.
fn whites_slider_v29(wh: f32) -> f32 {
    let y = clamp(wh * 0.3, 0.0, 1.0) * 100.0;
    if (y <= 0.0) {
        return 0.0;
    }
    if (y >= 100.0) {
        return 100.0;
    }
    let lo_seg = y <= 74.0;
    let y0 = select(74.0, 0.0, lo_seg);
    let y1 = select(100.0, 74.0, lo_seg);
    let m0 = select(0.77, 1.96, lo_seg) * 50.0;
    let m1 = select(0.26, 0.77, lo_seg) * 50.0;
    var t = clamp((y - y0) / (y1 - y0), 0.0, 1.0);
    for (var i = 0u; i < 6u; i = i + 1u) {
        let t2 = t * t;
        let t3 = t2 * t;
        let f = (2.0 * t3 - 3.0 * t2 + 1.0) * y0
            + (t3 - 2.0 * t2 + t) * m0
            + (-2.0 * t3 + 3.0 * t2) * y1
            + (t3 - t2) * m1;
        let df = (6.0 * t2 - 6.0 * t) * (y0 - y1)
            + (3.0 * t2 - 4.0 * t + 1.0) * m0
            + (3.0 * t2 - 2.0 * t) * m1;
        t = clamp(t - (f - y) / max(df, 1e-4), 0.0, 1.0);
    }
    return select(50.0 + 50.0 * t, 50.0 * t, lo_seg);
}

// The Blacks slider's magnitude (0…100) of the renderer's lowered Blacks
// `bl`: the inverse of engine `blacks_amount_v18`.
fn blacks_slider_v29(bl: f32) -> f32 {
    let a = clamp(-bl * 0.4, 0.0, 2.0);
    if (a <= 0.5) {
        return 100.0 * a;
    }
    let half = 1.0 - pow(0.5, BLACKS_V16_EASE);
    let pace = BLACKS_V16_EASE * pow(0.5, BLACKS_V16_EASE - 1.0);
    let whole = 0.5 + (1.0 - half) / pace;
    if (a <= 1.0) {
        let share = 1.0 - pow(1.0 - a, BLACKS_V16_EASE);
        return 100.0 * clamp(0.5 + (share - half) / pace, 0.0, 1.0);
    }
    return 100.0 * clamp(whole + (a - 1.0) * (1.0 - whole), 0.0, 1.0);
}

// The shift tables at L* `l`, linearly between their 0.1 L* steps.
fn whites_blacks_shifts(l: f32) -> vec4<f32> {
    let p = clamp(l, 0.0, 100.0) * 10.0;
    let i = min(u32(p), 999u);
    return mix(adjustments.whites_blacks_table[i], adjustments.whites_blacks_table[i + 1u], p - f32(i));
}

// A slider's shift from its ±50 (`d50`) and ±100 (`d100`) functions: up to
// 50 a share t · (1 − k + k · t) of the first, then linearly to the second,
// at least the first.
fn whites_blacks_travel(amount: f32, k: f32, d50: f32, d100: f32) -> f32 {
    if (amount <= 50.0) {
        let t = amount / 50.0;
        return d50 * t * (1.0 - k + k * t);
    }
    return mix(d50, max(d100, d50), min((amount - 50.0) / 50.0, 1.0));
}

// One channel's L* `x`; `change` its L* minus the default rendering's;
// `whites` and `blacks` the sliders' magnitudes (0…100).
fn whites_blacks_channel(x: f32, change: f32, whites: f32, blacks: f32) -> f32 {
    var l = x;
    if (whites > 0.0) {
        let shifts = whites_blacks_shifts(x);
        // tanh's argument stays within ±100 / 12 (relaxed math).
        let feedback = WB_WHITE50_SCALE * (1.0 - WB_FEEDBACK * tanh(clamp(change, -100.0, 100.0) / WB_FEEDBACK_WIDTH));
        l += whites_blacks_travel(whites, WB_WHITES_K, shifts.x * feedback, shifts.y);
        // Whites' push to white (WHITES1E, engine `top_share`).
        let l_top = clamp(l, 0.0, 100.0);
        let h = adjustments.whites_blacks.y;
        let extra = WB_TOP_PER_TEN * max(100.0 - h, 0.0) / 10.0;
        let ramp = whites_blacks_top_ramp(x);
        let share = pow(clamp(whites / 100.0, 0.0, 1.0), WB_TOP_POWER)
            * (WB_TOP_BASE * ramp + extra * min(ramp, adjustments.whites_blacks.w));
        l = l_top + (100.0 - l_top) * min(share, 1.0);
    }
    if (blacks > 0.0) {
        let shifts = whites_blacks_shifts(l);
        l -= whites_blacks_travel(blacks, WB_BLACKS_K, shifts.z, shifts.w);
    }
    return clamp(l, 0.0, 100.0);
}

// Version 8's white point and version 9's (16's, 18's) black point on the
// tone-mapped colour of the RAW look; `t_whites` / `t_blacks` the
// renderer's values (from tone version 29 only lowered Whites, raised
// Blacks and a phone DNG's defaults reach them).
fn display_whites_blacks(color: vec3<f32>, t_whites: f32, t_blacks: f32, is_raw: u32) -> vec3<f32> {
    var c = color;
    if (ENABLE_TONE && t_whites > 0.0 && adjustments.global.tone_version > 7.5 && base_look_is_camera_raw()) {
        // Renderer value is slider / 30.
        c = whites_v8_white_point(c, clamp(t_whites * 0.3, 0.0, 1.0));
    }
    if (ENABLE_TONE && blacks_v9_active(t_blacks, is_raw)) {
        // Renderer value is slider / 40.
        if (BLACKS_V16 && adjustments.global.tone_version > 17.5) {
            c = blacks_v18_black_point(c, clamp(-t_blacks * 0.4, 0.0, 2.0));
        } else if (BLACKS_V16 && adjustments.global.tone_version > 15.5) {
            c = blacks_v16_black_point(c, clamp(-t_blacks * 0.4, 0.0, 1.0));
        } else {
            c = blacks_v9_black_point(c, clamp(-t_blacks * 0.4, 0.0, 1.0));
        }
    }
    return c;
}

// The probe the anchors H and T are measured with (engine
// `WHITES_BLACKS_PROBE`): the tone-mapped colour's luminance (channels
// clipped to the sRGB cube, Rec. 709 weights) as exact f32 bits, the low
// and high 16 bits in red and green.
fn whites_blacks_probe_pixel(display: vec3<f32>) -> vec4<f32> {
    let lin = srgb_to_linear(clamp(display, vec3<f32>(0.0), vec3<f32>(1.0)));
    let y = clamp(dot(lin, vec3<f32>(0.2126729, 0.7151522, 0.0721750)), 0.0, 1.0);
    let bits = bitcast<u32>(y);
    return vec4<f32>(f32(bits & 0xffffu) / 65535.0, f32(bits >> 16u) / 65535.0, 0.0, 1.0);
}

// The photo's default rendering at a pixel (tone version 29's change
// reference): its colour before Clarity (`pre_clarity`, after noise
// reduction, sharpening and Structure) with the camera profile, white
// balance and calibration, but without Exposure, Clarity, Dehaze, the tone
// sliders and Highlights, tone-mapped at Exposure 0. A phone DNG's
// defaults belong to it.
fn whites_blacks_default(pre_clarity: vec3<f32>, t_temperature: f32, t_tint: f32, is_raw: u32) -> vec3<f32> {
    var c = pre_clarity;
    if (adjustments.global.camera_profile.w != 0u && is_raw != 0u) {
        c = apply_camera_profile(c);
    }
    let temperature_coupled = (adjustments.global.temperature_version & 0xffu) >= 2u;
    let tint_travel = ((adjustments.global.temperature_version >> 8u) & 0xffu) >= 2u;
    if (temperature_coupled || tint_travel) {
        c = apply_white_balance_v2(c, t_temperature, t_tint, temperature_coupled, tint_travel);
    } else {
        c = apply_white_balance(c, t_temperature, t_tint);
    }
    c = apply_color_calibration(c, adjustments.global.color_calibration);
    if (adjustments.global.calibration_active.x != 0u) {
        c = apply_camera_raw_calibration(c);
    }
    var toned = camera_raw_tonemap_at(c * exp2(adjustments.global.baseline_exposure), camera_raw_black_at(0.0), 0.0);
    if (adjustments.global.phone_defaults != 0u) {
        toned = display_whites_blacks(toned, PHONE_WHITES, PHONE_BLACKS, is_raw);
    }
    return look_finish(toned, is_raw, 0.0, 0.0, 0.0);
}

// The look's display colour up to the colour controls, as `main` finishes
// it after the tone map (and tone version 29's references with it):
// renderVersion 22's base colour table of the neutral RAW look (engine
// base_colour.rs), the highlight shoulder (the look can push a single
// channel back above white: roll off its last part before the output clips
// it), the base curve choice and version 6's Clarity/Dehaze (RAW only).
fn look_finish(display: vec3<f32>, is_raw: u32, shoulder_amount: f32, t_clarity: f32, t_dehaze: f32) -> vec3<f32> {
    var c = display;
    if (BASE_COLOUR && base_colour_active(is_raw)) {
        c = apply_base_colour(c);
    }
    if (HIGHLIGHTS_V14 && shoulder_amount > 0.0) {
        c = highlight_shoulder(c, 0.93, 0.07, shoulder_amount);
    }
    if (is_raw == 1u && adjustments.global.tonemapper_mode >= 2u) {
        c = apply_base_curve(c, u32(adjustments.global.base_curve + 0.5));
        if (clarity_dehaze_v6_active(t_clarity * 125.0, t_dehaze * 750.0, is_raw)) {
            c = apply_clarity_dehaze_v6(c, t_clarity * 125.0, t_dehaze * 750.0);
        }
    }
    return c;
}

// `whites_blacks_default`'s channels' L* in tenths, so the display
// variants' tone split carries them exactly (`split_alpha`). A tenth moves
// Whites' lift by at most 0.05 · 0.043 of its shift.
fn whites_blacks_default_lstar(pre_clarity: vec3<f32>, t_temperature: f32, t_tint: f32, is_raw: u32) -> vec3<f32> {
    let l = whites_blacks_lstar(whites_blacks_default(pre_clarity, t_temperature, t_tint, is_raw));
    return round(l * 10.0) * 0.1;
}

// The alpha of the display variants' tone split tiles
// (display_variant_ir.rs `with_tone_split`): the sharpening view's mask in
// that view, else `wb_default_l` as three 10-bit tenths of L*. Bit 30 set
// and the top field at most 1000 keep the exponent below 255: the value is
// a finite normal float, stored and read back unchanged.
fn split_alpha(mask: f32, default_l: vec3<f32>) -> f32 {
    if (SHARPEN_VIEW && adjustments.global.show_clipping == SHARPEN_VIEW_MASK) {
        return mask;
    }
    let q = vec3<u32>(clamp(round(default_l * 10.0), vec3<f32>(0.0), vec3<f32>(1000.0)));
    return bitcast<f32>(q.x | (q.y << 10u) | (q.z << 20u) | (1u << 30u));
}

fn split_mask(alpha: f32) -> f32 {
    if (SHARPEN_VIEW && adjustments.global.show_clipping == SHARPEN_VIEW_MASK) {
        return alpha;
    }
    return 1.0;
}

// In the mask view the photo is replaced and its default L* is not kept.
fn split_default_l(alpha: f32) -> vec3<f32> {
    if (SHARPEN_VIEW && adjustments.global.show_clipping == SHARPEN_VIEW_MASK) {
        return vec3<f32>(0.0);
    }
    let q = bitcast<u32>(alpha);
    return vec3<f32>(vec3<u32>(q & 1023u, (q >> 10u) & 1023u, (q >> 20u) & 1023u)) * 0.1;
}

// The channels' L* of a display colour clipped to the sRGB cube.
fn whites_blacks_lstar(display: vec3<f32>) -> vec3<f32> {
    let lin = srgb_to_linear(clamp(display, vec3<f32>(0.0), vec3<f32>(1.0)));
    return vec3<f32>(lstar_of_luma(lin.r), lstar_of_luma(lin.g), lstar_of_luma(lin.b));
}

// Tone version 29's Whites and Blacks on the tone-mapped (sRGB-encoded)
// colour `rgb`; `change` per channel as `whites_blacks_channel` takes it,
// `sliders` the raised Whites' and lowered Blacks' slider magnitudes
// (`whites_slider_v29`, `blacks_slider_v29`, taken once per pixel).
fn whites_blacks_v29(rgb: vec3<f32>, change: vec3<f32>, sliders: vec2<f32>) -> vec3<f32> {
    if (adjustments.whites_blacks.x < 0.5) {
        return rgb;
    }
    let whites = sliders.x;
    let blacks = sliders.y;
    let clipped = clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0));
    let l = whites_blacks_lstar(clipped);
    let out_l = vec3<f32>(
        whites_blacks_channel(l.r, change.r, whites, blacks),
        whites_blacks_channel(l.g, change.g, whites, blacks),
        whites_blacks_channel(l.b, change.b, whites, blacks),
    );
    let mapped = linear_to_srgb(vec3<f32>(luma_of_lstar(out_l.r), luma_of_lstar(out_l.g), luma_of_lstar(out_l.b)));
    return carry_beyond_srgb(rgb, clipped, mapped);
}

// Tone version 30: lowered Highlights and raised Shadows on the RAW look,
// model H7 (engine highlights_shadows.rs; notes:
// benchmark-results/hlsh7-2026-12-21). A correction q of the finished
// colour's L* (a*, b* kept) from Z (the photo's default L* at Exposure 0,
// `hlsh_v30_z`), X (its default L* at the edit's Exposure, `hlsh_v30_x`)
// and U (the edit's L* as tone version 29 finishes it): per component
// (Highlights −100, Shadows +100, both) and Exposure anchor (−2 … +2 EV)
// F(Z) + c · (U − Z) / 20 + c' · (X − U) / 20, F linear between L* 0, 20,
// …, 100. `HLSH_TABLES` holds the eight coefficients per component and
// anchor, their strengths folded in (engine `TABLES` × `STRENGTH`).
const HLSH_TABLES = array<f32, 120>(
    -0.44022718, -1.2541361, -2.095086, -2.4379852, -3.8051517, -2.9259324, -0.61193764, 1.1252155,
    -0.144142, -2.4313333, -3.5665994, -4.7129555, -4.7657633, -2.5148885, -2.8890266, -2.4306602,
    -0.2828442, -0.54817224, -1.2458444, -0.85827893, -0.3498987, 0.45491934, -0.19878238, 0.19878238,
    0.8144812, 0.44692826, 2.0092955, 3.077989, 1.3641675, 3.5751827, -2.795118, 4.508767,
    1.416841, 0.91676664, 2.2056131, 0.5970941, 1.432659, 6.4711294, -1.1455778, 5.990334,
    0.52038157, 0.1780552, -0.3020418, -0.6877405, -1.2656077, 0.16990773, -0.2888895, 0.90924495,
    1.4437587, -0.8227851, -1.163911, -0.82359976, 1.0387095, 0.10760162, 0.330201, -3.2905746,
    -0.014275611, 0.8538031, -0.7912824, 0.887004, 1.1249455, 0.5028207, -1.2337657, 1.2337657,
    -3.6808016, -0.56006074, 0.52905035, 1.5219312, 0.7888576, 0.109677166, -0.19876774, -2.7641878,
    2.179235, 4.0377016, 3.7244914, 3.0022476, 1.9119765, 0.9215185, -1.4543482, -1.0342492,
    -2.6564379, -0.79012185, -1.3222082, -1.7296426, -1.5524157, -2.2474399, -0.25755474, 0.19903576,
    -0.7547268, -1.676121, -2.6281617, -2.5531225, -2.2437317, -1.7399775, -0.79745543, -1.2537098,
    -1.4795061, -0.6897979, -0.779977, -0.18020374, 0.3131441, 0.5490776, -0.61926156, 0.61926156,
    3.318214, 1.1990378, -1.147192, -0.24224547, 0.8038152, 5.4816566, 2.309508, 7.244424,
    9.145673, 7.5141745, 5.5887837, 5.037852, 6.206834, 6.067569, -2.570852, 3.5573509
);
// CIE Y of linear sRGB (the photo gate's L*, engine `to_lab`).
const HLSH_Y = vec3<f32>(0.2126729, 0.7151522, 0.0721750);

fn hlsh_v30_on(is_raw: u32) -> bool {
    return HLSH_V30 && is_raw == 1u && base_look_is_camera_raw() && adjustments.global.tone_version > 29.5;
}

// Lowered Highlights' share h (0…1) of the renderer's Highlights.
fn hlsh_v30_highlights(t_highlights: f32) -> f32 {
    return clamp(-t_highlights / HL_K100, 0.0, 1.0);
}

const HLSH_SHADOWS_AMOUNT = array<f32, 5>(0.0, 35.4, 61.0, 83.0, 100.0);
const HLSH_SHADOWS_PACE = array<f32, 5>(1.61, 1.19, 0.95, 0.77, 0.58);

// Raised Shadows' slider share s (0…1) of the renderer's Shadows: the
// inverse of engine `shadows_amount_v21` (a monotone cubic Hermite through
// (0, 0), (25, 35.4), (50, 61), (75, 83), (100, 100)).
fn hlsh_v30_shadows(t_shadows: f32) -> f32 {
    let y = clamp(t_shadows * 120.0, 0.0, 100.0);
    if (y <= 0.0) {
        return 0.0;
    }
    if (y >= 100.0) {
        return 1.0;
    }
    var seg = 3u;
    if (y < 35.4) {
        seg = 0u;
    } else if (y < 61.0) {
        seg = 1u;
    } else if (y < 83.0) {
        seg = 2u;
    }
    let y0 = HLSH_SHADOWS_AMOUNT[seg];
    let y1 = HLSH_SHADOWS_AMOUNT[seg + 1u];
    let m0 = HLSH_SHADOWS_PACE[seg] * 25.0;
    let m1 = HLSH_SHADOWS_PACE[seg + 1u] * 25.0;
    var t = clamp((y - y0) / (y1 - y0), 0.0, 1.0);
    for (var i = 0u; i < 6u; i = i + 1u) {
        let t2 = t * t;
        let t3 = t2 * t;
        let f = (2.0 * t3 - 3.0 * t2 + 1.0) * y0
            + (t3 - 2.0 * t2 + t) * m0
            + (-2.0 * t3 + 3.0 * t2) * y1
            + (t3 - t2) * m1;
        let df = (6.0 * t2 - 6.0 * t) * (y0 - y1)
            + (3.0 * t2 - 4.0 * t + 1.0) * m0
            + (3.0 * t2 - 2.0 * t) * m1;
        t = clamp(t - (f - y) / max(df, 1e-4), 0.0, 1.0);
    }
    return (f32(seg) + t) * 0.25;
}

// L* of a display colour clipped to the sRGB cube.
fn hlsh_v30_lstar(display: vec3<f32>) -> f32 {
    return lstar_of_luma(dot(srgb_to_linear(clamp(display, vec3<f32>(0.0), vec3<f32>(1.0))), HLSH_Y));
}

// Z: the L* of the photo's default rendering from its channels' L*
// (`wb_default_l`, `whites_blacks_default_lstar`).
fn hlsh_v30_z(default_l: vec3<f32>) -> f32 {
    let lin = vec3<f32>(luma_of_lstar(default_l.r), luma_of_lstar(default_l.g), luma_of_lstar(default_l.b));
    return lstar_of_luma(dot(lin, HLSH_Y));
}

// The display colour of the photo's default rendering at the edit's
// Exposure, from `pre_tone`, the colour entering the tone stage (Exposure
// applied), as `main` finishes it with the tone sliders at 0. Its L* is X.
fn hlsh_v30_default_display(pre_tone: vec3<f32>, is_raw: u32) -> vec3<f32> {
    var c = apply_color_calibration(pre_tone, adjustments.global.color_calibration);
    if (adjustments.global.calibration_active.x != 0u) {
        c = apply_camera_raw_calibration(c);
    }
    var toned = camera_raw_tonemap(c * exp2(adjustments.global.baseline_exposure));
    if (adjustments.global.phone_defaults != 0u) {
        toned = display_whites_blacks(toned, PHONE_WHITES, PHONE_BLACKS, is_raw);
    }
    return look_finish(toned, is_raw, 0.0, 0.0, 0.0);
}

// The colour entering the tone stage of the pixel's neighbourhood: the
// tonal blur (the input, σ 1.75 × short side / 1080 px) with the camera
// profile, Exposure and white balance the pixel gets.
fn hlsh_v30_neighbourhood(blurred: vec3<f32>, t_exposure: f32, t_temperature: f32, t_tint: f32, is_raw: u32) -> vec3<f32> {
    var c = blurred;
    if (adjustments.global.camera_profile.w != 0u && is_raw != 0u) {
        c = apply_camera_profile(c);
    }
    c = apply_linear_exposure(c, t_exposure);
    let temperature_coupled = (adjustments.global.temperature_version & 0xffu) >= 2u;
    let tint_travel = ((adjustments.global.temperature_version >> 8u) & 0xffu) >= 2u;
    if (temperature_coupled || tint_travel) {
        return apply_white_balance_v2(c, t_temperature, t_tint, temperature_coupled, tint_travel);
    }
    return apply_white_balance(c, t_temperature, t_tint);
}

// sRGB of the correction's channel bound 0.98 (linear).
const HLSH_TOP: f32 = 0.991070;
// The level a reduced copy's channel must stay below: just under the photo
// gate's clip level 0.996 (sRGB).
const HLSH_CLIP: f32 = 0.995;

// The linear channel bound of a brightening correction (HLSH7) from the
// pixel's default display colour `own` and its neighbourhood's `near` at
// the edit's Exposure. A photo reduced to a smaller size averages each
// pixel with its neighbours; where those are clipped, a pixel raised to the
// bound tips the average over the clip level although no full-size pixel
// newly clips. Taking the neighbourhood as clipped pixels (share f) and
// pixels like this one, f = (near − own) / (1 − own) per channel, the
// average stays below `HLSH_CLIP` if the pixel stays below
// (HLSH_CLIP − f) / (1 − f); with a neighbourhood no brighter than the pixel
// the bound is 0.98. The neighbourhood scales with the photo, so the full
// size and smaller renders agree.
fn hlsh_v30_bound(own: vec3<f32>, near: vec3<f32>) -> vec3<f32> {
    let v = clamp(own, vec3<f32>(0.0), vec3<f32>(1.0));
    let m = clamp(near, vec3<f32>(0.0), vec3<f32>(1.0));
    let f = clamp((m - v) / max(vec3<f32>(1.0) - v, vec3<f32>(1e-4)), vec3<f32>(0.0), vec3<f32>(1.0));
    let b = clamp((vec3<f32>(HLSH_CLIP) - f) / max(vec3<f32>(1.0) - f, vec3<f32>(1e-4)), vec3<f32>(0.0), vec3<f32>(HLSH_TOP));
    return select(srgb_to_linear(b), vec3<f32>(0.98), b >= vec3<f32>(HLSH_TOP));
}

// The correction (L*) before its limits (engine `coefficients` and
// `raw_q`): h and s the lowered Highlights' and raised Shadows' shares,
// `ev` the Exposure, `fade` raised Dehaze's fade.
fn hlsh_v30_q(z: f32, u: f32, x: f32, h: f32, s: f32, ev: f32, fade: f32) -> f32 {
    let p = clamp(z, 0.0, 100.0) * 0.05;
    var f = array<f32, 8>(0.0, 0.0, 0.0, 0.0, 0.0, 0.0, (u - z) * 0.05, (x - u) * 0.05);
    for (var j = 0u; j < 6u; j = j + 1u) {
        f[j] = clamp(1.0 - abs(p - f32(j)), 0.0, 1.0);
    }
    let weights = vec3<f32>(h * (1.0 - s), s * (1.0 - h), h * s) * fade;
    let e = clamp(ev, -2.0, 2.0) + 2.0;
    let a0 = min(u32(floor(e)), 3u);
    let t = e - f32(a0);
    var q = 0.0;
    for (var k = 0u; k < 3u; k = k + 1u) {
        for (var a = 0u; a < 2u; a = a + 1u) {
            let w = weights[k] * select(1.0 - t, t, a == 1u);
            if (w == 0.0) {
                continue;
            }
            let base = (k * 5u + a0 + a) * 8u;
            var dot8 = 0.0;
            for (var j = 0u; j < 8u; j = j + 1u) {
                dot8 += HLSH_TABLES[base + j] * f[j];
            }
            q += w * dot8;
        }
    }
    return q;
}

// The built-in limits (engine `limit_q`).
fn hlsh_v30_limit(q: f32, u: f32) -> f32 {
    var r = q;
    if (q > 0.0) {
        let room = max(100.0 - u, 1e-4);
        r = q / sqrt(1.0 + (q / room) * (q / room));
    }
    let lo = -0.55 * u * smoothstep(1.0, 3.0, u);
    let hi = min(0.9 * (100.0 - u), 0.55 * u + 100.0);
    return min(max(r, lo), max(hi, 0.0));
}

// CIELAB (D65) of a linear sRGB colour (engine `to_lab`).
fn hlsh_v30_lab(lin: vec3<f32>) -> vec3<f32> {
    let xyz = vec3<f32>(
        dot(lin, vec3<f32>(0.4124564, 0.3575761, 0.1804375)) / 0.95047,
        dot(lin, HLSH_Y),
        dot(lin, vec3<f32>(0.0193339, 0.1191920, 0.9503041)) / 1.08883);
    let f = select(7.787 * xyz + vec3<f32>(16.0 / 116.0), pow(max(xyz, vec3<f32>(0.0)), vec3<f32>(1.0 / 3.0)), xyz > vec3<f32>(0.008856));
    return vec3<f32>(116.0 * f.y - 16.0, 500.0 * (f.x - f.y), 200.0 * (f.y - f.z));
}

// Linear sRGB (unclipped) of a CIELAB colour (engine `lab_to_lin`).
fn hlsh_v30_lin(lab: vec3<f32>) -> vec3<f32> {
    let fy = (lab.x + 16.0) / 116.0;
    let f = vec3<f32>(fy + lab.y / 500.0, fy, fy - lab.z / 200.0);
    let cube = select((f - vec3<f32>(16.0 / 116.0)) / 7.787, f * f * f, f > vec3<f32>(6.0 / 29.0));
    let xyz = cube * vec3<f32>(0.95047, 1.0, 1.08883);
    return vec3<f32>(
        dot(xyz, vec3<f32>(3.2404542, -1.5371385, -0.4985314)),
        dot(xyz, vec3<f32>(-0.9692660, 1.8760108, 0.0415560)),
        dot(xyz, vec3<f32>(0.0556434, -0.2040259, 1.0572252)));
}

// The pixel's correction with its guard step (`main` sets it; 0
// elsewhere), for the looks that read the scene colour too.
var<private> hlsh_q: f32 = 0.0;
// The pixel's linear channel bound (`hlsh_v30_bound`; `main` sets it).
var<private> hlsh_hi: vec3<f32> = vec3<f32>(0.98);

// How much of a brightening correction (L*) the neighbourhood's channel
// bound may take away (`hlsh_v30_apply`): chosen on the artefact gate's
// charts, where 0.25 L* drew rims just over the limit (1.005) beside
// clipped LED walls at +2 EV and 0.15 none, while near white, where one L*
// spans few codes, it still keeps a reduced copy below the photo gate's
// clipping allowance (`hlsh_v30_keep_clipping_of_a_reduced_copy`).
const HLSH_NEAR_GIVE: f32 = 0.15;

// The largest share (1, or halved towards 0 ten times) of the move by `q`
// that keeps every linear channel of `lab` within [lo, hi].
fn hlsh_v30_share(lab: vec3<f32>, q: f32, lo: vec3<f32>, hi: vec3<f32>) -> f32 {
    let moved = hlsh_v30_lin(lab + vec3<f32>(q, 0.0, 0.0));
    if (all(moved >= lo) && all(moved <= hi)) {
        return 1.0;
    }
    var lo_t = 0.0;
    var hi_t = 1.0;
    for (var i = 0u; i < 10u; i = i + 1u) {
        let mid = (lo_t + hi_t) * 0.5;
        let n = hlsh_v30_lin(lab + vec3<f32>(mid * q, 0.0, 0.0));
        if (any(n < lo) || any(n > hi)) {
            hi_t = mid;
        } else {
            lo_t = mid;
        }
    }
    return lo_t;
}

// The display colour `rgb` with its L* moved by `hlsh_q` (limited by
// `hlsh_v30_limit`), a* and b* kept, every linear channel within
// [min(c, 0.0004), max(c, 0.98)] of its value c: where the whole
// correction would leave that range it is halved towards 0 ten times to the
// largest share that stays (engine `apply`). Beside brighter neighbours a
// brightening correction keeps its channels below the lower bound `hlsh_hi`
// (`hlsh_v30_bound`) as far as that takes away at most `HLSH_NEAR_GIVE`
// L*. Channels beyond the sRGB cube are carried over (`carry_beyond_srgb`).
fn hlsh_v30_apply(rgb: vec3<f32>) -> vec3<f32> {
    if (!HLSH_V30 || hlsh_q == 0.0) {
        return rgb;
    }
    let clipped = clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0));
    let lin = srgb_to_linear(clipped);
    let lab = hlsh_v30_lab(lin);
    let q = hlsh_v30_limit(hlsh_q, lab.x);
    if (abs(q) <= 1e-4) {
        return rgb;
    }
    let lo = min(lin, vec3<f32>(0.0004)) - vec3<f32>(1e-6);
    var t = hlsh_v30_share(lab, q, lo, max(lin, vec3<f32>(0.98)) + vec3<f32>(1e-6));
    if (q > 0.0 && any(hlsh_hi < vec3<f32>(0.98))) {
        let near = hlsh_v30_share(lab, q, lo, max(lin, hlsh_hi) + vec3<f32>(1e-6));
        t = max(near, t - HLSH_NEAR_GIVE / q);
    }
    if (t <= 0.0) {
        return rgb;
    }
    let moved = hlsh_v30_lin(lab + vec3<f32>(t * q, 0.0, 0.0));
    return carry_beyond_srgb(rgb, clipped, linear_to_srgb(clamp(moved, vec3<f32>(0.0), vec3<f32>(1.0))));
}

// The guard probe's pixel (engine `HLSH_GUARD_PROBE`): with `pass` 0 the
// edit's display colour before the correction (clipped to the sRGB cube)
// and Z / 100; with 1 the correction before its limits as (q + 128) / 256
// and X / 100.
fn hlsh_v30_probe_pixel(probe_pass: u32, display: vec3<f32>, z: f32, x: f32, q: f32) -> vec4<f32> {
    if (probe_pass == 0u) {
        return vec4<f32>(clamp(display, vec3<f32>(0.0), vec3<f32>(1.0)), clamp(z * 0.01, 0.0, 1.0));
    }
    return vec4<f32>(clamp((q + 128.0) / 256.0, 0.0, 1.0), clamp(x * 0.01, 0.0, 1.0), 0.0, 1.0);
}

// Tone version 10: lowered Whites keeps the bright areas' texture, as
// Capture One's White does. Version 9 applied the whites gain per pixel,
// which flattened texture in clouds, snow and fabric (detail 0.87 of the
// neutral render's at −100; Capture One 1.02, Camera Raw 0.88). Version 10
// takes the gain at a local base level and passes the pixel's offset from
// it through: gain(x) = cr_whites(x / r) · r, raised to WHITES_V10_POWER (so
// the broad bright areas darken as much as before), with r the pixel's
// luminance over the base's. The base is an edge-aware ring of the small
// Clarity blur's mean log luminance (the centre and eight samples
// WHITES_V10_RING × short side / 1080 px away, at most 30 px), each sample
// weighted by a Gaussian of its distance in log luminance to the pixel
// (WHITES_V10_RANGE EV), so a dark neighbour across a strong edge hardly
// pulls the base: light rims at such edges stay about Capture One's own
// (+1.4 L* median against its +1.0…+1.2), where a plain blur base rimmed
// +1.8. Two rings (4 and 8 px) kept the same detail and rims at twice the
// samples (+1.6 ms per preview step instead of +0.7)
// (notes: benchmark-results/whl-whites-minus-2026-11-03,
// whb-whites-ring-2026-11-03).
const WHITES_V10_RING: f32 = 6.0;
const WHITES_V10_RANGE: f32 = 0.6;
const WHITES_V10_POWER: f32 = 1.07;
// The offset is clamped to this many EV.
const WHITES_V10_SPAN: f32 = 4.0;

// The log2 luminance offset of the pixel (input space) from its base. The
// ring stays within 30 px of the pixel, inside the 128 px the blur
// tiles extend beyond their tile (gpu_processing.rs TILE_OVERLAP) less the
// small blur's radius, so tiles join exactly.
fn whites_v10_offset(coords: vec2<i32>, initial_linear: vec3<f32>, scale: f32) -> f32 {
    let own_log = log2(max(get_luma(max(initial_linear, vec3<f32>(0.0))), 0.0001));
    let dims = vec2<i32>(textureDimensions(clarity_blur_texture)) - vec2<i32>(1);
    let d = clamp(WHITES_V10_RING * scale, 1.0, 30.0);
    let dd = i32(round(d));
    let dg = i32(round(d * 0.7071));
    let offsets = array<vec2<i32>, 9>(
        vec2<i32>(0, 0), vec2<i32>(dd, 0), vec2<i32>(-dd, 0), vec2<i32>(0, dd), vec2<i32>(0, -dd),
        vec2<i32>(dg, dg), vec2<i32>(-dg, dg), vec2<i32>(dg, -dg), vec2<i32>(-dg, -dg));
    var sum = 0.0;
    var wsum = 0.0;
    for (var k = 0u; k < 9u; k = k + 1u) {
        let g = small_blur_mean_log(clamp(coords + offsets[k], vec2<i32>(0), dims));
        let t = (g - own_log) / WHITES_V10_RANGE;
        let w = exp(-0.5 * t * t) + 1e-4;
        sum += w * g;
        wsum += w;
    }
    return clamp(own_log - sum / wsum, -WHITES_V10_SPAN, WHITES_V10_SPAN);
}

// Lowered Whites (amount < 0) of version 10 on a colour without negative
// channels, at the base level `offset_log` EV below the pixel.
fn whites_v10_lower(rgb: vec3<f32>, amount: f32, offset_log: f32) -> vec3<f32> {
    let r = exp2(offset_log);
    let base = max(rgb / r, vec3<f32>(1e-6));
    let gain = max(cr_whites(base, amount), vec3<f32>(1e-9)) / base;
    return rgb * exp2(WHITES_V10_POWER * log2(gain));
}

// Tone version 12: lowered Whites reaches only the bright tones, as Capture
// One's White does. Version 10 darkened the whole upper half (Whites −100:
// L* 60 −4.9, L* 80 −7.4 on 48 photos; Capture One −1.0 / −3.4; Camera Raw
// −5.2 / −8.8) and the bright areas 2.5 L* more than Capture One. Version 12
// scales version 10's log gain by a weight of the base level's display
// lightness: WHITES_V12_STRENGTH · h², h rising linearly from 0 at
// L* WHITES_V12_FROM and above WHITES_V12_KNEE of the way to white bending
// over quadratically to slope 0 at white, so brighter tones stay brighter
// where the gain is largest (h = u to white reversed them there by up to
// 2.2× the order test's limit). The weight follows the edge-aware base,
// not the pixel, so texture inside a bright area keeps version 10's detail
// (notes: benchmark-results/g02w-whites-minus-2026-11-08).
const WHITES_V12_FROM: f32 = 40.0;
const WHITES_V12_KNEE: f32 = 0.8;
const WHITES_V12_STRENGTH: f32 = 1.1;

fn whites_v12_lower(rgb: vec3<f32>, amount: f32, offset_log: f32) -> vec3<f32> {
    let r = exp2(offset_log);
    let base = max(rgb / r, vec3<f32>(1e-6));
    let gain = max(cr_whites(base, amount), vec3<f32>(1e-9)) / base;
    let level = lstar_of_luma(exp2(camera_raw_level_slope_black(get_luma(base), camera_raw_black_one_to_one()).x));
    let u = clamp((level - WHITES_V12_FROM) / (100.0 - WHITES_V12_FROM), 0.0, 1.0);
    let over = max(u - WHITES_V12_KNEE, 0.0);
    let h = u - over * over / (2.0 * (1.0 - WHITES_V12_KNEE));
    let weight = WHITES_V12_STRENGTH * h * h;
    return rgb * exp2(weight * WHITES_V10_POWER * log2(gain));
}

// Tone version 22: lowered Whites leaves less of a light rim beside strong
// edges. Beside a dark edge the base (`whites_v10_offset`) still takes some
// of the dark side, so a bright pixel there lay up to an EV above it and
// darkened less than the open bright area: at Whites −100 the slider
// atlas's light rim was 0.72 L* above Camera Raw's at equal effect (48
// photos; Capture One rims more). Version 22 caps the offset above the base
// smoothly at WHITES_V22_CAP EV (softness WHITES_V22_SOFT): texture well
// below it is nearly unchanged, an edge's bright side darkens nearly as a
// broad bright area. The cap was chosen on 24 of the atlas's frames (0.5 /
// 0.25 / 0.1 EV tried; the largest that brings the rim within the atlas's
// 0.5 L* of Camera Raw's); held out on the other 24: rim 0.69 → 0.39 L*
// above Camera Raw's, bright detail still between Camera Raw's and Capture
// One's (notes: benchmark-results/whl2-2026-11-22).
const WHITES_V22_CAP: f32 = 0.25;
const WHITES_V22_SOFT: f32 = 0.1;

// Tone version 25 (notes: G02, benchmark-results/shbw1-2026-11-29): raised
// Blacks and lowered Whites read their level beside strong edges from the
// pixel's own side. Raised Blacks takes its gain at the tonal blur's level,
// and lowered Whites at a ring of the small blur's (`whites_v10_offset`);
// both blurs reach across a strong edge, so beside clipped white a dark
// pixel's level rose and Blacks +100 lifted it less (a dark line, 5.6 L* on
// the artefact gate's clipped highlights), and inside a white bar a bright
// pixel's base fell and Whites −100 darkened it less (a light inner outline,
// 2.6 L*). Version 25 reads sixteen input samples on two rings
// (EDGE_V25_RING × short side / 1080 px): where any lies a strong step
// from the pixel (smoothstep over EDGE_V25_STEP EV on the inner ring,
// EDGE_V25_STEP_OUTER on the outer one, which counts only where the tonal
// blur is flat within EDGE_V25_SLOPE_AT px of the pixel: on a soft ramp the
// pixel's own tones rise towards the step and the level may follow them),
// the level becomes the side level, the mean log luminance of the samples
// within the step, each weighted by a Gaussian of its distance to the pixel
// in log luminance (EDGE_V25_RANGE EV), blended back to the blur's level as
// the spatial share of the samples within the step rises from
// EDGE_V25_EDGE_FROM to 1. Away from strong edges the level is the blur's,
// as before. Raised Shadows keeps its wide level: the side level removed its
// dark halo too (Exposure −2, Shadows +100: 14.7 → 1.6 L* on the gate) but
// lifted dark texture beside edges as its own tone and lost shadow detail on
// the slider atlas (+100: 0.25 below Camera Raw's, red); notes: G02.
const EDGE_V25_RING: vec2<f32> = vec2<f32>(5.0, 11.0);
const EDGE_V25_OUTER: f32 = 0.6;
const EDGE_V25_STEP: vec2<f32> = vec2<f32>(1.5, 2.5);
const EDGE_V25_STEP_OUTER: vec2<f32> = vec2<f32>(1.25, 2.0);
const EDGE_V25_EDGE_FROM: f32 = 0.97;
const EDGE_V25_RANGE: f32 = 0.5;
// The pixel's own weight in the side level.
const EDGE_V25_OWN: f32 = 0.05;
const EDGE_V25_FLAT: vec2<f32> = vec2<f32>(0.15, 0.35);
const EDGE_V25_SLOPE_AT: f32 = 2.0;
// log2 luminance (input space) below which steps are not told apart.
const EDGE_V25_FLOOR: f32 = -8.0;
// log2 luminance (input space, 0 = the sensor's clip) over which the
// brightest sample brings the side level in.
const EDGE_V25_CLIP: vec2<f32> = vec2<f32>(-1.5, -0.5);
// Block side of `edge_gate_texture` (input pixels; edge_gate.rs `BLOCK`).
const EDGE_V25_GATE_BLOCK: u32 = 8u;

// Log2 luminance as the tone stage reads it (negative channels floored), so
// the side level and the levels it replaces measure a colour beyond sRGB
// alike: with the signed luminance a saturated purple beside a bright
// neutral read darker in the side level than in the tone stage, and raised
// Blacks brightened a strip of it (review r1).
fn edge_v25_log(c: vec3<f32>) -> f32 {
    return log2(max(get_luma(max(c, vec3<f32>(0.0))), 0.0001));
}

// The side level at `coords` (photo pixel; `tile` the same pixel in the
// blur textures): x the share of the blurs' level kept (1 away from strong
// edges), y the side level's log2 luminance (input space). The outer ring stays within 60 px, inside the 128 px the
// tiles extend beyond their tile (gpu_processing.rs TILE_OVERLAP).
fn edge_v25_side(coords: vec2<i32>, tile: vec2<i32>, scale: f32) -> vec2<f32> {
    // Where no input pixel within reach of this block's rings lies near the
    // clip (`edge_gate_texture`, 0.1 EV below EDGE_V25_CLIP.x), `near_clip`
    // below is 0 and the level the blurs': the sixteen samples are skipped.
    let gate_at = vec2<u32>(coords - vec2<i32>(adjustments.source_window.xy)) / EDGE_V25_GATE_BLOCK;
    let gate_last = textureDimensions(edge_gate_texture) - vec2<u32>(1u);
    if (textureLoad(edge_gate_texture, min(gate_at, gate_last), 0).r > 0.5) {
        return vec2<f32>(1.0, 0.0);
    }
    let dims = vec2<i32>(input_dims()) - vec2<i32>(1);
    let own = edge_v25_log(load_input(clamp(coords, vec2<i32>(0), dims)).rgb);
    // The step is read above a noise floor: in deep high-ISO shadows the
    // samples' own noise spans more than the step.
    let own_step = max(own, EDGE_V25_FLOOR);
    let tdims = vec2<i32>(textureDimensions(tonal_blur_texture)) - vec2<i32>(1);
    let a = max(1, i32(round(EDGE_V25_SLOPE_AT * scale)));
    let t0 = blur_log_luma(textureLoad(tonal_blur_texture, clamp(tile, vec2<i32>(0), tdims), 0).rgb);
    var bend = 0.0;
    for (var k = 0u; k < 4u; k = k + 1u) {
        let axis = select(vec2<i32>(0, a), vec2<i32>(a, 0), k < 2u);
        let offset = select(-axis, axis, k % 2u == 0u);
        let t = blur_log_luma(textureLoad(tonal_blur_texture, clamp(tile + offset, vec2<i32>(0), tdims), 0).rgb);
        bend = max(bend, abs(t - t0));
    }
    let flat = 1.0 - smoothstep(EDGE_V25_FLAT.x, EDGE_V25_FLAT.y, bend);
    var sum = EDGE_V25_OWN * own;
    var wsum = EDGE_V25_OWN;
    var keep = 0.0;
    var total = 0.0;
    var brightest = own;
    for (var ring = 0u; ring < 2u; ring = ring + 1u) {
        let r = clamp(EDGE_V25_RING[ring] * scale, 1.0, 60.0);
        let dd = i32(round(r));
        let dg = i32(round(r * 0.7071));
        let sw = select(EDGE_V25_OUTER, 1.0, ring == 0u);
        let step = select(EDGE_V25_STEP_OUTER, EDGE_V25_STEP, ring == 0u);
        let offsets = array<vec2<i32>, 8>(
            vec2<i32>(dd, 0), vec2<i32>(-dd, 0), vec2<i32>(0, dd), vec2<i32>(0, -dd),
            vec2<i32>(dg, dg), vec2<i32>(-dg, dg), vec2<i32>(dg, -dg), vec2<i32>(-dg, -dg));
        for (var k = 0u; k < 8u; k = k + 1u) {
            let g = edge_v25_log(load_input(clamp(coords + offsets[k], vec2<i32>(0), dims)).rgb);
            brightest = max(brightest, g);
            let d = max(g, EDGE_V25_FLOOR) - own_step;
            let w = (1.0 - smoothstep(step.x, step.y, abs(d))) * sw;
            var gone = sw - w;
            if (ring > 0u) {
                gone *= flat;
            }
            keep += sw - gone;
            total += sw;
            let t = d / EDGE_V25_RANGE;
            let ws = w * exp(-0.5 * t * t);
            sum += ws * g;
            wsum += ws;
        }
    }
    // Only beside light near the sensor's clip (or a pixel there itself):
    // dark silhouettes against a mid-bright sky keep the blurs' level, which
    // holds them dark as Camera Raw does (photo gate hi02: leaves against a
    // dusk sky at Shadows +100 / Blacks +30 lifted flat, +3 dE00 from it).
    let near_clip = smoothstep(EDGE_V25_CLIP.x, EDGE_V25_CLIP.y, brightest);
    let share = smoothstep(EDGE_V25_EDGE_FROM, 1.0, keep / total);
    return vec2<f32>(1.0 - (1.0 - share) * near_clip, sum / wsum);
}

fn whites_v22_offset(offset_log: f32) -> f32 {
    let d = offset_log - WHITES_V22_CAP;
    return 0.5 * (offset_log + WHITES_V22_CAP - sqrt(d * d + WHITES_V22_SOFT * WHITES_V22_SOFT));
}

fn cr_whites(rgb: vec3<f32>, amount: f32) -> vec3<f32> {
    var out = rgb;
    for (var c = 0u; c < 3u; c = c + 1u) {
        out[c] = rgb[c] * cr_whites_gain(rgb[c], amount);
    }
    return out;
}

fn cr_contrast_gain_unordered(x: f32, amount: f32) -> f32 {
    let ls = camera_raw_level_slope(x);
    if (amount < 0.0) {
        // Lowering contrast lifts the toe like Camera Raw's.
        let log_gain = cr_contrast_delta(amount, cr_grid(ls.x)) / max(ls.y, 0.3);
        let toe = cr_toe_contrast(cr_toe_position(x), amount);
        return exp2(cr_with_toe(log_gain, toe));
    }
    return cr_gain(cr_contrast_delta(amount, cr_grid(ls.x)), ls.y);
}

// Raising darkens the deep tones (toe), lowering the highlights (shoulder).
// The anchors' gains are evaluated once for all channels (see `cr_whites`).
fn cr_contrast(rgb: vec3<f32>, amount: f32) -> vec3<f32> {
    // Raising: the toe's bottom (rise 0) and top; lowering: the knee only.
    var first: f32;
    var first_rise: f32;
    if (amount > 0.0) {
        first = cr_toe_bottom_level();
        first_rise = 0.0;
    } else {
        first = cr_knee_level();
        first_rise = CR_ORDER_RISE_SHOULDER;
    }
    let first_gain = cr_contrast_gain_unordered(first, amount);
    let top = cr_toe_top_level();
    var top_gain = 0.0;
    if (amount > 0.0) {
        top_gain = cr_contrast_gain_unordered(top, amount);
    }
    var out = rgb;
    for (var c = 0u; c < 3u; c = c + 1u) {
        let x = rgb[c];
        var gain = cr_contrast_gain_unordered(x, amount);
        if (first > 0.0 && x > first) {
            gain = max(gain, cr_order_gain(x, first, first_gain, first_rise));
            if (amount > 0.0) {
                gain = max(gain, cr_order_gain(x, top, top_gain, CR_ORDER_RISE_TOE));
            }
        }
        out[c] = x * gain;
    }
    return out;
}

fn camera_raw_shadows_blacks_gain(level_luma: f32, sh: f32, bl: f32) -> f32 {
    var gain = camera_raw_shadows_blacks_gain_unordered(level_luma, sh, bl);
    let bottom = cr_toe_bottom_level();
    if (bottom <= 0.0 || level_luma <= bottom) {
        return gain;
    }
    if (sh < 0.0 || bl < 0.0) {
        gain = max(gain, cr_order_gain(level_luma, bottom,
            camera_raw_shadows_blacks_gain_unordered(bottom, sh, bl), 0.0));
        let top = cr_toe_top_level();
        gain = max(gain, cr_order_gain(level_luma, top,
            camera_raw_shadows_blacks_gain_unordered(top, sh, bl), CR_ORDER_RISE_TOE));
    }
    if (sh > 0.0 && bl > 0.0) {
        let last = camera_raw_black() * CR_TOE_LAST_SEGMENT / exp2(adjustments.global.baseline_exposure);
        gain = max(gain, cr_order_gain(level_luma, last,
            camera_raw_shadows_blacks_gain_unordered(last, sh, bl), CR_ORDER_RISE_TOE));
        let peak = cr_curve_level(CR_RAISE_PEAK_DISPLAY);
        gain = max(gain, cr_order_gain(level_luma, peak,
            camera_raw_shadows_blacks_gain_unordered(peak, sh, bl), CR_ORDER_RISE_TOE));
    }
    return gain;
}

// Display level of the Shadows + table's peak (`CR_SHADOWS_RAISE`, grid 3):
// above it the lift falls 0.56 EV per EV, with Blacks + 0.7.
const CR_RAISE_PEAK_DISPLAY: f32 = -7.0;

// The level (input of `camera_raw_level_slope`) that the look's tone curve
// (default or own) shows at `display` EV, for levels above the black ramp's
// toe and below the roll-off.
fn cr_curve_level(display: f32) -> f32 {
    return cr_curve_level_black(display, camera_raw_black());
}

// `cr_curve_level` with the black level given.
fn cr_curve_level_black(display: f32, black: f32) -> f32 {
    let flag = adjustments.global.profile_curve[15].w;
    let own_curve = (flag > 0.5 && flag < 1.5) || (flag > 2.5 && flag < 4.5);
    var ev = default_tone_curve_inverse(display);
    if (own_curve) {
        var i = 0u;
        for (var k = 0u; k < 48u; k = k + 1u) {
            if (profile_curve_value(k + 1u) <= display) {
                i = k + 1u;
            }
        }
        i = min(i, 47u);
        let a = profile_curve_value(i);
        let b = profile_curve_value(i + 1u);
        ev = DEFAULT_TONE_CURVE_START_EV + (f32(i) + clamp((display - a) / max(b - a, 1e-6), 0.0, 1.0)) * 0.25;
    }
    return (exp2(ev) * (1.0 - black) + black) / exp2(adjustments.global.baseline_exposure);
}

// Tone version 2 (recipe `toneVersion`): Shadows above +50 reaches further
// into the quarter-tones, display EV added on the tone grid at +100 and
// faded in quadratically from +50 (where the Camera Raw fit is unchanged).
// On eight RAWs Shadows +100 lifts −5 / −4 / −3 EV by +2.27 / +1.68 /
// +1.02 EV (version 1: +1.77 / +1.25 / +0.73; Camera Raw +2.10 / +1.57 /
// +1.00; Capture One 16.6 +2.40 / +1.87 / +1.00, which squeezes −4 … −3 EV
// to a 0.13 EV/EV band; notes: reference/highlight-recovery-gfx.md, G05).
const CR_SHADOWS_REACH = array<f32, 14>(0.0, 0.0, 0.15, 0.33, 0.46, 0.62, 0.61, 0.43, 0.30, 0.17, 0.05, 0.02, 0.0, 0.0);

fn cr_shadows_reach(i: u32, f: f32, shadows: f32) -> f32 {
    let r = (shadows - 0.5) * 2.0;
    return mix(CR_SHADOWS_REACH[i], CR_SHADOWS_REACH[i + 1u], f) * r * r;
}

fn camera_raw_shadows_blacks_gain_unordered(level_luma: f32, sh: f32, bl: f32) -> f32 {
    // Renderer values are slider / 120 (Shadows) and slider / 40 (Blacks).
    let shadows = clamp(sh * 1.2, -1.0, 1.0);
    let blacks = clamp(bl * 0.4, -1.0, 1.0);
    let ls = camera_raw_level_slope(level_luma);
    let g = cr_grid(ls.x);
    let i = u32(g.x);
    var delta = 0.0;
    var raise = 0.0;
    if (shadows > 0.0) {
        raise += mix(CR_SHADOWS_RAISE[i], CR_SHADOWS_RAISE[i + 1u], g.y) * pow(shadows, CR_SHADOWS_RAISE_EXPONENT);
        if (shadows > 0.5 && adjustments.global.tone_version > 1.5) {
            raise += cr_shadows_reach(i, g.y, shadows);
        }
    } else if (shadows < 0.0) {
        delta += mix(CR_SHADOWS_LOWER[i], CR_SHADOWS_LOWER[i + 1u], g.y) * pow(-shadows, CR_SHADOWS_LOWER_EXPONENT);
    }
    if (blacks > 0.0) {
        raise += mix(CR_BLACKS_RAISE[i], CR_BLACKS_RAISE[i + 1u], g.y) * pow(blacks, CR_BLACKS_RAISE_EXPONENT);
    } else if (blacks < 0.0) {
        delta += mix(CR_BLACKS_LOWER[i], CR_BLACKS_LOWER[i + 1u], g.y) * pow(-blacks, CR_BLACKS_LOWER_EXPONENT);
    }
    if (shadows == 0.0 && blacks <= 0.0) {
        return cr_gain(delta, ls.y);
    }
    let slope = max(ls.y, 0.3);
    if (shadows < 0.0) {
        // Lowering Shadows: the measured response, made image-adaptive,
        // and corrected where it darkened more than Camera Raw.
        let q = cr_wide_position(level_luma);
        let exposed = select(0.0, adjustments.global.exposure, tone_sliders_read_exposed_tones());
        let adapted = -cr_wide(q, 1u) * pow(-shadows, CR_KEY_LOWER_EXPONENT) * cr_key_offset_at(exposed).x
            + cr_two_point(cr_wide(q, 7u), cr_wide(q, 8u), shadows);
        // Lowering keeps at least a quarter of its darkening (a low-key
        // frame would otherwise turn it into a lift).
        if (blacks <= 0.0) {
            return exp2(min(delta / slope + adapted, CR_ADAPT_KEEP * delta / slope));
        }
        // Blacks raising with Shadows lowering: as below, plus the change.
        let p = cr_toe_position(level_luma);
        let fade = 1.0 + shadows;
        let toe = cr_toe_blacks(p, blacks) * fade * fade * fade;
        return exp2(cr_with_toe(raise / slope, toe)
            + min(delta / slope + adapted, CR_ADAPT_KEEP * delta / slope));
    }
    // Raising: the slope-based lift, then the toe where that is weaker;
    // a lowering slider adds its own change on top.
    let p = cr_toe_position(level_luma);
    var toe = 0.0;
    if (shadows > 0.0) {
        toe += cr_toe_shadows(p, shadows);
    }
    if (blacks > 0.0) {
        toe += cr_toe_blacks(p, blacks);
    }
    // The other slider lowering fades the toe out (cubically): its
    // darkening grows out of the toe faster than the toe's lift falls,
    // which would reorder tones there (Shadows +100 with Blacks −50 fell
    // 0.013 EV between neighbouring levels with a linear fade; with Blacks
    // −100 the slope-based sum is left as before).
    let fade = 1.0 - max(max(-shadows, -blacks), 0.0);
    toe *= fade * fade * fade;
    var lift = cr_with_toe(raise / slope, toe);
    if (shadows > 0.0) {
        // Raising keeps at least a quarter of its lift on low-key frames.
        let q = cr_wide_position(level_luma);
        let key = cr_key_offset();
        let adapted = cr_wide(q, 0u) * pow(shadows, CR_KEY_RAISE_EXPONENT) * key.x
            + cr_wide(q, 4u) * pow(shadows, CR_RANGE_RAISE_EXPONENT) * key.y
            + cr_two_point(cr_wide(q, 5u), cr_wide(q, 6u), shadows);
        lift = max(lift + adapted, CR_ADAPT_KEEP * lift);
    }
    return exp2(lift + delta / slope);
}

const WHITES_SCALE: f32 = 3.3333333;
const WHITES_RAISE: f32 = 0.5;
const WHITES_LOWER: f32 = 0.2;
const WHITES_REACH_RAISE: f32 = 1.3;
const WHITES_REACH_LOWER: f32 = 2.5;
// Shadows (renderer value slider / 120) against the same references.
const SHADOWS_RAISE: f32 = 1.8;
const SHADOWS_LOWER: f32 = 1.2;

// Tone version 6: raised Shadows keeps the local contrast of the shadows
// it lifts, as Camera Raw and Capture One do (notes: G05, benchmark-results/
// hls-shadow-detail-2026-11-03). Its level comes from the small Clarity
// blur's mean log luminance (sigma 4 px per 1080 px of the short side,
// about twice the tonal blur's; a mean of log luminance, so bright
// neighbours do not pull the level up and the lift down), so texture up to
// that scale is lifted by one gain. And that texture keeps the display
// contrast it had: the look's curve is flatter where the lift takes it
// (display EV per scene EV), so the texture's scene contrast (the tonal
// blur against the wide level, at most SH_V6_SPAN EV) is raised by the
// slope ratio, at most SH_V6_CAP. Finer detail (the pixel against the tonal
// blur, mostly noise in lifted shadows) is lifted as before. Offsets below
// SH_V6_FLOOR EV are smooth gradients, not texture (the two blurs differ
// there by their sizes and 16-bit rounding): raising those reordered tones
// on smooth ramps by up to 0.01 EV.
const SH_V6_CAP: f32 = 2.0;
const SH_V6_SPAN: f32 = 1.0;
const SH_V6_FLOOR: f32 = 0.01;
// Renderer value (slider / 100) by which version 6 is fully faded in.
const SH_V6_FADE: f32 = 0.1;

// The wide level: luminance in input space (before exposure).
fn shadows_v6_level(coords: vec2<u32>) -> f32 {
    return exp2(small_blur_mean_log(vec2<i32>(coords)));
}

// Tone version 19 (notes: G02, benchmark-results/shrim-shadows-rim-
// 2026-11-16): raised Shadows' wide level does not fall below the tonal
// blur's mean log luminance at the pixel. Beside a strong edge the small
// blur of the bright side took in the dark side, so the bright side's
// pixels were lifted as shadows: a light rim, 0.94 L* (median at +100 next
// to edges of 30 L* or more) against Camera Raw's 0.36–0.43. The tonal
// blur is about half as wide and reaches less across the edge. Where the
// tonal level is the darker one (texture's dark side, the dark side of an
// edge) the wide level stays; on flat areas the two are the same, so broad
// shadows lift as before. Both meet in a smooth maximum SH_V19_SOFT EV
// wide (quadratic, exactly the larger one beyond it), so the level has no
// kink. The tonal blur carries its mean log luminance for this
// (gpu_processing.rs `tonal_log_used`), stored as the small blur's is.
const SH_V19_SOFT: f32 = 0.1;

fn shadows_v19_level(coords: vec2<u32>) -> f32 {
    let wide = small_blur_mean_log(vec2<i32>(coords));
    let t = textureLoad(tonal_blur_texture, coords, 0);
    let d = t.a + blur_log_luma(t.rgb) - wide;
    let q = clamp(d + SH_V19_SOFT, 0.0, 2.0 * SH_V19_SOFT);
    return exp2(wide + select(q * q / (4.0 * SH_V19_SOFT), d, d >= SH_V19_SOFT));
}

// Tone version 27 (notes: G02, benchmark-results/shc1-2026-12-10): raised
// Shadows' level beside the edge of a dark area is the area's, and tones
// near each other move towards one gain. Version 19's level (a blur of
// sigma 4 px per 1080 px) takes in the light side beside a strong edge, so
// the dark side's pixels near the edge were lifted less: a dark band along
// the edge of a dark figure against a light ground (2.4 L* at +100 on the
// evidence photo, 0.6 now; 19.3 → 4.9 with Exposure +2), and it follows
// everything wider than its blur, which flattened hair and faces (coarse
// contrast of the hair 0.34 → 0.52 of Shadows 0's). A pass per blur tile
// (shadows_level.wgsl, clarity_base.rs) reads the histogram of the pixel's
// surroundings (sigma 30 px per 1080 px): it moves version 19's level by
// the surroundings' offsets from it (up to about half an EV, none across
// steps of more than about 2 EV) and, where a fair share of the
// surroundings is as dark as the pixel and the light beside it lies far
// above it and below the clip (where Camera Raw lifts a dark area up to its
// edge too), bounds it by the same reading at the pixel's own level. The
// result lies in the tonal blur's alpha in place of the mean log luminance,
// stored against the log luminance of the blur's colour as that is. Flat
// areas keep version 19's level; the gain read at the level is version
// 20's to 26's.
fn shadows_v27_level(coords: vec2<u32>) -> f32 {
    let t = textureLoad(tonal_blur_texture, coords, 0);
    return exp2(t.a + blur_log_luma(t.rgb));
}

// Tone version 20 (notes: G02, benchmark-results/shg1-2026-11-18 and
// shg2-2026-11-20): a bright pixel among thin dark detail is not lifted as
// shadow. Between dark strokes (text, a fine grating, leaves against the
// sky) the blurred level is dark although the pixel is bright, so version 19
// lifted the bright gaps: +9.8 L* between 5 px strokes 5 px apart at Shadows
// +100, where Camera Raw and Capture One lift them by less than 0.1 L*.
// A pixel above its level is lifted as its level is, within two bounds:
// from the tone the look shows at SH_V20_FROM EV (about L* 57) upwards the
// lift falls by 1 − SH_V20_KEEP EV for each EV of the pixel, and the
// level's lift takes no pixel beyond the tone shown at SH_V20_TO EV (about
// L* 87). It is never lifted less than its own luminance is, which may be
// beyond that tone. The lift here is Shadows' share; Blacks' is not
// bounded. So light tones get their
// own lift and darker pixels, the shadows' own texture, keep version 19's;
// the second bound acts where the lift is larger than the first can take
// back on the way (the darkest surroundings at high values).
//
// Order: in the same surroundings a brighter pixel is never rendered darker
// than a darker one, because the lift is picked from renderings that each
// rise with the pixel: the level's lift (1 EV per EV), the first bound
// (SH_V20_KEEP EV per EV), the second (level) and the pixel's own lift (as
// flat tones do). A detail wide enough to raise its own level lowers the
// level's lift as it brightens (version 19 too); the first bound follows
// that, so it needs flat tones to keep 1 − SH_V20_KEEP of their contrast
// under the lift, which SH_V20_KEEP has room for (lines 1 to 8 px wide at
// 1080 rows fall no more than version 19's own 0.002 EV, `tone_version_20_
// shadows_keeps_fine_detail_in_order`; at 0.5, 0.011 EV at 8 px; at 0.25,
// 0.08 EV at 3 px).
// Tried and dropped: a weight on the level by the pixel's own brightness
// (the first build) let the level outrun the pixel, so a one-pixel line on
// a dark ground fell up to 0.75 EV while its value rose. Bounding the
// level's own rise (1 EV per EV of the pixel) keeps the order but not the
// gaps: the level has 4 EV to cross where the lifts differ by less than 2
// (+3.0 to +6.0 L* left between the 5 px strokes). Compressing the lifted
// result above the light tone keeps the order for every width, but takes
// shadow detail (slider atlas +100: 0.19 under Camera Raw's, 0.13 before).
//
// It replaces the gain of version 13's tone stage in a copy of that stage
// (`apply_tonal_adjustments_v20`), after Whites and before Contrast, which
// keeps the order of what it is given.
// Compiled only where `SHADOWS_V20` is set (recipes of version 20 that
// raise Shadows). Behind version 19's override and a test of the version
// at run time, an export of a version 19 recipe with Shadows and Blacks
// raised moved by one 16-bit code in 31 of 108 M samples on Metal, with
// the code inline and with its own copies of the functions it shares with
// the tone stage (notes: reference/preservation-run.md, PRV44 and PRV45).
// SH_V20_KEEP and SH_V20_TO were chosen on the order test, the slider
// atlas (shadow detail at +100), the stroke chart's gaps and two real
// frames; SH_V20_FROM is the first build's.
// On public camera samples used for none of this: light pixels within
// 15 px of dark detail at +100 move by a median p90 / p99 of 0.69 / 1.19 L*
// (version 19: 1.60 / 3.01; the 46 frames with at least 20 000 such
// pixels), and the shadow-detail bands stay at 0.999 of version 19's in
// the median (all 53 that decode; the 48 atlas frames: 0.996); notes:
// benchmark-results/shg3-2026-11-21.
const SH_V20_FROM: f32 = -2.0;
const SH_V20_KEEP: f32 = 0.6;
const SH_V20_TO: f32 = -0.5;
// The first bound starts in a quadratic knee this wide (EV to either side).
const SH_V20_SOFT: f32 = 0.25;

// The gain of the tone stage's Shadows and Blacks for a pixel of version
// 20: `level` is the wide level, `tonal` the tonal blur's level (the one
// the stage uses at Shadows 0) and `pixel` the pixel's luminance, all with
// Exposure and after Whites. The second bound has to hold for darker
// pixels too (a dark pixel lifted beyond SH_V20_TO would otherwise render
// lighter than a brighter one at the bound), so the level's lift is
// evaluated first for every pixel.
// The bounds act on Shadows' share of the gain, so they are nothing at
// Shadows 0 and grow with it: taken from the whole gain they removed
// Blacks' lift as well, at once at the first step above 0 or, faded in,
// while Shadows rose (gaps of a grating 1.6 L* darker from +7 to +12 with
// Blacks +50).
// Blacks' share is read at the tonal level for every pixel, as at Shadows
// 0, and Shadows' share at the wide level from the first step on (notes:
// benchmark-results/shg3-2026-11-21). Versions 6 to 19 read both at one
// level that moves from the tonal to the wide one over Shadows 0 … +12, so
// that Blacks' lift does not switch its level at the first step. Where the
// wide level is the brighter one (a light line inside a dark stroke on a
// light field) Blacks' lift fell while Shadows rose: with Blacks +50 a
// 1 px line at −3.5 EV in a 27 px stroke rendered 2.8 L* darker at Shadows
// +12 than at +2 (version 19, 4000 px short side), and with the bounds on
// Shadows' share a line at −2.5 EV 0.65 L* darker at +6 than at 0. With
// its own level Blacks' lift does not depend on Shadows, and Shadows'
// share, nothing at 0, is read at a level that does not move. With Blacks
// 0 the render from +12 on is the same as with the one level, to rounding.
// Shadows' share is the shared gain less Blacks' at the same level, and
// the shared gain adapts to the photo's key as a whole: on a dark photo of
// low contrast it can be less than Blacks' alone (scalar check in review:
// −0.03 EV at Blacks +50, Shadows +50, scene 0.08, 10th / 90th percentile
// 0.024 / 0.096; version 19 has that on flat areas). So with Blacks set
// the gain is held at Blacks' own at the tonal level, the render of
// Shadows 0: raising Shadows renders no pixel below it, whatever the key.
// Between two raised Shadows values the order is measured, not built in
// (`tone_version_20_shadows_with_blacks_keeps_light_lines`).
fn shadows_v20_gain(level: f32, tonal: f32, pixel: f32, sh: f32, bl: f32, fade: f32) -> f32 {
    let gain = shadows_v13_gain(level, sh, bl, fade);
    // Blacks' log2 gains at the wide level, the tonal level and the pixel,
    // and the gain of Shadows 0 (Blacks' at the tonal level), below which
    // nothing is rendered; with Blacks 0 there is no such floor.
    var blacks_level = 0.0;
    var blacks_tonal = 0.0;
    var blacks_pixel = 0.0;
    var at_shadows_0 = 0.0;
    if (bl != 0.0) {
        blacks_level = log2(max(camera_raw_shadows_blacks_gain(level, 0.0, bl), 1e-9));
        at_shadows_0 = camera_raw_shadows_blacks_gain(tonal, 0.0, bl);
        blacks_tonal = log2(max(at_shadows_0, 1e-9));
        blacks_pixel = log2(max(camera_raw_shadows_blacks_gain(pixel, 0.0, bl), 1e-9));
    }
    // The level's gain with Blacks' share moved to the tonal level.
    let own = gain * exp2(blacks_tonal - blacks_level);
    if (pixel <= level) {
        return max(own, at_shadows_0);
    }
    let at_level = log2(max(gain, 1e-9)) - blacks_level;
    let above = log2(pixel / max(cr_curve_level(SH_V20_FROM), 1e-6));
    let q = clamp(above + SH_V20_SOFT, 0.0, 2.0 * SH_V20_SOFT);
    let rise = select(q * q / (4.0 * SH_V20_SOFT), above, above >= SH_V20_SOFT);
    let bound = min(at_level - (1.0 - SH_V20_KEEP) * rise, log2(max(cr_curve_level(SH_V20_TO), 1e-6) / pixel) - blacks_tonal);
    if (bound >= at_level) {
        return max(own, at_shadows_0);
    }
    let at_pixel = log2(max(shadows_v13_gain(pixel, sh, bl, fade), 1e-9)) - blacks_pixel;
    return max(own * exp2(min(max(at_pixel, bound) - at_level, 0.0)), at_shadows_0);
}

// Tone version 28 (notes: G02, benchmark-results/shc2-2026-12-10): brings
// raised Shadows closer to Camera Raw in the deepest tones and across the
// shadows while keeping the dark-area level unbounded beside light near the
// clip (`clarity_base.rs` `shadows_level_v28_source`). Four linked changes
// in one isolated gain path (compiled only where `SHADOWS_V28` is set, so
// older recipes compile and render byte-identically):
// - Deep-shadow toe lift above +50 (`CR_TOE_SHADOWS_V28_EXTRA`, quadratic
//   from +50 to +100), combined as `max(blacks_toe, extra)` with Blacks + so
//   raised Blacks does not double-count it (and raising either slider stays
//   monotonic).
// - Softer mid-shadow reach above +50 (`CR_SHADOWS_V28_REACH`) and gentler
//   midtone cut (`SH_V28_MID_CUT = 0.32` vs 0.40), reducing the +4..5 L*
//   over-lift in L* 10–40 and preserving coarse contrast across shadowed
//   hair and faces.
// - Frame-median luminance adaptation (`CR_SHADOWS_V28_MED_RAISE` with
//   clamped `image_key_median` offset `cr_med_offset`) sharing key weight
//   with `CR_SHADOWS_V28_KEY_RAISE`, and smooth non-zero key/range/median
//   adaptation down into the toe (`u = -1..-0.5`) instead of version 1–27's
//   zero cliff at the black point.
const CR_MED0: f32 = 3.8;
const CR_MED_LOW: f32 = 2.0;
const CR_MED_HIGH: f32 = 1.0;
const SH_V28_MID_CUT: f32 = 0.32;
const CR_SHADOWS_V28_REACH = array<f32, 14>(0.0, 0.0, 0.08, 0.165, 0.29, 0.50, 0.48, 0.27, 0.185, 0.105, 0.031, 0.012, 0.0, 0.0);
const CR_SHADOWS_V28_KEY_RAISE = array<f32, 17>(0.02, 0.02, 0.08, 0.17, 0.19, 0.20, 0.22, 0.24, 0.20, 0.20, 0.17, 0.14, 0.08, 0.08, 0.03, 0.0, 0.0);
const CR_SHADOWS_V28_MED_RAISE = array<f32, 17>(0.06, 0.07, 0.08, 0.09, 0.09, 0.09, 0.09, 0.09, 0.08, 0.07, 0.06, 0.04, 0.02, 0.01, 0.0, 0.0, 0.0);
const CR_SHADOWS_V28_RANGE_RAISE = array<f32, 17>(0.04, 0.06, 0.12, 0.20, 0.16, 0.12, 0.11, 0.09, 0.10, 0.07, 0.04, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
const CR_TOE_SHADOWS_V28_EXTRA = array<f32, 13>(0.85, 0.72, 0.48, 0.20, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0);

fn cr_med_offset() -> f32 {
    let m = adjustments.global.image_key_median;
    if (m <= 0.0) {
        return 0.0;
    }
    let km = log2(max(m, 1e-6)) + adjustments.global.baseline_exposure - log2(CAMERA_RAW_BLACK_NEUTRAL);
    return clamp(km - CR_MED0, -CR_MED_LOW, CR_MED_HIGH);
}

fn cr_shadows_v28_reach(i: u32, f: f32, shadows: f32) -> f32 {
    let r = (shadows - 0.5) * 2.0;
    return mix(CR_SHADOWS_V28_REACH[i], CR_SHADOWS_V28_REACH[i + 1u], f) * r * r;
}

fn cr_toe_shadows_v28_extra(p: vec2<f32>, shadows: f32) -> f32 {
    if (shadows <= 0.5) {
        return 0.0;
    }
    let r = (shadows - 0.5) * 2.0;
    let i = u32(p.x);
    return mix(CR_TOE_SHADOWS_V28_EXTRA[i], CR_TOE_SHADOWS_V28_EXTRA[i + 1u], p.y) * r * r;
}

fn cr_wide_v28(p: vec2<f32>, table: u32) -> f32 {
    let i = u32(p.x);
    if (table == 0u) {
        return mix(CR_SHADOWS_V28_KEY_RAISE[i], CR_SHADOWS_V28_KEY_RAISE[i + 1u], p.y);
    }
    if (table == 1u) {
        return mix(CR_SHADOWS_V28_RANGE_RAISE[i], CR_SHADOWS_V28_RANGE_RAISE[i + 1u], p.y);
    }
    return mix(CR_SHADOWS_V28_MED_RAISE[i], CR_SHADOWS_V28_MED_RAISE[i + 1u], p.y);
}

fn camera_raw_shadows_blacks_gain_v28_unordered(level_luma: f32, sh: f32, bl: f32) -> f32 {
    let shadows = clamp(sh * 1.2, 0.0, 1.0);
    let blacks = clamp(bl * 0.4, -1.0, 1.0);
    let ls = camera_raw_level_slope(level_luma);
    let g = cr_grid(ls.x);
    let i = u32(g.x);
    var delta = 0.0;
    var raise = mix(CR_SHADOWS_RAISE[i], CR_SHADOWS_RAISE[i + 1u], g.y) * pow(shadows, CR_SHADOWS_RAISE_EXPONENT);
    if (shadows > 0.5) {
        raise += cr_shadows_v28_reach(i, g.y, shadows);
    }
    if (blacks > 0.0) {
        raise += mix(CR_BLACKS_RAISE[i], CR_BLACKS_RAISE[i + 1u], g.y) * pow(blacks, CR_BLACKS_RAISE_EXPONENT);
    } else if (blacks < 0.0) {
        delta += mix(CR_BLACKS_LOWER[i], CR_BLACKS_LOWER[i + 1u], g.y) * pow(-blacks, CR_BLACKS_LOWER_EXPONENT);
    }
    let slope = max(ls.y, 0.3);
    let p = cr_toe_position(level_luma);
    var tb = 0.0;
    if (blacks > 0.0) {
        tb = cr_toe_blacks(p, blacks);
    }
    var toe = cr_toe_shadows(p, shadows) + max(tb, cr_toe_shadows_v28_extra(p, shadows));
    let fade = 1.0 - max(-blacks, 0.0);
    toe *= fade * fade * fade;
    var lift = cr_with_toe(raise / slope, toe);
    let q = cr_wide_position(level_luma);
    let key = cr_key_offset();
    let adapted = cr_wide_v28(q, 0u) * pow(shadows, CR_KEY_RAISE_EXPONENT) * key.x
        + cr_wide_v28(q, 1u) * pow(shadows, CR_RANGE_RAISE_EXPONENT) * key.y
        + cr_wide_v28(q, 2u) * pow(shadows, CR_KEY_RAISE_EXPONENT) * cr_med_offset()
        + cr_two_point(cr_wide(q, 5u), cr_wide(q, 6u), shadows);
    lift = max(lift + adapted, CR_ADAPT_KEEP * lift);
    return exp2(lift + delta / slope);
}

fn camera_raw_shadows_blacks_gain_v28(level_luma: f32, sh: f32, bl: f32) -> f32 {
    var levels = array<f32, 3>(level_luma, 0.0, 0.0);
    var rises = array<f32, 3>(0.0, 0.0, 0.0);
    var n = 1u;
    let bottom = cr_toe_bottom_level();
    if (bottom > 0.0 && level_luma > bottom) {
        if (bl < 0.0) {
            levels[1] = bottom;
            rises[1] = 0.0;
            levels[2] = cr_toe_top_level();
            rises[2] = CR_ORDER_RISE_TOE;
            n = 3u;
        }
        if (bl > 0.0) {
            levels[1] = camera_raw_black() * CR_TOE_LAST_SEGMENT / exp2(adjustments.global.baseline_exposure);
            rises[1] = CR_ORDER_RISE_TOE;
            levels[2] = cr_curve_level(CR_RAISE_PEAK_DISPLAY);
            rises[2] = CR_ORDER_RISE_TOE;
            n = 3u;
        }
    }
    var gain = 0.0;
    for (var k = 0u; k < n; k = k + 1u) {
        let g = camera_raw_shadows_blacks_gain_v28_unordered(levels[k], sh, bl);
        if (k == 0u) {
            gain = g;
        } else {
            gain = max(gain, cr_order_gain(level_luma, levels[k], g, rises[k]));
        }
    }
    return gain;
}

fn shadows_v28_mid_gain(level_luma: f32, sh: f32, bl: f32, fade: f32) -> f32 {
    let gain = camera_raw_shadows_blacks_gain_v28(level_luma, sh, bl);
    var blacks_log = 0.0;
    if (bl != 0.0) {
        blacks_log = log2(max(camera_raw_shadows_blacks_gain(level_luma, 0.0, bl), 1e-9));
    }
    let shadows_log = log2(max(gain, 1e-9)) - blacks_log;
    if (shadows_log <= 0.0) {
        return gain;
    }
    let display = camera_raw_level_slope(level_luma).x;
    let cut = SH_V28_MID_CUT * smoothstep(SH_V13_MID_FROM, SH_V13_MID_TO, display) * fade;
    return exp2(blacks_log + shadows_log * (1.0 - cut));
}

fn shadows_v28_gain(level: f32, tonal: f32, pixel: f32, sh: f32, bl: f32, fade: f32) -> f32 {
    let gain = shadows_v28_mid_gain(level, sh, bl, fade);
    var blacks_level = 0.0;
    var blacks_tonal = 0.0;
    var blacks_pixel = 0.0;
    var at_shadows_0 = 0.0;
    if (bl != 0.0) {
        blacks_level = log2(max(camera_raw_shadows_blacks_gain(level, 0.0, bl), 1e-9));
        at_shadows_0 = camera_raw_shadows_blacks_gain(tonal, 0.0, bl);
        blacks_tonal = log2(max(at_shadows_0, 1e-9));
        blacks_pixel = log2(max(camera_raw_shadows_blacks_gain(pixel, 0.0, bl), 1e-9));
    }
    let own = gain * exp2(blacks_tonal - blacks_level);
    if (pixel <= level) {
        return max(own, at_shadows_0);
    }
    let at_level = log2(max(gain, 1e-9)) - blacks_level;
    let above = log2(pixel / max(cr_curve_level(SH_V20_FROM), 1e-6));
    let q = clamp(above + SH_V20_SOFT, 0.0, 2.0 * SH_V20_SOFT);
    let rise = select(q * q / (4.0 * SH_V20_SOFT), above, above >= SH_V20_SOFT);
    let bound = min(at_level - (1.0 - SH_V20_KEEP) * rise, log2(max(cr_curve_level(SH_V20_TO), 1e-6) / pixel) - blacks_tonal);
    if (bound >= at_level) {
        return max(own, at_shadows_0);
    }
    let at_pixel = log2(max(shadows_v28_mid_gain(pixel, sh, bl, fade), 1e-9)) - blacks_pixel;
    return max(own * exp2(min(max(at_pixel, bound) - at_level, 0.0)), at_shadows_0);
}

// Tone version 23 (notes: G02, G05, benchmark-results/hsb1-2026-11-24):
// raised Shadows' gain gets a per-pixel anchor term. Version 20's gain is
// read at smooth levels, so it lifts a dark pixel by its surroundings' lift
// and flattens what is darkest within the shadows: at Shadows +100 the
// slider atlas's shadow detail (L* < 33, at equal lift) was 0.13 below
// Camera Raw's and 0.16–0.20 below Capture One's. Version 23 adds a term in
// the pixel's own log luminance: zero from the tone the look shows at
// SH_V23_FROM EV (about L* 25) upwards, falling smoothly by SH_V23_ANCHOR EV
// (times the amount) over the next SH_V23_WIDTH EV down (to about L* 10),
// so the deepest pixels keep more of their contrast against what is lifted
// around them; Shadows' share of the level's gain is SH_V23_LEVEL times
// version 20's (fading out for pixels above their level), so the darkest
// quarter is lifted as before. The term rises
// with the pixel (a brighter pixel is never rendered darker for it) and
// takes nothing from Blacks' share, no pixel renders below Shadows 0, and
// version 20's second bound (SH_V20_TO) still holds.
// The idea of a level term plus a pixel term is a public note on Camera
// Raw's Shadows (notes: reference/rawmakase-2026-11-24-shadows-highlights-
// note.md); the shape and its three numbers are ours, chosen on 24 of the
// atlas's frames (of the anchors tried, the one with the least detail gap
// whose tone bands are no further from the references than version 22's,
// halos and noise within the atlas's floors) and held out on the other 24:
// shadow
// detail 0.13 → 0.07 below the better editor at +100 (within the atlas's
// floor of Camera Raw's), 0.07 → 0.04 at +50, no halo or noise beyond the
// floors, darkest-quarter lift 13.9 → 14.5 L*. Reviewed (round 1) and
// re-measured with the Shadows-0 floor, version 20's second bound and the
// fade above the level (SH_V23_ABOVE; with no fade the hold-out was 0.06,
// with 1 / 3 EV 0.12 / 0.08).
const SH_V23_ANCHOR: f32 = 0.15;
const SH_V23_FROM: f32 = -4.5;
const SH_V23_WIDTH: f32 = 2.0;
const SH_V23_LEVEL: f32 = 1.1;
// EV above its level over which a pixel's stronger share fades out.
const SH_V23_ABOVE: f32 = 6.0;
// The renderer's Shadows at +100 (amount / 120, image_processing.rs SCALES).
const SH_V23_K100: f32 = 0.8333333;
// The scene EV the default tone curve shows at the anchors' display levels
// (`default_tone_curve_inverse` of SH_V23_FROM, SH_V23_FROM − SH_V23_WIDTH
// and HL_V23_FROM; gpu_processing_tests.rs
// `anchor_v23_levels_are_the_default_curves`): the anchors read their levels
// for every pixel, and `cr_curve_level`'s table scan made a Shadows drag
// 2.4 ms slower on Metal (`tone_version_23_anchor_drag_render_time`).
const SH_V23_FROM_SCENE: f32 = -4.4379787;
const SH_V23_TO_SCENE: f32 = -5.8157253;
const HL_V23_FROM_SCENE: f32 = -3.0484676;
// The same for version 20's second bound (SH_V20_TO).
const SH_V20_TO_SCENE: f32 = -1.0384731;

// Where a file's own curve keeps the segments its anchors lie on: profile
// curve value ANCHOR_V23_SEGMENTS + `slot` (after the curve's 49 values) is
// the segment of the anchor `slot` — 0 SH_V23_FROM, 1 SH_V23_FROM −
// SH_V23_WIDTH, 2 SH_V20_TO, 3 HL_V23_FROM, 4 white — found once per render
// by the CPU (gpu_processing.rs `set_anchor_v23_segments`) as
// `cr_curve_level`'s table scan finds it. The scan for every pixel made a
// Shadows drag on such files 5.0 ms slower, Highlights 1.5 ms (Metal; notes:
// benchmark-results/hsb2-2026-11-25/REPORT.md).
const ANCHOR_V23_SEGMENTS: u32 = 49u;

// `cr_curve_level(display)` for the anchor `slot`: `scene` is the default
// curve's scene EV at `display`; a file's own curve reads the anchor's
// segment, the same level as the scan's.
fn anchor_v23_level(display: f32, scene: f32, slot: u32) -> f32 {
    // Slots 3 and 4 are Highlights' (`camera_raw_black_one_to_one`).
    let black = select(camera_raw_black(), camera_raw_black_one_to_one(), slot >= 3u);
    let flag = adjustments.global.profile_curve[15].w;
    if ((flag > 0.5 && flag < 1.5) || (flag > 2.5 && flag < 4.5)) {
        let i = min(u32(profile_curve_value(ANCHOR_V23_SEGMENTS + slot)), 47u);
        let a = profile_curve_value(i);
        let b = profile_curve_value(i + 1u);
        let ev = DEFAULT_TONE_CURVE_START_EV + (f32(i) + clamp((display - a) / max(b - a, 1e-6), 0.0, 1.0)) * 0.25;
        return (exp2(ev) * (1.0 - black) + black) / exp2(adjustments.global.baseline_exposure);
    }
    // Kept apart from the branch above: `exp2(scene)` of the constant
    // folds, as before the segments (exports byte-identical).
    return (exp2(scene) * (1.0 - black) + black) / exp2(adjustments.global.baseline_exposure);
}

// Version 26: after lowered Exposure Camera Raw's raised Shadows lifts less
// at the same display level (its lift follows the scene more than the
// exposed level); ours, read at the exposed level, lifted dark tones 2–3×
// as much at Exposure −1. Shadows' share of the gain `gain` (what it adds
// to Blacks' gain at the tonal level `tonal`, with Exposure, where version
// 20 puts Blacks' share and its floor) is raised to the power
// clamp(exposure_gain^1.3, 0.25, 1), so the result never falls below
// Blacks' own gain and tends to it as Shadows tends to 0. Fitted on the photo gate's 45
// tuning photos at Exposure −1 (Shadows +50 / +100, against Camera Raw
// 18.7); the floor, reached below Exposure −1.5, from the SHHC charts at
// Exposure −2 (notes: benchmark-results/shrc-2026-12-06).
const SH_V26_EXPOSURE_SLOPE: f32 = 1.3;
const SH_V26_EXPOSURE_FLOOR: f32 = 0.25;

fn shadows_v26_exposure(gain: f32, tonal: f32, bl: f32, exposure_gain: f32) -> f32 {
    let blacks_gain = max(camera_raw_shadows_blacks_gain(tonal, 0.0, bl), 1e-9);
    let shadows_log = log2(max(gain, 1e-9)) - log2(blacks_gain);
    if (shadows_log <= 0.0) {
        return gain;
    }
    let w = clamp(exp2(SH_V26_EXPOSURE_SLOPE * log2(max(exposure_gain, 1e-9))), SH_V26_EXPOSURE_FLOOR, 1.0);
    return blacks_gain * exp2(shadows_log * w);
}

// Version 20's gain `gain` with version 23's anchor: `tonal` is the tonal
// level (Blacks' share is read there), `pixel` the pixel's luminance, both
// with Exposure and after Whites.
fn shadows_v23_gain(gain: f32, level: f32, tonal: f32, pixel: f32, sh: f32, bl: f32) -> f32 {
    let amount = clamp(sh / SH_V23_K100, 0.0, 1.0);
    var blacks_tonal = 0.0;
    if (bl != 0.0) {
        blacks_tonal = log2(max(camera_raw_shadows_blacks_gain(tonal, 0.0, bl), 1e-9));
    }
    let share = log2(max(gain, 1e-9)) - blacks_tonal;
    let safe_pixel = max(pixel, 1e-9);
    // The share SH_V23_LEVEL times as strong, the extra fading out over
    // SH_V23_ABOVE EV above the pixel's level: where a pixel far above its
    // level is held by version 20's bounds (a light line on a black ground),
    // the bound share falls about as fast as the pixel rises, and scaling it
    // all turned light pixels up to 0.013 EV darker than darker ones (Blacks
    // +50, a file's own curve; `tone_version_20_shadows_keeps_fine_detail_
    // in_order`).
    let above = clamp(1.0 - log2(safe_pixel / max(level, 1e-9)) / SH_V23_ABOVE, 0.0, 1.0);
    let boost = (SH_V23_LEVEL - 1.0) * max(share, 0.0) * above;
    let top = log2(max(anchor_v23_level(SH_V23_FROM, SH_V23_FROM_SCENE, 0u), 1e-9));
    let bottom = log2(max(anchor_v23_level(SH_V23_FROM - SH_V23_WIDTH, SH_V23_TO_SCENE, 1u), 1e-9));
    let x = clamp((top - log2(safe_pixel)) / max(top - bottom, 1e-3), 0.0, 1.0);
    let anchor = -x * x * (3.0 - 2.0 * x);
    // Version 20's second bound holds for the stronger share too: where it
    // holds a light pixel at the tone of SH_V20_TO, a share beyond it would
    // turn brighter pixels darker. Below 0 the share would render
    // the pixel darker than Shadows 0 does (the anchor's take-back where
    // the level's lift is small).
    let bound = max(share, log2(max(anchor_v23_level(SH_V20_TO, SH_V20_TO_SCENE, 2u), 1e-9) / safe_pixel) - blacks_tonal);
    let lifted = clamp(share + boost + amount * SH_V23_ANCHOR * anchor, 0.0, max(bound, 0.0));
    return exp2(blacks_tonal + lifted);
}

// The texture gain on top of the wide level's lift `gain`.
fn shadows_v6_texture(tonal_level: f32, wide_level: f32, gain: f32, exposure_gain: f32) -> f32 {
    let before = camera_raw_level_slope(wide_level * exposure_gain).y;
    let after = camera_raw_level_slope(wide_level * exposure_gain * gain).y;
    let ratio = clamp(before / max(after, 1e-3), 1.0, SH_V6_CAP);
    let offset = log2(max(tonal_level, 0.0001) / wide_level);
    let texture = sign(offset) * clamp(abs(offset) - SH_V6_FLOOR, 0.0, SH_V6_SPAN);
    return exp2(texture * (ratio - 1.0));
}

// Tone versions 1–5: the tonal adjustments exactly as before tone version 6
// (PR #565), in their own function. Sharing one function with the newer
// versions changed old recipes' exports by one 16-bit code on Metal (fast
// math recompiles the whole function), so new behaviour goes into
// `apply_tonal_adjustments` and this one stays as it is.
fn apply_tonal_adjustments_v5(
    color: vec3<f32>,
    blurred_color_input_space: vec3<f32>,
    is_raw: u32,
    con: f32,
    sh: f32,
    wh: f32,
    bl: f32,
    exposure_gain: f32
) -> vec3<f32> {
    var rgb = color;

    var blurred_linear: vec3<f32>;
    if (is_raw == 1u) {
        blurred_linear = blurred_color_input_space;
    } else {
        blurred_linear = srgb_to_linear(blurred_color_input_space);
    }

    if (wh != 0.0 && base_look_is_camera_raw()) {
        // Renderer value is slider / 30.
        let amount = clamp(wh * 0.3, -1.0, 1.0);
        let negative = any(rgb < vec3<f32>(0.0));
        let floored = max(rgb, vec3<f32>(0.0));
        var whitened = cr_whites(select(rgb, floored, negative), amount);
        if (negative) {
            whitened = carry_scene(rgb, floored, whitened);
        }
        let luma_before = max(get_luma(max(rgb, vec3<f32>(0.0))), 1e-6);
        let ratio = max(get_luma(max(whitened, vec3<f32>(0.0))), 0.0) / luma_before;
        rgb = whitened;
        blurred_linear *= ratio;
    } else if (wh != 0.0) {
        // Whites moves the upper tones, as Capture One's and Lightroom's White
        // sliders do (it used to scale every tone like a white-point gain).
        // Raising reaches further down than lowering, as in both references.
        var w = wh / WHITES_SCALE;
        if (base_look_is_standard()) {
            w *= select(STANDARD_WHITES_LOWER, STANDARD_WHITES_RAISE, w > 0.0);
        }
        let t = clamp(pow(max(get_luma(max(rgb, vec3<f32>(0.0))), 0.0), 0.4545), 0.0, 1.0);
        let gain = select(WHITES_LOWER, WHITES_RAISE, w > 0.0);
        let reach = select(WHITES_REACH_LOWER, WHITES_REACH_RAISE, w > 0.0);
        // The result is (t · (1 + k · t^reach))^2.2, which turns down where
        // 1 + k · (1 + reach) · t^reach < 0: Whites below about −75 under
        // Standard darkened the tones from −0.37 EV up to white (−100: 0.09
        // scene EV, the brightest grey lower than one 0.37 EV darker). From
        // that level on the gain stays the level's, so brighter stays
        // brighter; tones below it are unchanged.
        let k = gain * w;
        var t_gain = t;
        if (k * (1.0 + reach) < -1.0) {
            t_gain = min(t, pow(-1.0 / (k * (1.0 + reach)), 1.0 / reach));
        }
        let ratio = pow(max(1.0 + k * pow(t_gain, reach), 0.05), 2.2);
        rgb *= ratio;
        blurred_linear *= ratio;
    }

    let pixel_luma = get_luma(max(rgb, vec3<f32>(0.0)));
    let blurred_luma = get_luma(max(blurred_linear, vec3<f32>(0.0)));

    let safe_pixel_luma = max(pixel_luma, 0.0001);
    let safe_blurred_luma = max(blurred_luma, 0.0001);

    if ((sh != 0.0 || bl != 0.0) && base_look_is_camera_raw()) {
        // Lightroom's measured response by display level, applied as a
        // gain from the blurred (exposed) luminance so detail is kept.
        // Where the blur differs from the pixel by no more than its 16-bit
        // float storage rounds (≤ 0.05 %), the pixel's own luminance is
        // used: near the black point the black subtraction magnified that
        // rounding into ±3-code wobble on smooth gradients (Blacks −40 fell
        // 0.013 EV at display −6.6 EV). Detail keeps the blurred level.
        let level_ratio = safe_blurred_luma / safe_pixel_luma;
        let level_snap = smoothstep(0.001, 0.004, abs(log(level_ratio)));
        let level_luma = safe_pixel_luma * pow(level_ratio, level_snap);
        let gain = camera_raw_shadows_blacks_gain(level_luma * exposure_gain, sh, bl);
        rgb *= gain;
    } else if (sh != 0.0 || bl != 0.0) {
        let t_pixel = pow(safe_pixel_luma, 0.4545);
        let t_blurred = pow(safe_blurred_luma, 0.4545);

        let shadow_gain = select(SHADOWS_LOWER, SHADOWS_RAISE, sh > 0.0);
        let shadow_lift = sh * shadow_gain * t_pixel * pow(max(1.0 - t_pixel, 0.0), 4.5);
        let black_lift = bl * t_pixel * pow(max(1.0 - t_pixel, 0.0), 12.0);
        let lift_amount = max(shadow_lift + black_lift, 0.0);

        let t_pixel_curved = max(t_pixel + shadow_lift + black_lift, 0.0);

        let shadow_pivot = 0.2;
        let stretch_factor = 1.0 + (lift_amount * 1.3);
        let contrasted_t = shadow_pivot + (t_pixel_curved - shadow_pivot) * stretch_factor;

        let final_t = max(mix(t_pixel_curved, contrasted_t, 0.85), 0.0);
        let curved_luma = pow(final_t, 2.2);

        let luma_ratio = curved_luma / safe_pixel_luma;
        rgb *= luma_ratio;

        let detail = t_pixel / max(t_blurred, 0.0001);
        let safe_detail = clamp(detail, 0.8, 1.25);

        let noise_protection = smoothstep(0.0, 0.1, t_blurred);

        let detail_amp = 1.0 + (lift_amount * 1.2 * noise_protection);

        let enhanced_detail = pow(safe_detail, detail_amp);
        let detail_correction = enhanced_detail / safe_detail;

        let linear_correction = pow(detail_correction, 2.2);
        rgb *= linear_correction;

        if (luma_ratio > 1.0) {
            let recovered_luma = get_luma(rgb);
            let boost_amount = clamp((luma_ratio - 1.0) * 0.15, 0.0, 0.4);
            rgb = mix(rgb, vec3<f32>(recovered_luma), boost_amount);
        }
    }

    if (con != 0.0 && base_look_is_camera_raw()) {
        // Renderer value is slider / 100. Per channel alone over-shoots
        // Lightroom's saturation change (×1.76 against ×1.49 at +100), so
        // it is mixed with the same luminance change applied neutrally.
        let safe = max(rgb, vec3<f32>(0.0));
        let per_channel = cr_contrast(safe, clamp(con, -1.0, 1.0));
        let neutral = safe * (get_luma(per_channel) / max(get_luma(safe), 1e-6));
        let contrasted = mix(neutral, per_channel, CR_CONTRAST_CHANNEL_MIX);
        if (any(rgb < vec3<f32>(0.0))) {
            rgb = carry_scene(rgb, safe, contrasted);
        } else {
            rgb = contrasted;
        }
    } else if (con != 0.0) {
        let safe_rgb = max(rgb, vec3<f32>(0.0));
        let g = 2.2;
        let perceptual = pow(safe_rgb, vec3<f32>(1.0 / g));
        let clamped_perceptual = clamp(perceptual, vec3<f32>(0.0), vec3<f32>(1.0));
        // Half the inherited slope: ±100 now matches Lightroom's ±100
        // (the inherited ±50 did); notes: reference/tone-controls.md.
        var strength = pow(2.0, con * 0.625);
        if (base_look_is_standard() && con > 0.0) {
            strength = pow(2.0, con * 0.625 * STANDARD_CONTRAST_RAISE);
        }
        var curved_perceptual: vec3<f32>;
        if (base_look_is_standard()) {
            let pivot = STANDARD_CONTRAST_PIVOT;
            let condition = clamped_perceptual < vec3<f32>(pivot);
            let high_part = 1.0 - (1.0 - pivot) * pow((1.0 - clamped_perceptual) / (1.0 - pivot), vec3<f32>(strength));
            let low_part = pivot * pow(clamped_perceptual / pivot, vec3<f32>(strength));
            curved_perceptual = select(high_part, low_part, condition);
        } else {
            let condition = clamped_perceptual < vec3<f32>(0.5);
            let high_part = 1.0 - 0.5 * pow(2.0 * (1.0 - clamped_perceptual), vec3<f32>(strength));
            let low_part = 0.5 * pow(2.0 * clamped_perceptual, vec3<f32>(strength));
            curved_perceptual = select(high_part, low_part, condition);
        }
        let contrast_adjusted_rgb = pow(curved_perceptual, vec3<f32>(g));
        let mix_factor = smoothstep(vec3<f32>(1.0), vec3<f32>(1.01), safe_rgb);
        if (any(rgb < vec3<f32>(0.0))) {
            rgb = carry_scene(rgb, safe_rgb, mix(contrast_adjusted_rgb, safe_rgb, mix_factor));
        } else {
            rgb = mix(contrast_adjusted_rgb, rgb, mix_factor);
        }
    }
    return rgb;
}

fn apply_tonal_adjustments(
    color: vec3<f32>,
    blurred_color_input_space: vec3<f32>,
    wide_luma_input_space: f32,
    whites_offset_log: f32,
    is_raw: u32,
    con: f32,
    sh: f32,
    wh: f32,
    bl_in: f32,
    exposure_gain: f32
) -> vec3<f32> {
    var rgb = color;

    var blurred_linear: vec3<f32>;
    if (is_raw == 1u) {
        blurred_linear = blurred_color_input_space;
    } else {
        blurred_linear = srgb_to_linear(blurred_color_input_space);
    }

    // Whites' luminance ratio at the pixel, which the blurred levels follow.
    var whites_ratio = 1.0;
    if (wh != 0.0 && base_look_is_camera_raw()) {
        // Renderer value is slider / 30.
        let amount = clamp(wh * 0.3, -1.0, 1.0);
        let negative = any(rgb < vec3<f32>(0.0));
        let floored = max(rgb, vec3<f32>(0.0));
        var whitened: vec3<f32>;
        if (amount < 0.0 && adjustments.global.tone_version > 9.5) {
            whitened = whites_v10_lower(select(rgb, floored, negative), amount, whites_offset_log);
        } else {
            whitened = cr_whites(select(rgb, floored, negative), amount);
        }
        if (negative) {
            whitened = carry_scene(rgb, floored, whitened);
        }
        let luma_before = max(get_luma(max(rgb, vec3<f32>(0.0))), 1e-6);
        let ratio = max(get_luma(max(whitened, vec3<f32>(0.0))), 0.0) / luma_before;
        rgb = whitened;
        blurred_linear *= ratio;
        whites_ratio = ratio;
    } else if (wh != 0.0) {
        // Whites moves the upper tones, as Capture One's and Lightroom's White
        // sliders do (it used to scale every tone like a white-point gain).
        // Raising reaches further down than lowering, as in both references.
        var w = wh / WHITES_SCALE;
        if (base_look_is_standard()) {
            w *= select(STANDARD_WHITES_LOWER, STANDARD_WHITES_RAISE, w > 0.0);
        }
        let t = clamp(pow(max(get_luma(max(rgb, vec3<f32>(0.0))), 0.0), 0.4545), 0.0, 1.0);
        let gain = select(WHITES_LOWER, WHITES_RAISE, w > 0.0);
        let reach = select(WHITES_REACH_LOWER, WHITES_REACH_RAISE, w > 0.0);
        // The result is (t · (1 + k · t^reach))^2.2, which turns down where
        // 1 + k · (1 + reach) · t^reach < 0: Whites below about −75 under
        // Standard darkened the tones from −0.37 EV up to white (−100: 0.09
        // scene EV, the brightest grey lower than one 0.37 EV darker). From
        // that level on the gain stays the level's, so brighter stays
        // brighter; tones below it are unchanged.
        let k = gain * w;
        var t_gain = t;
        if (k * (1.0 + reach) < -1.0) {
            t_gain = min(t, pow(-1.0 / (k * (1.0 + reach)), 1.0 / reach));
        }
        let ratio = pow(max(1.0 + k * pow(t_gain, reach), 0.05), 2.2);
        rgb *= ratio;
        blurred_linear *= ratio;
        whites_ratio = ratio;
    }

    // Version 9 lowers Blacks after the tone map (blacks_v9_black_point).
    let bl = select(bl_in, 0.0, blacks_v9_active(bl_in, is_raw));
    let pixel_luma = get_luma(max(rgb, vec3<f32>(0.0)));
    let blurred_luma = get_luma(max(blurred_linear, vec3<f32>(0.0)));

    let safe_pixel_luma = max(pixel_luma, 0.0001);
    let safe_blurred_luma = max(blurred_luma, 0.0001);

    raised_shadows_black = raised_shadows_black_weight(sh);
    if ((sh != 0.0 || bl != 0.0) && base_look_is_camera_raw()) {
        // Lightroom's measured response by display level, applied as a
        // gain from the blurred (exposed) luminance so detail is kept.
        // Where the blur differs from the pixel by no more than its 16-bit
        // float storage rounds (≤ 0.05 %), the pixel's own luminance is
        // used: near the black point the black subtraction magnified that
        // rounding into ±3-code wobble on smooth gradients (Blacks −40 fell
        // 0.013 EV at display −6.6 EV). Detail keeps the blurred level.
        let level_ratio = safe_blurred_luma / safe_pixel_luma;
        let level_snap = smoothstep(0.001, 0.004, abs(log(level_ratio)));
        var level_luma = safe_pixel_luma * pow(level_ratio, level_snap);
        let v6 = sh > 0.0 && adjustments.global.tone_version > 5.5;
        let tonal_level = level_luma;
        // Faded in (quadratically) over Shadows 0 … +SH_V6_FADE, so raising
        // Shadows from 0 does not switch the level of Blacks' (shared) gain
        // at once.
        let ramp = clamp(sh / SH_V6_FADE, 0.0, 1.0);
        let fade = ramp * ramp;
        if (v6) {
            let wide = max(wide_luma_input_space * whites_ratio, 0.0001);
            level_luma = exp2(mix(log2(max(tonal_level, 0.0001)), log2(wide), fade));
        }
        let gain = camera_raw_shadows_blacks_gain(level_luma * exposure_gain, sh, bl);
        rgb *= gain;
        if (v6) {
            rgb *= pow(shadows_v6_texture(tonal_level, level_luma, gain, exposure_gain), fade);
        }
        raised_shadows_black = 0.0;
    } else if (sh != 0.0 || bl != 0.0) {
        let t_pixel = pow(safe_pixel_luma, 0.4545);
        let t_blurred = pow(safe_blurred_luma, 0.4545);

        let shadow_gain = select(SHADOWS_LOWER, SHADOWS_RAISE, sh > 0.0);
        let shadow_lift = sh * shadow_gain * t_pixel * pow(max(1.0 - t_pixel, 0.0), 4.5);
        let black_lift = bl * t_pixel * pow(max(1.0 - t_pixel, 0.0), 12.0);
        let lift_amount = max(shadow_lift + black_lift, 0.0);

        let t_pixel_curved = max(t_pixel + shadow_lift + black_lift, 0.0);

        let shadow_pivot = 0.2;
        let stretch_factor = 1.0 + (lift_amount * 1.3);
        let contrasted_t = shadow_pivot + (t_pixel_curved - shadow_pivot) * stretch_factor;

        let final_t = max(mix(t_pixel_curved, contrasted_t, 0.85), 0.0);
        let curved_luma = pow(final_t, 2.2);

        let luma_ratio = curved_luma / safe_pixel_luma;
        rgb *= luma_ratio;

        let detail = t_pixel / max(t_blurred, 0.0001);
        let safe_detail = clamp(detail, 0.8, 1.25);

        let noise_protection = smoothstep(0.0, 0.1, t_blurred);

        let detail_amp = 1.0 + (lift_amount * 1.2 * noise_protection);

        let enhanced_detail = pow(safe_detail, detail_amp);
        let detail_correction = enhanced_detail / safe_detail;

        let linear_correction = pow(detail_correction, 2.2);
        rgb *= linear_correction;

        if (luma_ratio > 1.0) {
            let recovered_luma = get_luma(rgb);
            let boost_amount = clamp((luma_ratio - 1.0) * 0.15, 0.0, 0.4);
            rgb = mix(rgb, vec3<f32>(recovered_luma), boost_amount);
        }
    }

    if (con != 0.0 && base_look_is_camera_raw()) {
        // Renderer value is slider / 100. Per channel alone over-shoots
        // Lightroom's saturation change (×1.76 against ×1.49 at +100), so
        // it is mixed with the same luminance change applied neutrally.
        let safe = max(rgb, vec3<f32>(0.0));
        let per_channel = cr_contrast(safe, clamp(con, -1.0, 1.0));
        let neutral = safe * (get_luma(per_channel) / max(get_luma(safe), 1e-6));
        let contrasted = mix(neutral, per_channel, CR_CONTRAST_CHANNEL_MIX);
        if (any(rgb < vec3<f32>(0.0))) {
            rgb = carry_scene(rgb, safe, contrasted);
        } else {
            rgb = contrasted;
        }
    } else if (con != 0.0) {
        let safe_rgb = max(rgb, vec3<f32>(0.0));
        let g = 2.2;
        let perceptual = pow(safe_rgb, vec3<f32>(1.0 / g));
        let clamped_perceptual = clamp(perceptual, vec3<f32>(0.0), vec3<f32>(1.0));
        // Half the inherited slope: ±100 now matches Lightroom's ±100
        // (the inherited ±50 did); notes: reference/tone-controls.md.
        var strength = pow(2.0, con * 0.625);
        if (base_look_is_standard() && con > 0.0) {
            strength = pow(2.0, con * 0.625 * STANDARD_CONTRAST_RAISE);
        }
        var curved_perceptual: vec3<f32>;
        if (base_look_is_standard()) {
            let pivot = STANDARD_CONTRAST_PIVOT;
            let condition = clamped_perceptual < vec3<f32>(pivot);
            let high_part = 1.0 - (1.0 - pivot) * pow((1.0 - clamped_perceptual) / (1.0 - pivot), vec3<f32>(strength));
            let low_part = pivot * pow(clamped_perceptual / pivot, vec3<f32>(strength));
            curved_perceptual = select(high_part, low_part, condition);
        } else {
            let condition = clamped_perceptual < vec3<f32>(0.5);
            let high_part = 1.0 - 0.5 * pow(2.0 * (1.0 - clamped_perceptual), vec3<f32>(strength));
            let low_part = 0.5 * pow(2.0 * clamped_perceptual, vec3<f32>(strength));
            curved_perceptual = select(high_part, low_part, condition);
        }
        let contrast_adjusted_rgb = pow(curved_perceptual, vec3<f32>(g));
        let mix_factor = smoothstep(vec3<f32>(1.0), vec3<f32>(1.01), safe_rgb);
        if (any(rgb < vec3<f32>(0.0))) {
            rgb = carry_scene(rgb, safe_rgb, mix(contrast_adjusted_rgb, safe_rgb, mix_factor));
        } else {
            rgb = mix(contrast_adjusted_rgb, rgb, mix_factor);
        }
    }
    return rgb;
}

// Tone version 12: `apply_tonal_adjustments` with lowered Whites of version
// 12 (`whites_v12_lower`), in its own function and compiled only where
// `WHITES_V12` is set (recipes of version 12 that lower Whites; the others
// render the same through `apply_tonal_adjustments`), so older recipes
// compile exactly as before (Metal fast math, PR #668).
fn apply_tonal_adjustments_v12(
    color: vec3<f32>,
    blurred_color_input_space: vec3<f32>,
    wide_luma_input_space: f32,
    whites_offset_log: f32,
    is_raw: u32,
    con: f32,
    sh: f32,
    wh: f32,
    bl_in: f32,
    exposure_gain: f32
) -> vec3<f32> {
    var rgb = color;

    var blurred_linear: vec3<f32>;
    if (is_raw == 1u) {
        blurred_linear = blurred_color_input_space;
    } else {
        blurred_linear = srgb_to_linear(blurred_color_input_space);
    }

    // Whites' luminance ratio at the pixel, which the blurred levels follow.
    var whites_ratio = 1.0;
    if (wh != 0.0 && base_look_is_camera_raw()) {
        // Renderer value is slider / 30.
        let amount = clamp(wh * 0.3, -1.0, 1.0);
        let negative = any(rgb < vec3<f32>(0.0));
        let floored = max(rgb, vec3<f32>(0.0));
        var whitened: vec3<f32>;
        if (amount < 0.0 && adjustments.global.tone_version > 9.5) {
            whitened = whites_v12_lower(select(rgb, floored, negative), amount, whites_offset_log);
        } else {
            whitened = cr_whites(select(rgb, floored, negative), amount);
        }
        if (negative) {
            whitened = carry_scene(rgb, floored, whitened);
        }
        let luma_before = max(get_luma(max(rgb, vec3<f32>(0.0))), 1e-6);
        let ratio = max(get_luma(max(whitened, vec3<f32>(0.0))), 0.0) / luma_before;
        rgb = whitened;
        blurred_linear *= ratio;
        whites_ratio = ratio;
    } else if (wh != 0.0) {
        // Whites moves the upper tones, as Capture One's and Lightroom's White
        // sliders do (it used to scale every tone like a white-point gain).
        // Raising reaches further down than lowering, as in both references.
        var w = wh / WHITES_SCALE;
        if (base_look_is_standard()) {
            w *= select(STANDARD_WHITES_LOWER, STANDARD_WHITES_RAISE, w > 0.0);
        }
        let t = clamp(pow(max(get_luma(max(rgb, vec3<f32>(0.0))), 0.0), 0.4545), 0.0, 1.0);
        let gain = select(WHITES_LOWER, WHITES_RAISE, w > 0.0);
        let reach = select(WHITES_REACH_LOWER, WHITES_REACH_RAISE, w > 0.0);
        // The result is (t · (1 + k · t^reach))^2.2, which turns down where
        // 1 + k · (1 + reach) · t^reach < 0: Whites below about −75 under
        // Standard darkened the tones from −0.37 EV up to white (−100: 0.09
        // scene EV, the brightest grey lower than one 0.37 EV darker). From
        // that level on the gain stays the level's, so brighter stays
        // brighter; tones below it are unchanged.
        let k = gain * w;
        var t_gain = t;
        if (k * (1.0 + reach) < -1.0) {
            t_gain = min(t, pow(-1.0 / (k * (1.0 + reach)), 1.0 / reach));
        }
        let ratio = pow(max(1.0 + k * pow(t_gain, reach), 0.05), 2.2);
        rgb *= ratio;
        blurred_linear *= ratio;
        whites_ratio = ratio;
    }

    // Version 9 lowers Blacks after the tone map (blacks_v9_black_point).
    let bl = select(bl_in, 0.0, blacks_v9_active(bl_in, is_raw));
    let pixel_luma = get_luma(max(rgb, vec3<f32>(0.0)));
    let blurred_luma = get_luma(max(blurred_linear, vec3<f32>(0.0)));

    let safe_pixel_luma = max(pixel_luma, 0.0001);
    let safe_blurred_luma = max(blurred_luma, 0.0001);

    raised_shadows_black = raised_shadows_black_weight(sh);
    if ((sh != 0.0 || bl != 0.0) && base_look_is_camera_raw()) {
        // Lightroom's measured response by display level, applied as a
        // gain from the blurred (exposed) luminance so detail is kept.
        // Where the blur differs from the pixel by no more than its 16-bit
        // float storage rounds (≤ 0.05 %), the pixel's own luminance is
        // used: near the black point the black subtraction magnified that
        // rounding into ±3-code wobble on smooth gradients (Blacks −40 fell
        // 0.013 EV at display −6.6 EV). Detail keeps the blurred level.
        let level_ratio = safe_blurred_luma / safe_pixel_luma;
        let level_snap = smoothstep(0.001, 0.004, abs(log(level_ratio)));
        var level_luma = safe_pixel_luma * pow(level_ratio, level_snap);
        let v6 = sh > 0.0 && adjustments.global.tone_version > 5.5;
        let tonal_level = level_luma;
        // Faded in (quadratically) over Shadows 0 … +SH_V6_FADE, so raising
        // Shadows from 0 does not switch the level of Blacks' (shared) gain
        // at once.
        let ramp = clamp(sh / SH_V6_FADE, 0.0, 1.0);
        let fade = ramp * ramp;
        if (v6) {
            let wide = max(wide_luma_input_space * whites_ratio, 0.0001);
            level_luma = exp2(mix(log2(max(tonal_level, 0.0001)), log2(wide), fade));
        }
        let gain = camera_raw_shadows_blacks_gain(level_luma * exposure_gain, sh, bl);
        rgb *= gain;
        if (v6) {
            rgb *= pow(shadows_v6_texture(tonal_level, level_luma, gain, exposure_gain), fade);
        }
        raised_shadows_black = 0.0;
    } else if (sh != 0.0 || bl != 0.0) {
        let t_pixel = pow(safe_pixel_luma, 0.4545);
        let t_blurred = pow(safe_blurred_luma, 0.4545);

        let shadow_gain = select(SHADOWS_LOWER, SHADOWS_RAISE, sh > 0.0);
        let shadow_lift = sh * shadow_gain * t_pixel * pow(max(1.0 - t_pixel, 0.0), 4.5);
        let black_lift = bl * t_pixel * pow(max(1.0 - t_pixel, 0.0), 12.0);
        let lift_amount = max(shadow_lift + black_lift, 0.0);

        let t_pixel_curved = max(t_pixel + shadow_lift + black_lift, 0.0);

        let shadow_pivot = 0.2;
        let stretch_factor = 1.0 + (lift_amount * 1.3);
        let contrasted_t = shadow_pivot + (t_pixel_curved - shadow_pivot) * stretch_factor;

        let final_t = max(mix(t_pixel_curved, contrasted_t, 0.85), 0.0);
        let curved_luma = pow(final_t, 2.2);

        let luma_ratio = curved_luma / safe_pixel_luma;
        rgb *= luma_ratio;

        let detail = t_pixel / max(t_blurred, 0.0001);
        let safe_detail = clamp(detail, 0.8, 1.25);

        let noise_protection = smoothstep(0.0, 0.1, t_blurred);

        let detail_amp = 1.0 + (lift_amount * 1.2 * noise_protection);

        let enhanced_detail = pow(safe_detail, detail_amp);
        let detail_correction = enhanced_detail / safe_detail;

        let linear_correction = pow(detail_correction, 2.2);
        rgb *= linear_correction;

        if (luma_ratio > 1.0) {
            let recovered_luma = get_luma(rgb);
            let boost_amount = clamp((luma_ratio - 1.0) * 0.15, 0.0, 0.4);
            rgb = mix(rgb, vec3<f32>(recovered_luma), boost_amount);
        }
    }

    if (con != 0.0 && base_look_is_camera_raw()) {
        // Renderer value is slider / 100. Per channel alone over-shoots
        // Lightroom's saturation change (×1.76 against ×1.49 at +100), so
        // it is mixed with the same luminance change applied neutrally.
        let safe = max(rgb, vec3<f32>(0.0));
        let per_channel = cr_contrast(safe, clamp(con, -1.0, 1.0));
        let neutral = safe * (get_luma(per_channel) / max(get_luma(safe), 1e-6));
        let contrasted = mix(neutral, per_channel, CR_CONTRAST_CHANNEL_MIX);
        if (any(rgb < vec3<f32>(0.0))) {
            rgb = carry_scene(rgb, safe, contrasted);
        } else {
            rgb = contrasted;
        }
    } else if (con != 0.0) {
        let safe_rgb = max(rgb, vec3<f32>(0.0));
        let g = 2.2;
        let perceptual = pow(safe_rgb, vec3<f32>(1.0 / g));
        let clamped_perceptual = clamp(perceptual, vec3<f32>(0.0), vec3<f32>(1.0));
        // Half the inherited slope: ±100 now matches Lightroom's ±100
        // (the inherited ±50 did); notes: reference/tone-controls.md.
        var strength = pow(2.0, con * 0.625);
        if (base_look_is_standard() && con > 0.0) {
            strength = pow(2.0, con * 0.625 * STANDARD_CONTRAST_RAISE);
        }
        var curved_perceptual: vec3<f32>;
        if (base_look_is_standard()) {
            let pivot = STANDARD_CONTRAST_PIVOT;
            let condition = clamped_perceptual < vec3<f32>(pivot);
            let high_part = 1.0 - (1.0 - pivot) * pow((1.0 - clamped_perceptual) / (1.0 - pivot), vec3<f32>(strength));
            let low_part = pivot * pow(clamped_perceptual / pivot, vec3<f32>(strength));
            curved_perceptual = select(high_part, low_part, condition);
        } else {
            let condition = clamped_perceptual < vec3<f32>(0.5);
            let high_part = 1.0 - 0.5 * pow(2.0 * (1.0 - clamped_perceptual), vec3<f32>(strength));
            let low_part = 0.5 * pow(2.0 * clamped_perceptual, vec3<f32>(strength));
            curved_perceptual = select(high_part, low_part, condition);
        }
        let contrast_adjusted_rgb = pow(curved_perceptual, vec3<f32>(g));
        let mix_factor = smoothstep(vec3<f32>(1.0), vec3<f32>(1.01), safe_rgb);
        if (any(rgb < vec3<f32>(0.0))) {
            rgb = carry_scene(rgb, safe_rgb, mix(contrast_adjusted_rgb, safe_rgb, mix_factor));
        } else {
            rgb = mix(contrast_adjusted_rgb, rgb, mix_factor);
        }
    }
    return rgb;
}

// Tone version 13 (notes: G02, benchmark-results/shd2-shadows-shape-
// 2026-11-08): raised Shadows lifts the midtones less and keeps the texture
// of the shadows it lifts as it is. At the same lifted shadow level as
// Capture One's Shadow, version 6's response lifted L* 40–60 by 4 L* more
// (+11 against +8 at +100) and raised the shadows' texture 20–30 % more
// (version 6's texture boost, `shadows_v6_texture`); together that read as a
// flat, over-sharpened render. The positive log gain is cut by
// SH_V13_MID_CUT where the level's display EV (before the lift) rises from
// SH_V13_MID_FROM to SH_V13_MID_TO (smoothstep; L* 40 is about −3.2 EV), so
// the darkest tones keep their lift; faded in with version 6 over Shadows 0
// … +SH_V6_FADE; Blacks' own share of a shared gain is left whole. The cut was fitted on half of 24 frames (median midtone
// change at Capture One's shadow level), the other half held out.
const SH_V13_MID_CUT: f32 = 0.4;
const SH_V13_MID_FROM: f32 = -5.5;
const SH_V13_MID_TO: f32 = -2.0;

fn shadows_v13_gain(level_luma: f32, sh: f32, bl: f32, fade: f32) -> f32 {
    let gain = camera_raw_shadows_blacks_gain(level_luma, sh, bl);
    if (sh <= 0.0) {
        return gain;
    }
    // Only Shadows' share is cut: with Blacks raised too, cutting Blacks'
    // lift as well turned tones over (+100 / +100 fell 2 × the limit).
    var blacks_log = 0.0;
    if (bl != 0.0) {
        blacks_log = log2(max(camera_raw_shadows_blacks_gain(level_luma, 0.0, bl), 1e-9));
    }
    let shadows_log = log2(max(gain, 1e-9)) - blacks_log;
    if (shadows_log <= 0.0) {
        return gain;
    }
    let display = camera_raw_level_slope(level_luma).x;
    let cut = SH_V13_MID_CUT * smoothstep(SH_V13_MID_FROM, SH_V13_MID_TO, display) * fade;
    return exp2(blacks_log + shadows_log * (1.0 - cut));
}

// Tone version 13: `apply_tonal_adjustments_v12` with raised Shadows of
// version 13 (`shadows_v13_gain`), in its own function and compiled only
// where `SHADOWS_V13` is set (recipes of version 13 that raise Shadows; the
// others render the same through the older functions), so older recipes
// compile exactly as before (Metal fast math, PR #668).
fn apply_tonal_adjustments_v13(
    color: vec3<f32>,
    blurred_color_input_space: vec3<f32>,
    wide_luma_input_space: f32,
    whites_offset_log: f32,
    is_raw: u32,
    con: f32,
    sh: f32,
    wh: f32,
    bl_in: f32,
    exposure_gain: f32
) -> vec3<f32> {
    var rgb = color;

    var blurred_linear: vec3<f32>;
    if (is_raw == 1u) {
        blurred_linear = blurred_color_input_space;
    } else {
        blurred_linear = srgb_to_linear(blurred_color_input_space);
    }

    // Whites' luminance ratio at the pixel, which the blurred levels follow.
    var whites_ratio = 1.0;
    if (wh != 0.0 && base_look_is_camera_raw()) {
        // Renderer value is slider / 30.
        let amount = clamp(wh * 0.3, -1.0, 1.0);
        let negative = any(rgb < vec3<f32>(0.0));
        let floored = max(rgb, vec3<f32>(0.0));
        var whitened: vec3<f32>;
        if (amount < 0.0 && adjustments.global.tone_version > 9.5) {
            whitened = whites_v12_lower(select(rgb, floored, negative), amount, whites_offset_log);
        } else {
            whitened = cr_whites(select(rgb, floored, negative), amount);
        }
        if (negative) {
            whitened = carry_scene(rgb, floored, whitened);
        }
        let luma_before = max(get_luma(max(rgb, vec3<f32>(0.0))), 1e-6);
        let ratio = max(get_luma(max(whitened, vec3<f32>(0.0))), 0.0) / luma_before;
        rgb = whitened;
        blurred_linear *= ratio;
        whites_ratio = ratio;
    } else if (wh != 0.0) {
        // Whites moves the upper tones, as Capture One's and Lightroom's White
        // sliders do (it used to scale every tone like a white-point gain).
        // Raising reaches further down than lowering, as in both references.
        var w = wh / WHITES_SCALE;
        if (base_look_is_standard()) {
            w *= select(STANDARD_WHITES_LOWER, STANDARD_WHITES_RAISE, w > 0.0);
        }
        let t = clamp(pow(max(get_luma(max(rgb, vec3<f32>(0.0))), 0.0), 0.4545), 0.0, 1.0);
        let gain = select(WHITES_LOWER, WHITES_RAISE, w > 0.0);
        let reach = select(WHITES_REACH_LOWER, WHITES_REACH_RAISE, w > 0.0);
        // The result is (t · (1 + k · t^reach))^2.2, which turns down where
        // 1 + k · (1 + reach) · t^reach < 0: Whites below about −75 under
        // Standard darkened the tones from −0.37 EV up to white (−100: 0.09
        // scene EV, the brightest grey lower than one 0.37 EV darker). From
        // that level on the gain stays the level's, so brighter stays
        // brighter; tones below it are unchanged.
        let k = gain * w;
        var t_gain = t;
        if (k * (1.0 + reach) < -1.0) {
            t_gain = min(t, pow(-1.0 / (k * (1.0 + reach)), 1.0 / reach));
        }
        let ratio = pow(max(1.0 + k * pow(t_gain, reach), 0.05), 2.2);
        rgb *= ratio;
        blurred_linear *= ratio;
        whites_ratio = ratio;
    }

    // Version 9 lowers Blacks after the tone map (blacks_v9_black_point).
    let bl = select(bl_in, 0.0, blacks_v9_active(bl_in, is_raw));
    let pixel_luma = get_luma(max(rgb, vec3<f32>(0.0)));
    let blurred_luma = get_luma(max(blurred_linear, vec3<f32>(0.0)));

    let safe_pixel_luma = max(pixel_luma, 0.0001);
    let safe_blurred_luma = max(blurred_luma, 0.0001);

    raised_shadows_black = raised_shadows_black_weight(sh);
    if ((sh != 0.0 || bl != 0.0) && base_look_is_camera_raw()) {
        // Lightroom's measured response by display level, applied as a
        // gain from the blurred (exposed) luminance so detail is kept.
        // Where the blur differs from the pixel by no more than its 16-bit
        // float storage rounds (≤ 0.05 %), the pixel's own luminance is
        // used: near the black point the black subtraction magnified that
        // rounding into ±3-code wobble on smooth gradients (Blacks −40 fell
        // 0.013 EV at display −6.6 EV). Detail keeps the blurred level.
        let level_ratio = safe_blurred_luma / safe_pixel_luma;
        let level_snap = smoothstep(0.001, 0.004, abs(log(level_ratio)));
        var level_luma = safe_pixel_luma * pow(level_ratio, level_snap);
        let v6 = sh > 0.0 && adjustments.global.tone_version > 5.5;
        let tonal_level = level_luma;
        // Faded in (quadratically) over Shadows 0 … +SH_V6_FADE, so raising
        // Shadows from 0 does not switch the level of Blacks' (shared) gain
        // at once.
        let ramp = clamp(sh / SH_V6_FADE, 0.0, 1.0);
        let fade = ramp * ramp;
        if (v6) {
            let wide = max(wide_luma_input_space * whites_ratio, 0.0001);
            level_luma = exp2(mix(log2(max(tonal_level, 0.0001)), log2(wide), fade));
        }
        // Version 13: no texture boost (the level stays version 6's wide
        // one), and less lift in the midtones (shadows_v13_gain).
        rgb *= shadows_v13_gain(level_luma * exposure_gain, sh, bl, fade);
        raised_shadows_black = 0.0;
    } else if (sh != 0.0 || bl != 0.0) {
        let t_pixel = pow(safe_pixel_luma, 0.4545);
        let t_blurred = pow(safe_blurred_luma, 0.4545);

        let shadow_gain = select(SHADOWS_LOWER, SHADOWS_RAISE, sh > 0.0);
        let shadow_lift = sh * shadow_gain * t_pixel * pow(max(1.0 - t_pixel, 0.0), 4.5);
        let black_lift = bl * t_pixel * pow(max(1.0 - t_pixel, 0.0), 12.0);
        let lift_amount = max(shadow_lift + black_lift, 0.0);

        let t_pixel_curved = max(t_pixel + shadow_lift + black_lift, 0.0);

        let shadow_pivot = 0.2;
        let stretch_factor = 1.0 + (lift_amount * 1.3);
        let contrasted_t = shadow_pivot + (t_pixel_curved - shadow_pivot) * stretch_factor;

        let final_t = max(mix(t_pixel_curved, contrasted_t, 0.85), 0.0);
        let curved_luma = pow(final_t, 2.2);

        let luma_ratio = curved_luma / safe_pixel_luma;
        rgb *= luma_ratio;

        let detail = t_pixel / max(t_blurred, 0.0001);
        let safe_detail = clamp(detail, 0.8, 1.25);

        let noise_protection = smoothstep(0.0, 0.1, t_blurred);

        let detail_amp = 1.0 + (lift_amount * 1.2 * noise_protection);

        let enhanced_detail = pow(safe_detail, detail_amp);
        let detail_correction = enhanced_detail / safe_detail;

        let linear_correction = pow(detail_correction, 2.2);
        rgb *= linear_correction;

        if (luma_ratio > 1.0) {
            let recovered_luma = get_luma(rgb);
            let boost_amount = clamp((luma_ratio - 1.0) * 0.15, 0.0, 0.4);
            rgb = mix(rgb, vec3<f32>(recovered_luma), boost_amount);
        }
    }

    if (con != 0.0 && base_look_is_camera_raw()) {
        // Renderer value is slider / 100. Per channel alone over-shoots
        // Lightroom's saturation change (×1.76 against ×1.49 at +100), so
        // it is mixed with the same luminance change applied neutrally.
        let safe = max(rgb, vec3<f32>(0.0));
        let per_channel = cr_contrast(safe, clamp(con, -1.0, 1.0));
        let neutral = safe * (get_luma(per_channel) / max(get_luma(safe), 1e-6));
        let contrasted = mix(neutral, per_channel, CR_CONTRAST_CHANNEL_MIX);
        if (any(rgb < vec3<f32>(0.0))) {
            rgb = carry_scene(rgb, safe, contrasted);
        } else {
            rgb = contrasted;
        }
    } else if (con != 0.0) {
        let safe_rgb = max(rgb, vec3<f32>(0.0));
        let g = 2.2;
        let perceptual = pow(safe_rgb, vec3<f32>(1.0 / g));
        let clamped_perceptual = clamp(perceptual, vec3<f32>(0.0), vec3<f32>(1.0));
        // Half the inherited slope: ±100 now matches Lightroom's ±100
        // (the inherited ±50 did); notes: reference/tone-controls.md.
        var strength = pow(2.0, con * 0.625);
        if (base_look_is_standard() && con > 0.0) {
            strength = pow(2.0, con * 0.625 * STANDARD_CONTRAST_RAISE);
        }
        var curved_perceptual: vec3<f32>;
        if (base_look_is_standard()) {
            let pivot = STANDARD_CONTRAST_PIVOT;
            let condition = clamped_perceptual < vec3<f32>(pivot);
            let high_part = 1.0 - (1.0 - pivot) * pow((1.0 - clamped_perceptual) / (1.0 - pivot), vec3<f32>(strength));
            let low_part = pivot * pow(clamped_perceptual / pivot, vec3<f32>(strength));
            curved_perceptual = select(high_part, low_part, condition);
        } else {
            let condition = clamped_perceptual < vec3<f32>(0.5);
            let high_part = 1.0 - 0.5 * pow(2.0 * (1.0 - clamped_perceptual), vec3<f32>(strength));
            let low_part = 0.5 * pow(2.0 * clamped_perceptual, vec3<f32>(strength));
            curved_perceptual = select(high_part, low_part, condition);
        }
        let contrast_adjusted_rgb = pow(curved_perceptual, vec3<f32>(g));
        let mix_factor = smoothstep(vec3<f32>(1.0), vec3<f32>(1.01), safe_rgb);
        if (any(rgb < vec3<f32>(0.0))) {
            rgb = carry_scene(rgb, safe_rgb, mix(contrast_adjusted_rgb, safe_rgb, mix_factor));
        } else {
            rgb = mix(contrast_adjusted_rgb, rgb, mix_factor);
        }
    }
    return rgb;
}

// Tone version 20: `apply_tonal_adjustments_v13` with raised Shadows' gain
// of version 20 (`shadows_v20_gain`) at the wide level from the first
// step, without version 13's move from the tonal level to it over Shadows
// 0 … +12 (the two lines that differ:
// `tone_version_20_stage_is_version_13s_but_for_the_gain` compares the
// texts; `fade` still fades in version 13's cut), in its own function and compiled only where `SHADOWS_V20` is set
// (recipes of version 20 that raise Shadows), so older recipes compile
// exactly as before. The bounds sit where the gain is applied: after
// Whites, with the level the stage uses. As a factor on the pixel before
// the stage they met Whites and the stage's level only roughly, and a 5 px
// line fell 0.08 EV with Whites +60.
fn apply_tonal_adjustments_v20(
    color: vec3<f32>,
    blurred_color_input_space: vec3<f32>,
    wide_luma_input_space: f32,
    whites_offset_log: f32,
    is_raw: u32,
    con: f32,
    sh: f32,
    wh: f32,
    bl_in: f32,
    exposure_gain: f32
) -> vec3<f32> {
    var rgb = color;

    var blurred_linear: vec3<f32>;
    if (is_raw == 1u) {
        blurred_linear = blurred_color_input_space;
    } else {
        blurred_linear = srgb_to_linear(blurred_color_input_space);
    }

    // Whites' luminance ratio at the pixel, which the blurred levels follow.
    var whites_ratio = 1.0;
    if (wh != 0.0 && base_look_is_camera_raw()) {
        // Renderer value is slider / 30.
        let amount = clamp(wh * 0.3, -1.0, 1.0);
        let negative = any(rgb < vec3<f32>(0.0));
        let floored = max(rgb, vec3<f32>(0.0));
        var whitened: vec3<f32>;
        if (amount < 0.0 && adjustments.global.tone_version > 9.5) {
            whitened = whites_v12_lower(select(rgb, floored, negative), amount, whites_offset_log);
        } else {
            whitened = cr_whites(select(rgb, floored, negative), amount);
        }
        if (negative) {
            whitened = carry_scene(rgb, floored, whitened);
        }
        let luma_before = max(get_luma(max(rgb, vec3<f32>(0.0))), 1e-6);
        let ratio = max(get_luma(max(whitened, vec3<f32>(0.0))), 0.0) / luma_before;
        rgb = whitened;
        blurred_linear *= ratio;
        whites_ratio = ratio;
    } else if (wh != 0.0) {
        // Whites moves the upper tones, as Capture One's and Lightroom's White
        // sliders do (it used to scale every tone like a white-point gain).
        // Raising reaches further down than lowering, as in both references.
        var w = wh / WHITES_SCALE;
        if (base_look_is_standard()) {
            w *= select(STANDARD_WHITES_LOWER, STANDARD_WHITES_RAISE, w > 0.0);
        }
        let t = clamp(pow(max(get_luma(max(rgb, vec3<f32>(0.0))), 0.0), 0.4545), 0.0, 1.0);
        let gain = select(WHITES_LOWER, WHITES_RAISE, w > 0.0);
        let reach = select(WHITES_REACH_LOWER, WHITES_REACH_RAISE, w > 0.0);
        // The result is (t · (1 + k · t^reach))^2.2, which turns down where
        // 1 + k · (1 + reach) · t^reach < 0: Whites below about −75 under
        // Standard darkened the tones from −0.37 EV up to white (−100: 0.09
        // scene EV, the brightest grey lower than one 0.37 EV darker). From
        // that level on the gain stays the level's, so brighter stays
        // brighter; tones below it are unchanged.
        let k = gain * w;
        var t_gain = t;
        if (k * (1.0 + reach) < -1.0) {
            t_gain = min(t, pow(-1.0 / (k * (1.0 + reach)), 1.0 / reach));
        }
        let ratio = pow(max(1.0 + k * pow(t_gain, reach), 0.05), 2.2);
        rgb *= ratio;
        blurred_linear *= ratio;
        whites_ratio = ratio;
    }

    // Version 9 lowers Blacks after the tone map (blacks_v9_black_point).
    let bl = select(bl_in, 0.0, blacks_v9_active(bl_in, is_raw));
    let pixel_luma = get_luma(max(rgb, vec3<f32>(0.0)));
    let blurred_luma = get_luma(max(blurred_linear, vec3<f32>(0.0)));

    let safe_pixel_luma = max(pixel_luma, 0.0001);
    let safe_blurred_luma = max(blurred_luma, 0.0001);

    raised_shadows_black = raised_shadows_black_weight(sh);
    if ((sh != 0.0 || bl != 0.0) && base_look_is_camera_raw()) {
        // Lightroom's measured response by display level, applied as a
        // gain from the blurred (exposed) luminance so detail is kept.
        // Where the blur differs from the pixel by no more than its 16-bit
        // float storage rounds (≤ 0.05 %), the pixel's own luminance is
        // used: near the black point the black subtraction magnified that
        // rounding into ±3-code wobble on smooth gradients (Blacks −40 fell
        // 0.013 EV at display −6.6 EV). Detail keeps the blurred level.
        let level_ratio = safe_blurred_luma / safe_pixel_luma;
        let level_snap = smoothstep(0.001, 0.004, abs(log(level_ratio)));
        var level_luma = safe_pixel_luma * pow(level_ratio, level_snap);
        let v6 = sh > 0.0 && adjustments.global.tone_version > 5.5;
        let tonal_level = level_luma;
        // Faded in (quadratically) over Shadows 0 … +SH_V6_FADE, so raising
        // Shadows from 0 does not switch the level of Blacks' (shared) gain
        // at once.
        let ramp = clamp(sh / SH_V6_FADE, 0.0, 1.0);
        let fade = ramp * ramp;
        if (v6) {
            let wide = max(wide_luma_input_space * whites_ratio, 0.0001);
            level_luma = wide;
        }
        // Version 13: no texture boost (the level stays version 6's wide
        // one), and less lift in the midtones (shadows_v13_gain).
        var gain: f32;
        if (SHADOWS_V28 && sh > 0.0 && adjustments.global.tone_version > 27.5) {
            gain = shadows_v28_gain(level_luma * exposure_gain, tonal_level * exposure_gain, safe_pixel_luma, sh, bl, fade);
        } else {
            gain = shadows_v20_gain(level_luma * exposure_gain, tonal_level * exposure_gain, safe_pixel_luma, sh, bl, fade);
        }
        // Apart from the line above, so pipelines without ANCHOR_V23
        // compile the code they always had.
        if (ANCHOR_V23 && adjustments.global.tone_version > 22.5) {
            gain = shadows_v23_gain(gain, level_luma * exposure_gain, tonal_level * exposure_gain, safe_pixel_luma, sh, bl);
        }
        // Apart from the lines above, so pipelines without
        // SHADOWS_EXPOSURE_V26 compile the code they always had.
        if (SHADOWS_EXPOSURE_V26 && sh > 0.0 && exposure_gain < 1.0 && adjustments.global.tone_version > 25.5) {
            gain = shadows_v26_exposure(gain, tonal_level * exposure_gain, bl, exposure_gain);
        }
        rgb *= gain;
        raised_shadows_black = 0.0;
    } else if (sh != 0.0 || bl != 0.0) {
        let t_pixel = pow(safe_pixel_luma, 0.4545);
        let t_blurred = pow(safe_blurred_luma, 0.4545);

        let shadow_gain = select(SHADOWS_LOWER, SHADOWS_RAISE, sh > 0.0);
        let shadow_lift = sh * shadow_gain * t_pixel * pow(max(1.0 - t_pixel, 0.0), 4.5);
        let black_lift = bl * t_pixel * pow(max(1.0 - t_pixel, 0.0), 12.0);
        let lift_amount = max(shadow_lift + black_lift, 0.0);

        let t_pixel_curved = max(t_pixel + shadow_lift + black_lift, 0.0);

        let shadow_pivot = 0.2;
        let stretch_factor = 1.0 + (lift_amount * 1.3);
        let contrasted_t = shadow_pivot + (t_pixel_curved - shadow_pivot) * stretch_factor;

        let final_t = max(mix(t_pixel_curved, contrasted_t, 0.85), 0.0);
        let curved_luma = pow(final_t, 2.2);

        let luma_ratio = curved_luma / safe_pixel_luma;
        rgb *= luma_ratio;

        let detail = t_pixel / max(t_blurred, 0.0001);
        let safe_detail = clamp(detail, 0.8, 1.25);

        let noise_protection = smoothstep(0.0, 0.1, t_blurred);

        let detail_amp = 1.0 + (lift_amount * 1.2 * noise_protection);

        let enhanced_detail = pow(safe_detail, detail_amp);
        let detail_correction = enhanced_detail / safe_detail;

        let linear_correction = pow(detail_correction, 2.2);
        rgb *= linear_correction;

        if (luma_ratio > 1.0) {
            let recovered_luma = get_luma(rgb);
            let boost_amount = clamp((luma_ratio - 1.0) * 0.15, 0.0, 0.4);
            rgb = mix(rgb, vec3<f32>(recovered_luma), boost_amount);
        }
    }

    if (con != 0.0 && base_look_is_camera_raw()) {
        // Renderer value is slider / 100. Per channel alone over-shoots
        // Lightroom's saturation change (×1.76 against ×1.49 at +100), so
        // it is mixed with the same luminance change applied neutrally.
        let safe = max(rgb, vec3<f32>(0.0));
        let per_channel = cr_contrast(safe, clamp(con, -1.0, 1.0));
        let neutral = safe * (get_luma(per_channel) / max(get_luma(safe), 1e-6));
        let contrasted = mix(neutral, per_channel, CR_CONTRAST_CHANNEL_MIX);
        if (any(rgb < vec3<f32>(0.0))) {
            rgb = carry_scene(rgb, safe, contrasted);
        } else {
            rgb = contrasted;
        }
    } else if (con != 0.0) {
        let safe_rgb = max(rgb, vec3<f32>(0.0));
        let g = 2.2;
        let perceptual = pow(safe_rgb, vec3<f32>(1.0 / g));
        let clamped_perceptual = clamp(perceptual, vec3<f32>(0.0), vec3<f32>(1.0));
        // Half the inherited slope: ±100 now matches Lightroom's ±100
        // (the inherited ±50 did); notes: reference/tone-controls.md.
        var strength = pow(2.0, con * 0.625);
        if (base_look_is_standard() && con > 0.0) {
            strength = pow(2.0, con * 0.625 * STANDARD_CONTRAST_RAISE);
        }
        var curved_perceptual: vec3<f32>;
        if (base_look_is_standard()) {
            let pivot = STANDARD_CONTRAST_PIVOT;
            let condition = clamped_perceptual < vec3<f32>(pivot);
            let high_part = 1.0 - (1.0 - pivot) * pow((1.0 - clamped_perceptual) / (1.0 - pivot), vec3<f32>(strength));
            let low_part = pivot * pow(clamped_perceptual / pivot, vec3<f32>(strength));
            curved_perceptual = select(high_part, low_part, condition);
        } else {
            let condition = clamped_perceptual < vec3<f32>(0.5);
            let high_part = 1.0 - 0.5 * pow(2.0 * (1.0 - clamped_perceptual), vec3<f32>(strength));
            let low_part = 0.5 * pow(2.0 * clamped_perceptual, vec3<f32>(strength));
            curved_perceptual = select(high_part, low_part, condition);
        }
        let contrast_adjusted_rgb = pow(curved_perceptual, vec3<f32>(g));
        let mix_factor = smoothstep(vec3<f32>(1.0), vec3<f32>(1.01), safe_rgb);
        if (any(rgb < vec3<f32>(0.0))) {
            rgb = carry_scene(rgb, safe_rgb, mix(contrast_adjusted_rgb, safe_rgb, mix_factor));
        } else {
            rgb = mix(contrast_adjusted_rgb, rgb, mix_factor);
        }
    }
    return rgb;
}

// EV by which lowering Highlights (tone version 3) treats the frame as
// brighter at −100: 0 on frames of daylight key or without a measured key,
// at most HL_V3_SHIFT_MAX; faded out as the 90th percentile falls from 2 EV
// over the black point to it (none at or below it). Tone version 4 adds a
// negative shift on frames of bright key (at most HL_V4_BRIGHT_MAX EV).
// Version 7 caps the dark shift (HL_V7_*) where `capped`; the local base's
// range keeps following the uncapped one (see apply_highlights_adjustment).
fn hl_v3_shift(capped: bool) -> f32 {
    let key = adjustments.global.image_key;
    let median = adjustments.global.image_key_median;
    if (key <= 0.0 || median <= 0.0) {
        return 0.0;
    }
    let offset = adjustments.global.baseline_exposure - log2(CAMERA_RAW_BLACK_NEUTRAL);
    let k = log2(key) + offset;
    let km = log2(max(median, CR_RANGE_FLOOR)) + offset;
    let kl = log2(max(adjustments.global.image_key_low, CR_RANGE_FLOOR)) + offset;
    let d = HL_V3_SHIFT0 - HL_V3_MEDIAN_SLOPE * km - HL_V3_KEY_SLOPE * k - HL_V3_LOW_SLOPE * kl;
    var dark = clamp(d, 0.0, HL_V3_SHIFT_MAX) * smoothstep(HL_V3_BLACK_K0, HL_V3_BLACK_K1, k);
    if (capped && adjustments.global.tone_version > 6.5) {
        let cap = HL_V7_SHIFT0 - HL_V7_KEY_SLOPE * k - HL_V7_MEDIAN_SLOPE * km;
        dark = min(dark, clamp(cap, 0.0, HL_V3_SHIFT_MAX));
    }
    if (adjustments.global.tone_version < 3.5) {
        return dark;
    }
    let bright = HL_V4_BRIGHT0 - HL_V4_BRIGHT_MEDIAN_SLOPE * km - HL_V4_BRIGHT_LOW_SLOPE * kl;
    return dark + clamp(bright, -HL_V4_BRIGHT_MAX, 0.0);
}

fn apply_highlights_adjustment(
    color_in: vec3<f32>,
    coords_i: vec2<i32>,
    scale: f32,
    is_raw: u32,
    highlights_adj: f32
) -> vec3<f32> {
    if (abs(highlights_adj) < 0.001) {
        return color_in;
    }

    let pixel_luma = get_luma(max(color_in, vec3<f32>(0.0)));
    if (pixel_luma < 0.0001) {
        return color_in;
    }

    let standard_look = base_look_is_standard();
    let v2 = highlights_adj < 0.0 && adjustments.global.tone_version > 1.5 && base_look_is_camera_raw();
    var l_pivot = select(0.10, STANDARD_HIGHLIGHTS_PIVOT, standard_look);
    var lower_gain = select(STANDARD_HIGHLIGHTS_LOWER, CR_HIGHLIGHTS_LOWER, base_look_is_camera_raw());
    // Version 2 works in units of the look's exposure (baseline applied),
    // so the response sits at the same display levels on every camera.
    var hl_unit = 1.0;
    // Version 3: dark frames shift the response down and compress harder
    // (EV of shift, faded in towards −100). Version 4's negative shift on
    // bright frames compresses more gently but keeps the pivot and the
    // blend width (`pivot_unit`), so the upper midtones still darken a
    // little, as in Camera Raw.
    var key_shift = 0.0;
    // Version 7 caps how far version 3 compresses dark frames, but the
    // local base's range narrows as version 6's did (by the uncapped
    // shift): with the wide range back, broad lights of a lit night frame
    // ended up to 4.6 L* darker than the tones just below them.
    var range_shift = 0.0;
    var pivot_unit = 1.0;
    if (v2) {
        if (adjustments.global.tone_version > 2.5) {
            let fade = pow(min(-highlights_adj / HL_K100, 1.0), HL_V3_AMOUNT_EXPONENT);
            key_shift = hl_v3_shift(true) * fade;
            range_shift = hl_v3_shift(false) * fade;
        }
        hl_unit = exp2(adjustments.global.baseline_exposure + key_shift);
        pivot_unit = exp2(adjustments.global.baseline_exposure + max(key_shift, 0.0));
        l_pivot = HL_V2_PIVOT / pivot_unit;
        lower_gain = HL_V2_LOWER * exp2(HL_V3_GAIN * key_shift);
    }
    let highlights_gain = select(
        1.0,
        select(STANDARD_HIGHLIGHTS_RAISE, lower_gain, highlights_adj < 0.0),
        standard_look
    );
    if (pixel_luma <= l_pivot) {
        return color_in;
    }

    let dims = vec2<i32>(input_dims());
    let max_idx = dims - vec2<i32>(1);

    var center_tex = load_input(clamp(coords_i, vec2<i32>(0), max_idx)).rgb;
    if (is_raw == 0u) {
        center_tex = srgb_to_linear(center_tex);
    }
    let center_tex_luma = max(get_luma(center_tex), 1e-4);

    let r_inner = max(1, i32(round(3.5 * scale)));
    let r_outer = max(2, i32(round(7.5 * scale)));
    let r_diag  = max(1, i32(round(f32(r_outer) * 0.7071)));

    let offsets = array<vec2<i32>, 12>(
        vec2<i32>( r_inner,        0), vec2<i32>(-r_inner,        0),
        vec2<i32>(       0,  r_inner), vec2<i32>(       0, -r_inner),
        vec2<i32>( r_outer,        0), vec2<i32>(-r_outer,        0),
        vec2<i32>(       0,  r_outer), vec2<i32>(       0, -r_outer),
        vec2<i32>(  r_diag,   r_diag), vec2<i32>( -r_diag,   r_diag),
        vec2<i32>(  r_diag,  -r_diag), vec2<i32>( -r_diag,  -r_diag)
    );

    let spatial_weights = array<f32, 12>(
        0.85, 0.85, 0.85, 0.85,
        0.50, 0.50, 0.50, 0.50,
        0.50, 0.50, 0.50, 0.50
    );

    // Version 3 narrows it as it compresses harder: rim pixels below a
    // bright plateau otherwise took a base pulled down by the rim, and the
    // detail lift on that turned tones over across the edge (a light rim
    // inside a darker band, 0.1 EV on a clipped disc).
    let v5 = v2 && adjustments.global.tone_version > 4.5;
    // Version 5: a wider range lets the base carry mid-scale structure
    // (clouds, lit walls), so lowering it keeps their detail as Camera Raw
    // and Capture One do; faded back to the narrow range as version 3
    // compresses harder on dark frames, where a wide base turned rim tones over.
    let range_factor = select(0.22, mix(0.22, HL_V5_RANGE, exp2(-HL_V5_DARK * max(range_shift, 0.0))), v5);
    let range_tol = max(pixel_luma * range_factor, 0.03) * exp2(-HL_V3_RANGE * max(range_shift, 0.0));
    let inv_two_range_sq = 1.0 / (2.0 * range_tol * range_tol);

    var sum_luma: f32 = pixel_luma;
    var sum_w: f32 = 1.0;
    var brightest_neighbour: f32 = 0.0;
    var flat_weight: f32 = 0.0;

    for (var i = 0u; i < 12u; i = i + 1u) {
        let coord = clamp(coords_i + offsets[i], vec2<i32>(0), max_idx);
        var s_rgb = load_input(coord).rgb;
        if (is_raw == 0u) {
            s_rgb = srgb_to_linear(s_rgb);
        }
        let s_luma_raw = max(get_luma(s_rgb), 0.0);
        let s_luma = pixel_luma * (s_luma_raw / center_tex_luma);

        brightest_neighbour = max(brightest_neighbour, s_luma);
        let relative = (s_luma - pixel_luma) / (pixel_luma * 0.02);
        flat_weight += exp(-relative * relative) * spatial_weights[i];
        let diff = abs(s_luma - pixel_luma);
        let w = exp(- (diff * diff) * inv_two_range_sq) * spatial_weights[i];

        sum_luma += s_luma * w;
        sum_w += w;
    }

    let luma_base = sum_luma / sum_w;
    let detail_ratio = pixel_luma / max(luma_base, 1e-4);

    let safe_detail = clamp(detail_ratio, 0.65, 1.55);

    let log_detail = log2(safe_detail);
    let soft_log_detail = log_detail / (1.0 + abs(log_detail) * 0.40);

    var target_luma: f32 = pixel_luma;

    if (highlights_adj < 0.0) {
        var k = -highlights_adj;
        if (v2) {
            k = HL_K100 * pow(k / HL_K100, HL_V2_AMOUNT_EXPONENT);
        }
        let delta_base = max(luma_base - l_pivot, 0.0);

        let compression_strength = k * 2.2 * highlights_gain;
        var shape = select(0.35, CR_HIGHLIGHTS_SHAPE, base_look_is_camera_raw());
        if (v2) {
            shape = HL_V2_SHAPE;
        }
        let compressed_delta = delta_base / (1.0 + compression_strength * (delta_base * hl_unit / (1.0 + delta_base * hl_unit * shape)));
        let target_base = l_pivot + compressed_delta;

        // Version 2 restores bright detail more (cloud structure, as in
        // Capture One and Camera Raw), dark detail as before: raising that
        // too darkened the surround next to bright edges (a dark rim).
        let restoration_gain = 1.0 + k * select(0.55, HL_V2_RESTORE, v2 && soft_log_detail > 0.0);
        let recovered_detail = exp2(soft_log_detail * restoration_gain);

        var recovered_target = target_base * recovered_detail;
        // Flat bright areas next to a darker surround: the local base sits
        // below the area's level there, which lifted its edge into a bright
        // ring up to 2.8 % (0.04 EV) above the inside of clipped plateaus.
        // Where many neighbours share the pixel's level (within about 2 %),
        // the lift is limited to the pixel's own compressed level unless it
        // is a peak over all of them; texture keeps its lift.
        let delta_pixel = pixel_luma - l_pivot;
        let target_pixel = l_pivot + delta_pixel / (1.0 + compression_strength * (delta_pixel * hl_unit / (1.0 + delta_pixel * hl_unit * shape)));
        let peak = max(pixel_luma / max(brightest_neighbour, 1e-4), 1.0);
        let capped = min(recovered_target, max(target_pixel * pow(peak, restoration_gain), target_base));
        // 7.4: the sum of the spatial weights.
        let flatness = smoothstep(0.15, 0.35, flat_weight / 7.4);
        recovered_target = mix(recovered_target, capped, flatness);

        var blend_width = select(0.35, CR_HIGHLIGHTS_BLEND, base_look_is_camera_raw());
        if (v2) {
            // Narrower as version 3 compresses harder: blending the
            // untouched level into a far lower target over the v2 width
            // turned tones over (a dark band inside bright edges).
            blend_width = HL_V2_BLEND * exp2(-HL_V3_BLEND * max(key_shift, 0.0)) / pivot_unit;
        }
        let blend = smoothstep(l_pivot, l_pivot + blend_width, pixel_luma);
        target_luma = mix(pixel_luma, recovered_target, blend);

    } else {
        let boost = highlights_adj * 0.70 * highlights_gain;
        let delta_base = max(luma_base - l_pivot, 0.0);
        let boosted_delta = delta_base * (1.0 + boost / (1.0 + delta_base * 0.25));
        let target_base = l_pivot + boosted_delta;

        let detail_boost = exp2(soft_log_detail * (1.0 + highlights_adj * 0.20));
        let boosted_target = target_base * detail_boost;

        let blend = smoothstep(l_pivot, l_pivot + 0.35, pixel_luma);
        target_luma = mix(pixel_luma, boosted_target, blend);
    }

    let luma_ratio = target_luma / pixel_luma;
    var final_color = color_in * luma_ratio;

    // Compressed highlights lose colour as in Capture One: pixels brought
    // down from above white keep only part of their chroma (their colour
    // there is largely reconstructed from clipped channels).
    let blowout_start = select(1.0, CR_HIGHLIGHTS_DESAT_START, base_look_is_camera_raw());
    if (highlights_adj < 0.0 && pixel_luma > blowout_start) {
        let blowout_end = select(3.5, CR_HIGHLIGHTS_DESAT_END, base_look_is_camera_raw());
        let blowout_gain = select(0.40, CR_HIGHLIGHTS_DESAT, base_look_is_camera_raw());
        let blowout = smoothstep(blowout_start, blowout_end, pixel_luma) * (-highlights_adj) * blowout_gain;
        final_color = mix(final_color, vec3<f32>(target_luma), blowout);
    }

    return final_color;
}


// Version 14 of lowered Highlights (`HIGHLIGHTS_V14`): as
// `apply_highlights_adjustment`, and the local base's neighbours are
// also weighted by a Gaussian of their distance in log luminance to the
// pixel (σ `HL_V14_LOG_RANGE` EV), as lowered Whites' ring base is
// (`WHITES_V10_RANGE`). Its own function so that older versions compile
// as before.
const HL_V14_LOG_RANGE: f32 = 1.2;
const HL_V14_INV_TWO_LOG_RANGE_SQ: f32 = 1.0 / (2.0 * HL_V14_LOG_RANGE * HL_V14_LOG_RANGE);

// Tone version 23 (notes: G05, benchmark-results/hsb1-2026-11-24): lowered
// Highlights' result gets a per-pixel anchor term, as raised Shadows' does
// (`shadows_v23_gain`). Version 14 pulls a bright pixel by its local base,
// so broad bright areas (clouds, lit walls) lose part of their texture: at
// Highlights −100 the slider atlas's bright detail (L* > 66, at equal
// effect) was 0.07–0.10 below Capture One's. Version 23 gives back
// HL_V23_ANCHOR EV (times the amount) of the pull, by the pixel's own log
// luminance: nothing up to the tone the look shows at HL_V23_FROM EV (about
// L* 50), rising smoothly to all of it at white, so the brightest pixels
// keep their contrast against the tones just below them; version 14's pull
// is HL_V23_LEVEL times as strong in log, so the brightest quarter comes
// down about as far as before. The term rises with the pixel. Chosen on 24
// of the atlas's frames (of the anchors tried, the one with the least
// detail gap whose tone bands are no further from the references than
// version 22's, halos and noise within the atlas's floors, and
// brightest-quarter pull within 0.5 L* of version 22's) and held out on
// the other 24: bright detail 0.10 → 0.04 below Capture One's (above
// Camera Raw's at the two finer scales), the tone bands closer to both
// references (1.10 → 0.83 L* outside them), no halo or noise beyond the
// floors, brightest quarter −12.3 → −11.7 L*.
const HL_V23_ANCHOR: f32 = 0.2;
const HL_V23_FROM: f32 = -2.5;
const HL_V23_LEVEL: f32 = 1.1;

// Version 14's lowered target `target_luma` of a pixel at `pixel_luma` with
// version 23's anchor (`highlights_adj` < 0).
fn highlights_v23_target(target_luma: f32, pixel_luma: f32, highlights_adj: f32) -> f32 {
    let amount = min(-highlights_adj / HL_K100, 1.0);
    let pull = log2(max(target_luma, 1e-9) / pixel_luma);
    let start = log2(max(anchor_v23_level(HL_V23_FROM, HL_V23_FROM_SCENE, 3u), 1e-9));
    let white = log2(max(anchor_v23_level(0.0, 0.0, 4u), 1e-9));
    let x = clamp((log2(pixel_luma) - start) / max(white - start, 1e-3), 0.0, 1.0);
    // The give-back is at most half of the pull: near Highlights 0 the pull
    // (amount^1.7, `HL_V2_AMOUNT_EXPONENT`) is smaller than the linear
    // give-back, which would brighten a flat highlight. Where version 14
    // lifts (detail restored above the pixel) nothing is given back and the
    // lift is not made stronger.
    let pulled = min(HL_V23_LEVEL * pull, pull);
    let give_back = min(amount * HL_V23_ANCHOR * x * x * (3.0 - 2.0 * x), max(-0.5 * pulled, 0.0));
    return pixel_luma * exp2(pulled + give_back);
}

// Tone version 24 (notes: G02, benchmark-results/hlh1-2026-11-28): beside
// strong edges lowered Highlights takes its pull from a small base instead
// of version 14's ring. Where the ring's samples on one side lie across a
// strong edge (lit lettering on a dark ground), the edge-aware weights
// leave a one-sided base: the ring read the stroke's own fall-off towards
// its edge as detail and restored it amplified (up to ×2.2), which drew a
// darker band along the inside of every edge and a lighter outline (Exposure
// +2, Highlights −100: the band 11 L* deep inside the letters, Capture One's
// 5). The share of the ring's spatial weight whose samples lie within
// HL_V24_STEP EV of the pixel (smoothstep: a sample counts fully up to
// 1.5 EV away, not at all beyond 2.5) gives the local share: below
// HL_V24_EDGE_FROM the pixel takes the target over a base of four samples
// HL_V24_SMALL_RADIUS from it (scaled as the ring, weighted as its samples),
// which keeps fine texture but not the fall-off, blended in log luminance
// to the ring's target at a share of 1. Textured highlights (clouds, lit
// walls) differ by less than 1.5 EV within the ring and keep version 23's
// response. Chosen on the user's frame and a numpy port of this function,
// checked on the slider atlas (Highlights −100 / −50 green in every family;
// bright detail at −100 up to 0.08 lower in the coarsest band, light rim 0.3 L*
// lower), on a synthetic lettering test (`tone_version_24_highlights_no_
// rim_in_bright_shapes`: rim 5.1 → 0.1 L*) and on the artefact gate.
const HL_V24_EDGE_FROM: f32 = 0.9;
const HL_V24_STEP: vec2<f32> = vec2<f32>(1.5, 2.5);
// The ring's spatial weights' sum (4 × 0.85 + 8 × 0.5).
const HL_V24_SPATIAL_SUM: f32 = 7.4;
const HL_V24_SMALL_RADIUS: f32 = 1.5;
const HL_V24_SMALL_WEIGHT: f32 = 0.85;

// Version 14's lowered target (before the blend from the pivot) of a pixel
// at `pixel_luma` over the local base `base`, with `brightest` the brightest
// of the base's samples and `flat_share` the share of their spatial weight
// at the pixel's level (`apply_highlights_adjustment_v14`).
fn highlights_v24_recovered(
    pixel_luma: f32,
    base: f32,
    brightest: f32,
    flat_share: f32,
    target_pixel: f32,
    l_pivot: f32,
    compression_strength: f32,
    hl_unit: f32,
    shape: f32,
    k: f32
) -> f32 {
    let log_detail = log2(clamp(pixel_luma / max(base, 1e-4), 0.65, 1.55));
    let soft_log_detail = log_detail / (1.0 + abs(log_detail) * 0.40);
    let delta_base = max(base - l_pivot, 0.0);
    let target_base = l_pivot + delta_base / (1.0 + compression_strength * (delta_base * hl_unit / (1.0 + delta_base * hl_unit * shape)));
    let restoration_gain = 1.0 + k * select(0.55, HL_V2_RESTORE, soft_log_detail > 0.0);
    // Below its small base a pixel keeps at least its own compressed level:
    // beside a strong edge the four samples are one-sided (an edge's soft
    // foot reads as darker than the transition pixel next to it), and
    // restoring that as dark detail drew a dark line at the foot of bright
    // bars.
    let recovered = max(target_base * exp2(soft_log_detail * restoration_gain), min(target_pixel, target_base));
    let peak = max(pixel_luma / max(brightest, 1e-4), 1.0);
    let capped = min(recovered, max(target_pixel * pow(peak, restoration_gain), target_base));
    return mix(recovered, capped, smoothstep(0.15, 0.35, flat_share));
}

// A positive key shift adds compression for a dark capture. Retire that
// boost as the exposed median rises through the stop below middle grey.
// Where the frame stays dark, bright islands still need the full pull.
// Use the capped shift for both decisions so the local range follows it.
fn lifted_midtone_weight(shift: f32, ev: f32) -> f32 {
    let median = adjustments.global.image_key_median * exp2(adjustments.global.baseline_exposure + ev);
    let raised = smoothstep(0.09, 0.18, median);
    // Only soften the onset below a sixteenth of a stop. A small blend
    // weight can still release substantial compression on a dark frame.
    // Measure the key change in EV before fading it, so those lifts stay
    // intact as the scene gets brighter.
    let weight = smoothstep(0.0, 1.0, ev * max(shift, 0.0) * raised);
    let released = shift - exposed_highlight_shift(shift, ev, weight);
    // Fade on squared displacement so the first derivative stays small
    // across the start of the transition, where series noise dominates.
    let threshold = 1.0 / 16.0;
    return weight * smoothstep(0.0, threshold * threshold, released * released);
}

fn exposed_highlight_shift(shift: f32, ev: f32, weight: f32) -> f32 {
    let exposed = max(-HL_V4_BRIGHT_MAX, min(shift - 0.5 * ev, -0.25 * ev));
    return mix(shift, exposed, weight);
}

// Above the knee, approach knee + span continuously with unit initial
// slope. Per-channel roll-off keeps a strong colour from darkening its
// neighbours in the other channels.
fn highlight_shoulder(rgb: vec3<f32>, knee: f32, span: f32, amount: f32) -> vec3<f32> {
    let d = max(rgb - knee, vec3<f32>(0.0));
    let u = d / span;
    let rolled = min(rgb, vec3<f32>(knee)) + d / sqrt(1.0 + u * u);
    return mix(rgb, rolled, amount);
}

fn apply_highlights_adjustment_v14(
    color_in: vec3<f32>,
    coords_i: vec2<i32>,
    scale: f32,
    is_raw: u32,
    highlights_adj: f32,
    lifted_ev: f32,
    lift_weight: f32,
    shoulder_amount: f32
) -> vec3<f32> {
    if (abs(highlights_adj) < 0.001) {
        return color_in;
    }

    let pixel_luma = get_luma(max(color_in, vec3<f32>(0.0)));
    if (pixel_luma < 0.0001) {
        return color_in;
    }

    let standard_look = base_look_is_standard();
    let v2 = highlights_adj < 0.0 && adjustments.global.tone_version > 1.5 && base_look_is_camera_raw();
    var l_pivot = select(0.10, STANDARD_HIGHLIGHTS_PIVOT, standard_look);
    var lower_gain = select(STANDARD_HIGHLIGHTS_LOWER, CR_HIGHLIGHTS_LOWER, base_look_is_camera_raw());
    // Version 2 works in units of the look's exposure (baseline applied),
    // so the response sits at the same display levels on every camera.
    var hl_unit = 1.0;
    // Version 3: dark frames shift the response down and compress harder
    // (EV of shift, faded in towards −100). Version 4's negative shift on
    // bright frames compresses more gently but keeps the pivot and the
    // blend width (`pivot_unit`), so the upper midtones still darken a
    // little, as in Camera Raw.
    var key_shift = 0.0;
    // Version 7 caps how far version 3 compresses dark frames, but the
    // local base's range narrows as version 6's did (by the uncapped
    // shift): with the wide range back, broad lights of a lit night frame
    // ended up to 4.6 L* darker than the tones just below them.
    var range_shift = 0.0;
    var pivot_unit = 1.0;
    if (v2) {
        if (adjustments.global.tone_version > 2.5) {
            let fade = pow(min(-highlights_adj / HL_K100, 1.0), HL_V3_AMOUNT_EXPONENT);
            key_shift = exposed_highlight_shift(hl_v3_shift(true), lifted_ev, lift_weight) * fade;
            range_shift = exposed_highlight_shift(hl_v3_shift(false), lifted_ev, lift_weight) * fade;
        }
        hl_unit = exp2(adjustments.global.baseline_exposure + key_shift);
        pivot_unit = exp2(adjustments.global.baseline_exposure + max(key_shift, 0.0));
        l_pivot = HL_V2_PIVOT / pivot_unit;
        lower_gain = HL_V2_LOWER * exp2(HL_V3_GAIN * key_shift);
    }
    let highlights_gain = select(
        1.0,
        select(STANDARD_HIGHLIGHTS_RAISE, lower_gain, highlights_adj < 0.0),
        standard_look
    );
    if (pixel_luma <= l_pivot) {
        return color_in;
    }

    let dims = vec2<i32>(input_dims());
    let max_idx = dims - vec2<i32>(1);

    var center_tex = load_input(clamp(coords_i, vec2<i32>(0), max_idx)).rgb;
    if (is_raw == 0u) {
        center_tex = srgb_to_linear(center_tex);
    }
    let center_tex_luma = max(get_luma(center_tex), 1e-4);

    let r_inner = max(1, i32(round(3.5 * scale)));
    let r_outer = max(2, i32(round(7.5 * scale)));
    let r_diag  = max(1, i32(round(f32(r_outer) * 0.7071)));

    let offsets = array<vec2<i32>, 12>(
        vec2<i32>( r_inner,        0), vec2<i32>(-r_inner,        0),
        vec2<i32>(       0,  r_inner), vec2<i32>(       0, -r_inner),
        vec2<i32>( r_outer,        0), vec2<i32>(-r_outer,        0),
        vec2<i32>(       0,  r_outer), vec2<i32>(       0, -r_outer),
        vec2<i32>(  r_diag,   r_diag), vec2<i32>( -r_diag,   r_diag),
        vec2<i32>(  r_diag,  -r_diag), vec2<i32>( -r_diag,  -r_diag)
    );

    let spatial_weights = array<f32, 12>(
        0.85, 0.85, 0.85, 0.85,
        0.50, 0.50, 0.50, 0.50,
        0.50, 0.50, 0.50, 0.50
    );

    // Version 3 narrows it as it compresses harder: rim pixels below a
    // bright plateau otherwise took a base pulled down by the rim, and the
    // detail lift on that turned tones over across the edge (a light rim
    // inside a darker band, 0.1 EV on a clipped disc).
    let v5 = v2 && adjustments.global.tone_version > 4.5;
    // Version 5: a wider range lets the base carry mid-scale structure
    // (clouds, lit walls), so lowering it keeps their detail as Camera Raw
    // and Capture One do; faded back to the narrow range as version 3
    // compresses harder on dark frames, where a wide base turned rim tones over.
    let range_factor = select(0.22, mix(0.22, HL_V5_RANGE, exp2(-HL_V5_DARK * max(range_shift, 0.0))), v5);
    let range_tol = max(pixel_luma * range_factor, 0.03) * exp2(-HL_V3_RANGE * max(range_shift, 0.0));
    let inv_two_range_sq = 1.0 / (2.0 * range_tol * range_tol);

    var sum_luma: f32 = pixel_luma;
    var sum_w: f32 = 1.0;
    var brightest_neighbour: f32 = 0.0;
    var flat_weight: f32 = 0.0;
    // Version 24: the spatial weight of the samples within HL_V24_STEP of
    // the pixel (HL_V24_SPATIAL_SUM away from strong edges), counted only
    // where version 24 lowers Highlights.
    let v24 = HIGHLIGHTS_V24 && highlights_adj < 0.0 && v2 && adjustments.global.tone_version > 23.5;
    var edge_keep: f32 = 0.0;
    var log_base_offset = 0.0;
    var log_base_weight = 1.0;

    for (var i = 0u; i < 12u; i = i + 1u) {
        let coord = clamp(coords_i + offsets[i], vec2<i32>(0), max_idx);
        var s_rgb = load_input(coord).rgb;
        if (is_raw == 0u) {
            s_rgb = srgb_to_linear(s_rgb);
        }
        let s_luma_raw = max(get_luma(s_rgb), 0.0);
        let s_luma = pixel_luma * (s_luma_raw / center_tex_luma);

        brightest_neighbour = max(brightest_neighbour, s_luma);
        let relative = (s_luma - pixel_luma) / (pixel_luma * 0.02);
        flat_weight += exp(-relative * relative) * spatial_weights[i];
        let diff = abs(s_luma - pixel_luma);
        var w = exp(- (diff * diff) * inv_two_range_sq) * spatial_weights[i];
        // Version 14: edge-aware in log luminance too, so a neighbour across
        // a strong edge (≥ 30 L*, well over an EV) hardly pulls the base;
        // with the wide linear range of version 5 alone, a dark surround
        // pulled the base of the bright side's pixels down and the detail
        // lift turned their edge into a light rim.
        if (v5) {
            let log_diff = log2(max(s_luma, 1e-6) / pixel_luma);
            w *= exp(-(log_diff * log_diff) * HL_V14_INV_TWO_LOG_RANGE_SQ);
            if (shoulder_amount > 0.0) {
                // Log of exposed neighbour minus log of exposed centre.
                // Keep both sides symmetric in EV. Reject samples across
                // edges rather than restoring the edge as bright detail.
                let support = 1.0 - smoothstep(HL_V24_STEP.x, HL_V24_STEP.y, abs(log_diff));
                let range_w = spatial_weights[i] * support * exp(-log_diff * log_diff * HL_V14_INV_TWO_LOG_RANGE_SQ);
                log_base_offset += range_w * log_diff;
                log_base_weight += range_w;
            }
            if (v24) {
                edge_keep += (1.0 - smoothstep(HL_V24_STEP.x, HL_V24_STEP.y, abs(log_diff))) * spatial_weights[i];
            }
        }

        sum_luma += s_luma * w;
        sum_w += w;
    }

    let luma_base = sum_luma / sum_w;
    let detail_ratio = pixel_luma / max(luma_base, 1e-4);

    let safe_detail = clamp(detail_ratio, 0.65, 1.55);

    let log_detail = log2(safe_detail);
    let soft_log_detail = log_detail / (1.0 + abs(log_detail) * 0.40);

    // Version 24: the ring's share of the target (1 away from strong edges:
    // the small base is then neither read nor used), and a small base of
    // four samples HL_V24_SMALL_RADIUS from the pixel (scaled as the ring),
    // weighted as the ring's.
    var local_share: f32 = 1.0;
    if (v24) {
        local_share = smoothstep(HL_V24_EDGE_FROM, 1.0, edge_keep / HL_V24_SPATIAL_SUM);
    }
    var small_base: f32 = pixel_luma;
    var small_brightest: f32 = 0.0;
    var small_flat: f32 = 0.0;
    if (HIGHLIGHTS_V24 && local_share < 1.0) {
        let r_small = max(1, i32(round(HL_V24_SMALL_RADIUS * scale)));
        var small_sum: f32 = pixel_luma;
        var small_w: f32 = 1.0;
        for (var j = 0u; j < 4u; j = j + 1u) {
            let axis = select(vec2<i32>(0, r_small), vec2<i32>(r_small, 0), j < 2u);
            let offset = select(-axis, axis, j % 2u == 0u);
            let coord = clamp(coords_i + offset, vec2<i32>(0), max_idx);
            var s_rgb = load_input(coord).rgb;
            if (is_raw == 0u) {
                s_rgb = srgb_to_linear(s_rgb);
            }
            let s_luma = pixel_luma * (max(get_luma(s_rgb), 0.0) / center_tex_luma);
            small_brightest = max(small_brightest, s_luma);
            let relative = (s_luma - pixel_luma) / (pixel_luma * 0.02);
            small_flat += exp(-relative * relative) * HL_V24_SMALL_WEIGHT;
            let diff = abs(s_luma - pixel_luma);
            let log_diff = log2(max(s_luma, 1e-6) / pixel_luma);
            // Weighted as the ring's samples, and a sample across the strong
            // edge (as the edge test counts it) drops out: with a quarter of
            // the weight it pulled the base of the edge's dark side up, a
            // dark line one or two pixels wide beside bright bars.
            let w = exp(-(diff * diff) * inv_two_range_sq)
                * exp(-(log_diff * log_diff) * HL_V14_INV_TWO_LOG_RANGE_SQ)
                * (1.0 - smoothstep(HL_V24_STEP.x, HL_V24_STEP.y, abs(log_diff)))
                * HL_V24_SMALL_WEIGHT;
            small_sum += s_luma * w;
            small_w += w;
        }
        small_base = small_sum / small_w;
    }

    var target_luma: f32 = pixel_luma;
    var small_target_luma: f32 = pixel_luma;

    if (highlights_adj < 0.0) {
        var k = -highlights_adj;
        if (v2) {
            k = HL_K100 * pow(k / HL_K100, HL_V2_AMOUNT_EXPONENT);
        }
        let delta_base = max(luma_base - l_pivot, 0.0);

        let compression_strength = k * 2.2 * highlights_gain;
        var shape = select(0.35, CR_HIGHLIGHTS_SHAPE, base_look_is_camera_raw());
        if (v2) {
            shape = HL_V2_SHAPE;
        }
        let compressed_delta = delta_base / (1.0 + compression_strength * (delta_base * hl_unit / (1.0 + delta_base * hl_unit * shape)));
        let target_base = l_pivot + compressed_delta;

        // Version 2 restores bright detail more (cloud structure, as in
        // Capture One and Camera Raw), dark detail as before: raising that
        // too darkened the surround next to bright edges (a dark rim).
        let restoration_gain = 1.0 + k * select(0.55, HL_V2_RESTORE, v2 && soft_log_detail > 0.0);
        let recovered_detail = exp2(soft_log_detail * restoration_gain);

        var recovered_target = target_base * recovered_detail;
        // Flat bright areas next to a darker surround: the local base sits
        // below the area's level there, which lifted its edge into a bright
        // ring up to 2.8 % (0.04 EV) above the inside of clipped plateaus.
        // Where many neighbours share the pixel's level (within about 2 %),
        // the lift is limited to the pixel's own compressed level unless it
        // is a peak over all of them; texture keeps its lift.
        let delta_pixel = pixel_luma - l_pivot;
        let target_pixel = l_pivot + delta_pixel / (1.0 + compression_strength * (delta_pixel * hl_unit / (1.0 + delta_pixel * hl_unit * shape)));
        let peak = max(pixel_luma / max(brightest_neighbour, 1e-4), 1.0);
        let capped = min(recovered_target, max(target_pixel * pow(peak, restoration_gain), target_base));
        // 7.4: the sum of the spatial weights.
        let flatness = smoothstep(0.15, 0.35, flat_weight / 7.4);
        recovered_target = mix(recovered_target, capped, flatness);

        var blend_width = select(0.35, CR_HIGHLIGHTS_BLEND, base_look_is_camera_raw());
        if (v2) {
            // Narrower as version 3 compresses harder: blending the
            // untouched level into a far lower target over the v2 width
            // turned tones over (a dark band inside bright edges).
            blend_width = HL_V2_BLEND * exp2(-HL_V3_BLEND * max(key_shift, 0.0)) / pivot_unit;
        }
        let blend = smoothstep(l_pivot, l_pivot + blend_width, pixel_luma);
        target_luma = mix(pixel_luma, recovered_target, blend);
        if (HIGHLIGHTS_V24 && local_share < 1.0) {
            let small_recovered = highlights_v24_recovered(
                pixel_luma, small_base, small_brightest, small_flat / (4.0 * HL_V24_SMALL_WEIGHT),
                target_pixel, l_pivot, compression_strength, hl_unit, shape, k
            );
            small_target_luma = mix(pixel_luma, small_recovered, blend);
        }

    } else {
        let boost = highlights_adj * 0.70 * highlights_gain;
        let delta_base = max(luma_base - l_pivot, 0.0);
        let boosted_delta = delta_base * (1.0 + boost / (1.0 + delta_base * 0.25));
        let target_base = l_pivot + boosted_delta;

        let detail_boost = exp2(soft_log_detail * (1.0 + highlights_adj * 0.20));
        let boosted_target = target_base * detail_boost;

        let blend = smoothstep(l_pivot, l_pivot + 0.35, pixel_luma);
        target_luma = mix(pixel_luma, boosted_target, blend);
    }

    // Apart from the lines above, so pipelines without ANCHOR_V23 compile
    // the code they always had.
    if (ANCHOR_V23 && highlights_adj < 0.0 && v2 && adjustments.global.tone_version > 22.5) {
        target_luma = highlights_v23_target(target_luma, pixel_luma, highlights_adj);
        if (HIGHLIGHTS_V24 && local_share < 1.0) {
            let small_target = highlights_v23_target(small_target_luma, pixel_luma, highlights_adj);
            target_luma = small_target * pow(max(target_luma, 1e-9) / max(small_target, 1e-9), local_share);
        }
    }
    let luma_ratio = target_luma / pixel_luma;
    var final_color = color_in * luma_ratio;

    // Compressed highlights lose colour as in Capture One: pixels brought
    // down from above white keep only part of their chroma (their colour
    // there is largely reconstructed from clipped channels).
    let blowout_start = select(1.0, CR_HIGHLIGHTS_DESAT_START, base_look_is_camera_raw());
    if (highlights_adj < 0.0 && pixel_luma > blowout_start) {
        let blowout_end = select(3.5, CR_HIGHLIGHTS_DESAT_END, base_look_is_camera_raw());
        let blowout_gain = select(0.40, CR_HIGHLIGHTS_DESAT, base_look_is_camera_raw());
        let blowout = smoothstep(blowout_start, blowout_end, pixel_luma) * (-highlights_adj) * blowout_gain;
        final_color = mix(final_color, vec3<f32>(target_luma), blowout);
    }

    if (shoulder_amount > 0.0) {
        // Separate darker structure above diffuse white before rolling
        // the local base off. Multiplying it back cannot raise the peak.
        // Dampen large residuals so a step cannot turn into a dark rim.
        let gain = exp2(adjustments.global.baseline_exposure);
        let d = max(log_base_offset / log_base_weight, 0.0);
        let detail = exp2(-d * exp(-d * d) * smoothstep(1.0, 2.0, pixel_luma * gain));
        let base = final_color * gain / detail;
        // A saturated channel may already exceed the knee at the pivot.
        // Ease in from the same zero response as the early return there.
        let coverage = smoothstep(l_pivot, 2.0 * l_pivot, pixel_luma);
        final_color = highlight_shoulder(base, 0.5, 1.0, shoulder_amount * coverage) * detail / gain;
    }

    // A bright scene can already have flat whites without any dark-key
    // boost to release. Read the detail in the original input, before
    // the base look flattens it. Only restore a darker feature between
    // two brighter samples: a single bright edge must cast no shadow.
    let gain = exp2(adjustments.global.baseline_exposure);
    let scene = pixel_luma * gain;
    if (v24 && lifted_ev > 0.0 && scene > 1.0 && local_share > 0.0) {
        // Reuse the directions and inner/outer ratio at the scale of
        // Structure. Six opposing pairs, four axial and two diagonal.
        var strongest = 0.0;
        var second = 0.0;
        var descent = 0.0;
        var power = 1.0;
        var weights = 1.0;
        for (var k = 0u; k < 6u; k = k + 1u) {
            let i = select(2u * k, k + 4u, k >= 4u);
            let offset = vec2<i32>(round(vec2<f32>(offsets[i]) * (40.0 * scale / f32(r_outer))));
            let a = max(get_luma(load_input(clamp(coords_i + offset, vec2<i32>(0), max_idx)).rgb), 1e-6);
            let b = max(get_luma(load_input(clamp(coords_i - offset, vec2<i32>(0), max_idx)).rgb), 1e-6);
            let da = log2(a / center_tex_luma);
            let db = log2(b / center_tex_luma);
            let wa = 1.0 - smoothstep(HL_V24_STEP.x, HL_V24_STEP.y, abs(da));
            let wb = 1.0 - smoothstep(HL_V24_STEP.x, HL_V24_STEP.y, abs(db));
            let rise = min(da, db) * wa * wb;
            second = max(second, min(rise, strongest));
            strongest = max(strongest, rise);
            // A far side across a hard edge is background, not a
            // slope of the feature. Use the same range cut as for rises.
            descent = max(descent, -min(da * wa, db * wb));
            // Fourth-power mean favours broad lights over single peaks.
            // Beyond the range cut the weight is zero. Bound the power
            // there too so even extreme scene values remain finite.
            power += wa * exp2(4.0 * min(da, HL_V24_STEP.y)) + wb * exp2(4.0 * min(db, HL_V24_STEP.y));
            weights += wa + wb;
        }
        // A single bright pair can straddle an unrelated line. Require
        // corroboration from another pair. At a saddle, the centre is
        // also brighter than its surroundings in another direction.
        // Only the part of the rise beyond that descent is a valley.
        let support = max(second - descent, 0.0);
        let detail_ev = min(max(log2(power / weights) * 0.25, 0.0), support);
        let base = max(get_luma(final_color), 1e-6) * gain * exp2(detail_ev);
        // Roll off the brighter base and apply its gain to the pixel.
        // Equal neighbours and flat plateaus keep the original result.
        let restore = smoothstep(1.0, 4.0, scene) * local_share * smoothstep(0.0, 1.0, detail_ev)
            * clamp(-highlights_adj / HL_K100, 0.0, 1.0);
        final_color *= mix(1.0, inverseSqrt(1.0 + base * base), restore);
    }
    return final_color;
}

fn apply_linear_exposure(color_in: vec3<f32>, exposure_adj: f32) -> vec3<f32> {
    if (exposure_adj == 0.0) {
        return color_in;
    }
    return color_in * pow(2.0, exposure_adj);
}

fn apply_filmic_exposure(color_in: vec3<f32>, brightness_adj: f32) -> vec3<f32> {
    if (brightness_adj == 0.0) {
        return color_in;
    }
    const RATIONAL_CURVE_MIX: f32 = 1.0;
    const MIDTONE_STRENGTH: f32 = 1.2;
    const TOP_ANCHOR: f32 = 1.0;

    let original_luma = get_luma(color_in);
    if (abs(original_luma) < 0.00001) {
        return color_in;
    }

    let direct_adj = brightness_adj * (1.0 - RATIONAL_CURVE_MIX);
    let rational_adj = brightness_adj * RATIONAL_CURVE_MIX;
    let scale = pow(2.0, direct_adj);
    let k = pow(2.0, -rational_adj * MIDTONE_STRENGTH);
    let luma_abs = abs(original_luma);

    var shaped_luma_abs: f32;
    if (luma_abs <= TOP_ANCHOR) {
        let luma_norm = luma_abs / TOP_ANCHOR;
        let shaped_norm = luma_norm / (luma_norm + (1.0 - luma_norm) * k);
        shaped_luma_abs = shaped_norm * TOP_ANCHOR;
    } else {
        shaped_luma_abs = TOP_ANCHOR + (luma_abs - TOP_ANCHOR) * k;
    }

    let new_luma_abs = shaped_luma_abs * scale;
    let new_luma = sign(original_luma) * new_luma_abs;
    let chroma = color_in - vec3<f32>(original_luma);

    let total_luma_scale = new_luma_abs / luma_abs;
    let luma_weight = clamp(new_luma_abs, 0.0, 2.0) * 0.5;
    let dynamic_exp = mix(0.95, 0.65, luma_weight);
    let base_chroma_scale = pow(total_luma_scale, dynamic_exp);

    let highlight_rolloff = clamp((1.05 - new_luma_abs) / max(1.05 - original_luma, 1e-4), 0.0, 1.0);
    let chroma_scale = base_chroma_scale * mix(1.0, highlight_rolloff, clamp(abs(brightness_adj), 0.0, 1.0));

    return vec3<f32>(new_luma) + chroma * chroma_scale;
}

fn apply_color_calibration(color: vec3<f32>, cal: ColorCalibrationSettings) -> vec3<f32> {
    let h_r = cal.red_hue;
    let h_g = cal.green_hue;
    let h_b = cal.blue_hue;
    let r_prime = vec3<f32>(1.0 - abs(h_r), max(0.0, h_r), max(0.0, -h_r));
    let g_prime = vec3<f32>(max(0.0, -h_g), 1.0 - abs(h_g), max(0.0, h_g));
    let b_prime = vec3<f32>(max(0.0, h_b), max(0.0, -h_b), 1.0 - abs(h_b));
    let hue_matrix = mat3x3<f32>(r_prime, g_prime, b_prime);
    var c = hue_matrix * color;

    let luma = get_luma(max(vec3(0.0), c));
    let desaturated_color = vec3<f32>(luma);
    let sat_vector = c - desaturated_color;

    let color_sum = c.r + c.g + c.b;
    var masks = vec3<f32>(0.0);
    if (color_sum > 0.001) {
        masks = c / color_sum;
    }

    let total_sat_adjustment =
        masks.r * cal.red_saturation +
        masks.g * cal.green_saturation +
        masks.b * cal.blue_saturation;

    c += sat_vector * total_sat_adjustment;

    let st = cal.shadows_tint;
    if (abs(st) > 0.001) {
        let shadow_luma = get_luma(max(vec3(0.0), c));
        let mask = 1.0 - smoothstep(0.0, 0.3, shadow_luma);
        let tint_mult = vec3<f32>(1.0 + st * 0.25, 1.0 - st * 0.25, 1.0 + st * 0.25);
        c = mix(c, c * tint_mult, mask);
    }

    return c;
}

fn apply_white_balance(color: vec3<f32>, temp: f32, tnt: f32) -> vec3<f32> {
    var rgb = color;
    let temp_kelvin_mult = vec3<f32>(1.0 + temp * 0.2, 1.0 + temp * 0.05, 1.0 - temp * 0.2);
    let tint_mult = vec3<f32>(1.0 + tnt * 0.25, 1.0 - tnt * 0.25, 1.0 + tnt * 0.25);
    // Keep neutral luminance: Capture One's ±2000 K moves brightness by
    // ±0.05 EV, the unnormalised gains here by ±0.5 EV at ±100.
    let mult = temp_kelvin_mult * tint_mult;
    let inverse_luma = 1.0 / max(dot(mult, LUMA_COEFF), 0.0001);
    rgb *= mult * inverse_luma;
    return rgb;
}

// Temperature version 2 (`temperatureVersion`): the response of Capture
// One's and Camera Raw's white balance, which they apply to the camera's
// channels before the tone curve. At the same yellow shift both brighten
// when warming and darken a little when cooling, and warm along the
// daylight locus towards magenta; version 1 kept luminance and warmed
// towards green-yellow. `temp` is the slider / 25 (masks add theirs).
// Warming is compressed (t − t²/16) so +100 gives version 1's +75, the
// references' warmest setting (about −150 mired from as shot); cooling keeps
// version 1's reach (−100 about +300 mired). On version 1's gains the
// warm side adds 0.025·(t + t²) of Tint and 0.0375·t² EV, the cool side
// 0.025·t² of Tint and 0.03·t EV (fitted on half of the slider atlas'
// frames; notes: benchmark-results/atl-slider-atlas-2026-11-08). Tint
// version 2 (`tintVersion`, its own key so a Temperature-only preset never
// changes the Tint): Camera Raw's travel, ±100 reaches its ±150 (version 1
// reached −94 / +77), ×1.55 towards green and ×1.9 towards magenta (notes:
// benchmark-results/atf7-slider-travel-2026-11-08), and towards magenta it
// brightens as both references do (0.12 EV per unit, +0.23 EV at +100).
// With both at version 2 this is the response measured in the atlas; a
// slider at its version 1 contributes as in apply_white_balance.
fn apply_white_balance_v2(color: vec3<f32>, temp: f32, tint_in: f32, coupled: bool, tint_travel: bool) -> vec3<f32> {
    var tnt = tint_in;
    if (tint_travel) {
        tnt = tint_in * select(1.9, 1.55, tint_in < 0.0);
    }
    var t = temp;
    var magenta = 0.0;
    var ev = 0.0;
    if (coupled) {
        magenta = 0.025 * t * t;
        ev = 0.03 * t;
        if (t > 0.0) {
            t = select(4.0, t - t * t / 16.0, t < 8.0);
            magenta = 0.025 * (t + t * t);
            ev = 0.0375 * t * t;
        }
    }
    if (tint_travel) {
        ev += 0.12 * max(tnt, 0.0);
    }
    return apply_white_balance(color, t, tnt + magenta) * exp2(ev);
}

fn apply_creative_color(color: vec3<f32>, sat: f32, vib: f32) -> vec3<f32> {
    if (sat == 0.0 && vib == 0.0) {
        return color;
    }

    var processed = color;
    let luma = get_luma(gamut_floor(processed));

    let srgb = linear_to_srgb_extended(max(processed, vec3<f32>(0.0)));
    let hsv = rgb_to_hsv(srgb);
    let current_sat = hsv.y;
    let hue = hsv.x;

    var vib_factor: f32 = 0.0;
    if (vib != 0.0) {
        if (vib > 0.0) {
            // Rounding can put the saturation of a colour with a zero
            // channel just above 1; pow of a negative base is NaN, which
            // turned such reds grey.
            let sat_weight = pow(max(1.0 - current_sat, 0.0), 1.25);
            let skin_center = 25.0;
            let hue_dist = min(abs(hue - skin_center), 360.0 - abs(hue - skin_center));
            let is_skin = 1.0 - smoothstep(12.0, 38.0, hue_dist);
            let skin_dampener = mix(1.0, 0.50, is_skin);

            vib_factor = vib * sat_weight * skin_dampener * 1.5;
        } else {
            // Lowering affects every colour and saturated ones a little more:
            // Lightroom's Vibrance -50 removes about half the chroma (the
            // inherited weighting spared typical colours almost entirely).
            let desat_weight = 0.85 + 0.4 * smoothstep(0.0, 0.6, current_sat);
            vib_factor = vib * desat_weight;
        }
    }

    let sat_scale = max(1.0 + sat, 0.0);
    let vib_scale = max(1.0 + vib_factor, 0.0);
    let final_mult = sat_scale * vib_scale;

    processed = mix(vec3<f32>(luma), processed, final_mult);

    return gamut_floor(processed);
}

// Vibrance version 2 (`vibranceVersion`, image_processing.rs
// `VIBRANCE_VERSION`): the colour's Oklab chroma is scaled at constant hue,
// then the colour is brought back to its own luminance (Rec. 709 Y), so
// Vibrance changes neither hue nor brightness. The scale is weighted as Camera
// Raw's Vibrance is (fitted on half of the slider atlas's frames, notes:
// parity-gaps/G06-presence.md "Vibrance"): raising favours blues, purples and
// cyans over reds, oranges and skin and spares saturated colours (a Gaussian
// fall-off in chroma, wider for blues), growing faster towards +100; lowering
// cuts every colour, saturated ones less. Tables: 8 Oklab hues 0°, 45°, …,
// 315°, smoothly interpolated.
const VIBRANCE2_RAISE_50 = array<f32, 8>(0.1466, 0.1129, 0.3147, 0.3708, 0.5004, 0.4177, 0.5206, 0.4500);
const VIBRANCE2_RAISE_100 = array<f32, 8>(0.1527, 0.1127, 0.3243, 0.3859, 0.5724, 0.3990, 0.4984, 0.4326);
const VIBRANCE2_CHROMA_REACH = array<f32, 8>(0.1370, 0.1370, 0.1370, 0.1500, 0.2100, 0.2050, 0.2350, 0.2000);
const VIBRANCE2_LOWER = array<f32, 8>(1.1191, 0.9710, 0.8760, 0.9486, 0.9924, 0.9871, 0.9861, 0.9639);

fn vibrance2_at(table: array<f32, 8>, hue_deg: f32) -> f32 {
    var t = table;
    let x = hue_deg / 45.0;
    let i0 = u32(floor(x)) % 8u;
    let i1 = (i0 + 1u) % 8u;
    let f = x - floor(x);
    return mix(t[i0], t[i1], f * f * (3.0 - 2.0 * f));
}

// Version 3 (`vibranceVersion` 3): raising stops softly at the working gamut
// (ProPhoto, where `gamut_floor` clips) instead of running past it. Version 2
// scaled a dark saturated blue's chroma up to 2.5× at constant Oklab
// lightness, far below the gamut: its Rec. 709 luminance crossed zero at one
// mixing level, so the luminance restore below multiplied it up to ~150×, and
// the final clip to ProPhoto added light where it went far out — a near-white
// column at every blue-to-dark transition and noise on dark blue ×16
// (ARTG1-VIB; notes: benchmark-results/vib1-2026-11-29). Returns the scale:
// unchanged while it takes the colour less than a tenth of the way to the
// gamut's edge (along its own hue and lightness, `reach` below), easing
// towards the edge beyond (tanh; a later start left 1.6–1.9 L* rims at the
// sharpening undershoot of LED-blue edges).
fn vibrance2_in_gamut(lab: vec3<f32>, m: f32, floor: f32) -> bool {
    let p = srgb_to_prophoto(oklab_to_linear_srgb(vec3<f32>(lab.x, lab.yz * m)));
    return min(p.r, min(p.g, p.b)) >= floor;
}

// The turning points in (1, end) of a ProPhoto channel along the ray, a
// cubic in the scale m whose derivative is a m² + b m + c, appended to
// `points` from `count`.
fn vibrance2_turns(a: f32, b: f32, c: f32, end: f32, points: ptr<function, array<f32, 7>>, count: ptr<function, u32>) {
    if (abs(a) > 1.0e-12) {
        let disc = b * b - 4.0 * a * c;
        if (disc >= 0.0) {
            let root = sqrt(disc);
            for (var k = 0; k < 2; k++) {
                let m = (-b + select(-root, root, k == 1)) / (2.0 * a);
                if (m > 1.0 && m < end) {
                    (*points)[*count] = m;
                    *count += 1u;
                }
            }
        }
    } else if (abs(b) > 1.0e-12) {
        let m = -c / b;
        if (m > 1.0 && m < end) {
            (*points)[*count] = m;
            *count += 1u;
        }
    }
}

fn vibrance2_gamut_scale(lab: vec3<f32>, scale: f32, safe: vec3<f32>) -> f32 {
    let d = scale - 1.0;
    if (d <= 0.0) {
        return scale;
    }
    let knee = 0.1;
    let p0 = srgb_to_prophoto(safe);
    let floor = min(0.0, min(p0.r, min(p0.g, p0.b)));
    let end = 1.0 + d / knee;
    // Along the ray (lightness L, chroma × m) each ProPhoto channel is a cubic
    // in m: Σᵢ qᵢ (L + m kᵢ)³ over the LMS cone responses i. Between the
    // cubics' turning points every channel is monotone, so a ray inside the
    // gamut at all of them and at the end is inside throughout.
    let k = vec3<f32>(
        0.3963377774 * lab.y + 0.2158037573 * lab.z,
        -0.1055613458 * lab.y - 0.0638541728 * lab.z,
        -0.0894841775 * lab.y - 1.2914855480 * lab.z,
    );
    let q0 = srgb_to_prophoto(vec3<f32>(4.0767416621, -1.2684380046, -0.0041960863));
    let q1 = srgb_to_prophoto(vec3<f32>(-3.3077115913, 2.6097574011, -0.7034186147));
    let q2 = srgb_to_prophoto(vec3<f32>(0.2309699292, -0.3413193965, 1.7076147010));
    let qa = q0 * (k.x * k.x * k.x) + q1 * (k.y * k.y * k.y) + q2 * (k.z * k.z * k.z);
    let qb = 2.0 * lab.x * (q0 * (k.x * k.x) + q1 * (k.y * k.y) + q2 * (k.z * k.z));
    let qc = lab.x * lab.x * (q0 * k.x + q1 * k.y + q2 * k.z);
    var points: array<f32, 7>;
    var count = 0u;
    vibrance2_turns(qa.x, qb.x, qc.x, end, &points, &count);
    vibrance2_turns(qa.y, qb.y, qc.y, end, &points, &count);
    vibrance2_turns(qa.z, qb.z, qc.z, end, &points, &count);
    points[count] = end;
    count += 1u;
    // In ascending order (at most seven).
    for (var i = 1u; i < count; i++) {
        let v = points[i];
        var j = i;
        while (j > 0u && points[j - 1u] > v) {
            points[j] = points[j - 1u];
            j -= 1u;
        }
        points[j] = v;
    }
    // The ray is inside up to the last of these before the first one outside.
    var start = 1.0;
    var inside = true;
    for (var i = 0u; i < count; i++) {
        if (!vibrance2_in_gamut(lab, points[i], floor)) {
            inside = false;
            break;
        }
        start = points[i];
    }
    if (inside) {
        return scale;
    }
    // The reach: how far along the ray the colour gets before leaving the
    // gamut counts, softly: 1 + ∫ exp(−A(m)) dm with A(m) = ∫ (depth below
    // the floor) / ε, ε 1 % of the colour's largest channel. A genuine exit
    // stops it just past the edge; an excursion that only grazes the edge
    // (a tangency, or a colour on the edge turning in or out) barely counts,
    // so the reach, and the scale, change continuously with the colour (a
    // first-exit search jumped ×1.19 → ×1.47 at a tangency between hues
    // 0.01° apart). Trapezoids on 16 steps, finer near the colour; what
    // passes the edge is clipped by `gamut_floor` as before. Up to `start` the
    // ray is inside, which adds exactly its length; the steps stop where the
    // rest would add less than 10⁻⁴ of it.
    let eps = 0.01 * max(max(p0.r, max(p0.g, p0.b)), 1.0e-6);
    var area = 0.0;
    var reach = start - 1.0;
    var m0 = start;
    var g0 = 0.0;
    var e0 = 1.0;
    for (var i = 1; i <= 16; i++) {
        if (e0 < 1.0e-4) {
            break;
        }
        let t = f32(i) / 16.0;
        let m = start + (end - start) * t * t;
        let p = srgb_to_prophoto(oklab_to_linear_srgb(vec3<f32>(lab.x, lab.yz * m)));
        let g = max(floor - min(p.r, min(p.g, p.b)), 0.0) / eps;
        area += 0.5 * (g + g0) * (m - m0);
        let e = exp(-area);
        reach += 0.5 * (e + e0) * (m - m0);
        m0 = m;
        g0 = g;
        e0 = e;
    }
    if (reach <= 0.0) {
        return 1.0;
    }
    let x = d / reach;
    if (x <= knee) {
        return scale;
    }
    // tanh of a large argument is ∞/∞ on Metal (a colour at the edge has
    // reach ≈ 0): beyond 10 it is 1 in f32 anyway.
    return 1.0 + reach * (knee + (1.0 - knee) * tanh(min((x - knee) / (1.0 - knee), 10.0)));
}

fn apply_vibrance_v2(color: vec3<f32>, vib: f32) -> vec3<f32> {
    let safe = gamut_floor(color);
    let lab = linear_srgb_to_oklab(safe);
    let chroma = length(lab.yz);
    // A grey has no hue: atan2 of its rounding residue differs between
    // backends (Metal and Vulkan rendered the texture chart's greys apart).
    if (chroma < 1.0e-4) {
        return safe;
    }
    let hue = (degrees(atan2(lab.z, lab.y)) + 360.0) % 360.0;
    var scale: f32;
    if (vib > 0.0) {
        let reach = vibrance2_at(VIBRANCE2_CHROMA_REACH, hue);
        let spare = exp(-(chroma / reach) * (chroma / reach));
        let weight = mix(vibrance2_at(VIBRANCE2_RAISE_50, hue), vibrance2_at(VIBRANCE2_RAISE_100, hue), clamp(2.0 * vib - 1.0, 0.0, 1.0));
        scale = 1.0 + vib * (1.0 + 2.6000 * vib) * weight * spare;
    } else {
        let weight = mix(0.9300, 0.4700, smoothstep(0.0300, 0.1200, chroma)) * vibrance2_at(VIBRANCE2_LOWER, hue);
        scale = max(1.0 + vib * weight, 0.0);
    }
    var out = max(oklab_to_linear_srgb(vec3<f32>(lab.x, lab.yz * scale)), vec3<f32>(-1.0));
    let y1 = get_luma(out);
    if (y1 > 1.0e-6) {
        out = out * (get_luma(safe) / y1);
    }
    return out;
}

// Saturation and Vibrance of `vibranceVersion` 2: Vibrance (apply_vibrance_v2),
// then Saturation as version 1 applies it. Without Vibrance exactly version 1.
fn apply_creative_color_v2(color: vec3<f32>, sat: f32, vib: f32) -> vec3<f32> {
    if (vib == 0.0) {
        return apply_creative_color(color, sat, 0.0);
    }
    var processed = apply_vibrance_v2(color, vib);
    let luma = get_luma(gamut_floor(processed));
    processed = mix(vec3<f32>(luma), processed, max(1.0 + sat, 0.0));
    return gamut_floor(processed);
}

// Vibrance of `vibranceVersion` 3: version 2 with raising limited to the
// working gamut (`vibrance2_gamut_scale`). Its own function beside version
// 2's, which stays as it was so saved version-2 edits export as before.
fn apply_vibrance_v3(color: vec3<f32>, vib: f32) -> vec3<f32> {
    let safe = gamut_floor(color);
    let lab = linear_srgb_to_oklab(safe);
    let chroma = length(lab.yz);
    // A grey has no hue: atan2 of its rounding residue differs between
    // backends (Metal and Vulkan rendered the texture chart's greys apart).
    if (chroma < 1.0e-4) {
        return safe;
    }
    let hue = (degrees(atan2(lab.z, lab.y)) + 360.0) % 360.0;
    var scale: f32;
    if (vib > 0.0) {
        let reach = vibrance2_at(VIBRANCE2_CHROMA_REACH, hue);
        let spare = exp(-(chroma / reach) * (chroma / reach));
        let weight = mix(vibrance2_at(VIBRANCE2_RAISE_50, hue), vibrance2_at(VIBRANCE2_RAISE_100, hue), clamp(2.0 * vib - 1.0, 0.0, 1.0));
        scale = vibrance2_gamut_scale(lab, 1.0 + vib * (1.0 + 2.6000 * vib) * weight * spare, safe);
    } else {
        let weight = mix(0.9300, 0.4700, smoothstep(0.0300, 0.1200, chroma)) * vibrance2_at(VIBRANCE2_LOWER, hue);
        scale = max(1.0 + vib * weight, 0.0);
    }
    var out = max(oklab_to_linear_srgb(vec3<f32>(lab.x, lab.yz * scale)), vec3<f32>(-1.0));
    let y1 = get_luma(out);
    if (y1 > 1.0e-6) {
        out = out * (get_luma(safe) / y1);
    }
    return out;
}

// Saturation and Vibrance of `vibranceVersion` 3, as version 2's.
fn apply_creative_color_v3(color: vec3<f32>, sat: f32, vib: f32) -> vec3<f32> {
    if (vib == 0.0) {
        return apply_creative_color(color, sat, 0.0);
    }
    var processed = apply_vibrance_v3(color, vib);
    let luma = get_luma(gamut_floor(processed));
    processed = mix(vec3<f32>(luma), processed, max(1.0 + sat, 0.0));
    return gamut_floor(processed);
}

fn linear_srgb_to_oklab(c: vec3<f32>) -> vec3<f32> {
    let lms = vec3<f32>(
        0.4122214708 * c.r + 0.5363325363 * c.g + 0.0514459929 * c.b,
        0.2119034982 * c.r + 0.6806995451 * c.g + 0.1073969566 * c.b,
        0.0883024619 * c.r + 0.2817188376 * c.g + 0.6299787005 * c.b,
    );
    let l = sign(lms) * pow(abs(lms), vec3<f32>(1.0 / 3.0));
    return vec3<f32>(
        0.2104542553 * l.x + 0.7936177850 * l.y - 0.0040720468 * l.z,
        1.9779984951 * l.x - 2.4285922050 * l.y + 0.4505937099 * l.z,
        0.0259040371 * l.x + 0.7827717662 * l.y - 0.8086757660 * l.z,
    );
}

fn oklab_to_linear_srgb(lab: vec3<f32>) -> vec3<f32> {
    let l = vec3<f32>(
        lab.x + 0.3963377774 * lab.y + 0.2158037573 * lab.z,
        lab.x - 0.1055613458 * lab.y - 0.0638541728 * lab.z,
        lab.x - 0.0894841775 * lab.y - 1.2914855480 * lab.z,
    );
    let lms = l * l * l;
    return vec3<f32>(
        4.0767416621 * lms.x - 3.3077115913 * lms.y + 0.2309699292 * lms.z,
        -1.2684380046 * lms.x + 2.6097574011 * lms.y - 0.3413193965 * lms.z,
        -0.0041960863 * lms.x - 0.7034186147 * lms.y + 1.7076147010 * lms.z,
    );
}

// The colour mixer follows perceived hue, as Lightroom's channels do: colours
// are selected by Oklab hue with centres where Lightroom's eight channels act
// and adjusted in Oklab LCh (notes: reference/hsl.md). The inherited panel
// selected and rotated HSV hue of sRGB values, which misplaced orange and
// yellow and lost chroma while rotating.
const HSL_OKLAB_CENTRES = array<f32, 8>(15.0, 52.0, 105.0, 145.0, 195.0, 262.0, 305.0, 340.0);
const HSL_OKLAB_REACH = array<f32, 8>(32.0, 38.0, 50.0, 55.0, 55.0, 50.0, 40.0, 38.0);
// Renderer values: hue = slider × 0.3, saturation and luminance = slider / 100.
// Lightroom turns each channel roughly in proportion to the gap to its
// neighbours, so blue moves furthest; aqua, purple and magenta were not
// populated in the reference photograph and are interpolated.
const HSL_HUE_DEGREES = array<f32, 8>(1.0, 1.2, 1.15, 1.15, 1.5, 2.6, 1.7, 1.4);
const HSL_CHROMA_GAIN: f32 = 0.9;
const HSL_LIGHTNESS_GAIN: f32 = 0.16;

// A probe's pixel: the Oklab hue direction of linear sRGB `linear` (g, b:
// 0.5 + a / 2C, 0.5 + b / 2C) and its chroma C × 4 (r, to 0.25), alpha 0
// marking the probe (photos have alpha 1). Hue keeps the full 8 bits at any
// chroma; the readback averages directions weighted by chroma
// (src-tauri editor_preview.rs `mixer_sample`).
fn mixer_probe_pixel(linear: vec3<f32>) -> vec4<f32> {
    let lab = linear_srgb_to_oklab(linear);
    let chroma = length(lab.yz);
    let direction = select(vec2<f32>(0.0), lab.yz / chroma, chroma > 1.0e-6);
    return vec4<f32>(clamp(chroma * 4.0, 0.0, 1.0), 0.5 + 0.5 * direction, 0.0);
}

// The colour editor's probe slot: 1 for the photo's ranges, 2 + i for mask
// layer i's, 0 when the render is no such probe.
fn color_range_probe_slot() -> u32 {
    let w = adjustments.global.output_space.w;
    if (!MIXER_PROBES || (w & 15u) != COLOR_RANGE_INPUT_PROBE) {
        return 0u;
    }
    return (w >> 8u) + 1u;
}

// A colour editor probe's pixel: the colour entering the ranges (display
// values) as linear ProPhoto, unclipped in the working gamut, encoded as
// sqrt and split into 16 bits over two renders: part 0 the high bytes with
// alpha 0 (which marks the probe; photos have alpha above 0), part 1 the
// low bytes with the layer's mask influence in alpha (src-tauri
// editor_preview.rs `color_range_input`).
fn color_range_probe_pixel(display: vec3<f32>, influence: f32) -> vec4<f32> {
    let pro = clamp(srgb_to_prophoto(display_to_linear(display)), vec3<f32>(0.0), vec3<f32>(1.0));
    let code = vec3<u32>(round(sqrt(pro) * 65535.0));
    if (((adjustments.global.output_space.w >> 4u) & 1u) == 0u) {
        return vec4<f32>(vec3<f32>(code >> vec3<u32>(8u)) / 255.0, 0.0);
    }
    return vec4<f32>(vec3<f32>(code & vec3<u32>(255u)) / 255.0, clamp(influence, 0.0, 1.0));
}

// The Levels pickers' probe pixel: the colour Levels receive (clipped to
// the sRGB cube) as 16-bit codes rounded half up, split over two renders of
// the 8-bit display path: part 0 the high bytes with alpha 0 (which marks
// the probe; photos have alpha above 0), part 1 the low bytes with a check
// byte of the high ones in alpha, so a pair from two different renders is
// found (src-tauri editor_preview.rs `levels_input_codes`).
fn levels_precise_probe_pixel(clipped: vec3<f32>) -> vec4<f32> {
    let code = vec3<u32>(floor(clipped * 65535.0 + 0.5));
    let high = code >> vec3<u32>(8u);
    if (((adjustments.global.output_space.w >> 4u) & 1u) == 0u) {
        return vec4<f32>(vec3<f32>(high) / 255.0, 0.0);
    }
    let check = (high.x + 7u * high.y + 31u * high.z) & 255u;
    return vec4<f32>(vec3<f32>(code & vec3<u32>(255u)) / 255.0, f32(check) / 255.0);
}

fn apply_hsl_panel(color: vec3<f32>, hsl_adjustments: array<HslColor, 8>, coords_i: vec2<i32>) -> vec3<f32> {
    let safe_color = gamut_floor(color);
    let lab = linear_srgb_to_oklab(safe_color);
    let chroma = length(lab.yz);
    let colourful = smoothstep(0.0, 0.03, chroma);
    if (colourful < 0.001) {
        return safe_color;
    }
    let hue = degrees(atan2(lab.z, lab.y));

    var influences: array<f32, 8>;
    var total: f32 = 0.0;
    for (var i = 0u; i < 8u; i = i + 1u) {
        let distance_deg = abs(((hue - HSL_OKLAB_CENTRES[i]) % 360.0 + 540.0) % 360.0 - 180.0);
        let x = clamp(distance_deg / HSL_OKLAB_REACH[i], 0.0, 1.0);
        let influence = 0.5 + 0.5 * cos(x * 3.14159265);
        influences[i] = influence;
        total += influence;
    }

    var hue_shift: f32 = 0.0;
    var chroma_change: f32 = 0.0;
    var lightness_change: f32 = 0.0;
    for (var i = 0u; i < 8u; i = i + 1u) {
        let weight = influences[i] / max(total, 0.0001) * colourful;
        hue_shift += hsl_adjustments[i].hue * HSL_HUE_DEGREES[i] * weight;
        chroma_change += hsl_adjustments[i].saturation * HSL_CHROMA_GAIN * weight;
        lightness_change += hsl_adjustments[i].luminance * HSL_LIGHTNESS_GAIN * weight;
    }
    if (hue_shift == 0.0 && chroma_change == 0.0 && lightness_change == 0.0) {
        return safe_color;
    }

    let new_hue = radians(hue + hue_shift);
    let new_chroma = chroma * max(1.0 + chroma_change, 0.0);
    // Lightness moves with the colour's saturation, so near-greys shift less.
    let new_lightness = max(lab.x + lightness_change * smoothstep(0.0, 0.05, chroma), 0.0);
    let result = oklab_to_linear_srgb(vec3<f32>(new_lightness, new_chroma * cos(new_hue), new_chroma * sin(new_hue)));
    return gamut_floor(result);
}

// `hslVersion` 2: each channel's Hue, Saturation and Luminance has its own
// window over the mixer input's Oklab hue (centre, reach and falloff power
// below and above), a gain per direction (hue: degrees; saturation: chroma
// change; luminance: Oklab lightness), a slider curve exponent, a strength
// that grows with the colour's chroma and lightness ((C / 0.06)^a, at most 4,
// × (L / 0.6)^b), a side effect (hue: chroma change per 30°; saturation:
// lightness per chroma change × 0.1; luminance: chroma per lightness change
// × 5) and for hue the share of the move that selects the window at the
// destination hue, fitted to Camera Raw's per-hue response (notes:
// benchmark-results/atf8-hsl-shapes-2026-11-09). The parameters are literals
// in apply_hsl_panel_v2: tables indexed by channel made the drag four times
// as slow.

// The window at `hue` of a channel centred at `centre`; `shape` = reach
// below, reach above, falloff power below, above.
fn hsl2_window(hue: f32, centre: f32, shape: vec4<f32>) -> f32 {
    let e = hue - centre;
    let d = e - 360.0 * round(e / 360.0);
    let below = d < 0.0;
    let reach = select(shape.y, shape.x, below);
    if (abs(d) >= reach) {
        return 0.0;
    }
    let x = abs(d) / reach;
    // exp2 · log2 for pow; pow of a negative base is undefined and cos(π)
    // rounds below −1 on some GPUs.
    return exp2(select(shape.w, shape.z, below) * log2(max(0.5 + 0.5 * cos(x * 3.14159265), 0.0)));
}

// The gain of slider position `t` (−1…1; layers add to the photo's):
// `gain` = gain at −100, at +100, slider curve exponent.
fn hsl2_gain(t: f32, gain: vec3<f32>) -> f32 {
    return select(gain.x, gain.y, t > 0.0) * sign(t) * exp2(gain.z * log2(max(abs(t), 1.0e-6)));
}

// The strength for a colour of log2(chroma / 0.06) `log_c` and
// log2(lightness / 0.6) `log_l` (chroma at least 1e-4, lightness at least
// 0.05), with the near-grey fade `colourful`.
fn hsl2_strength(log_c: f32, log_l: f32, colourful: f32, a: f32, b: f32) -> f32 {
    return colourful * min(exp2(a * log_c), 4.0) * exp2(b * log_l);
}

fn apply_hsl_panel_v2(color: vec3<f32>, hsl_adjustments: array<HslColor, 8>) -> vec3<f32> {
    let safe_color = gamut_floor(color);
    var moved = false;
    for (var i = 0u; i < 8u; i = i + 1u) {
        moved = moved || hsl_adjustments[i].hue != 0.0 || hsl_adjustments[i].saturation != 0.0
            || hsl_adjustments[i].luminance != 0.0;
    }
    if (!moved) {
        return safe_color;
    }
    let lab = linear_srgb_to_oklab(safe_color);
    let chroma = length(lab.yz);
    let colourful = smoothstep(0.0, 0.03, chroma);
    if (colourful < 0.001) {
        return safe_color;
    }
    let hue = degrees(atan2(lab.z, lab.y));
    let log_c = log2(max(chroma, 1.0e-4) / 0.06);
    let log_l = log2(max(lab.x, 0.05) / 0.6);

    // Hue: the move d solves d = Σ G w(hue + β d) (damped iterations from
    // the move at the colour's own hue). Generated from the fitted
    // parameters, one block per channel (notes:
    // benchmark-results/atf8-hsl-shapes-2026-11-09/params_final.json).
    var move0: f32 = 0.0; // reds
    if (hsl_adjustments[0].hue != 0.0) {
        move0 = hsl2_gain(hsl_adjustments[0].hue / 30.0, vec3<f32>(20.69, 33.89, 1.078)) * hsl2_strength(log_c, log_l, colourful, 0.3187, -0.3019);
    }
    var move1: f32 = 0.0; // oranges
    if (hsl_adjustments[1].hue != 0.0) {
        move1 = hsl2_gain(hsl_adjustments[1].hue / 30.0, vec3<f32>(42.76, 49.22, 0.8552)) * hsl2_strength(log_c, log_l, colourful, 0.0, 0.04971);
    }
    var move2: f32 = 0.0; // yellows
    if (hsl_adjustments[2].hue != 0.0) {
        move2 = hsl2_gain(hsl_adjustments[2].hue / 30.0, vec3<f32>(45.97, 41.36, 1.003)) * hsl2_strength(log_c, log_l, colourful, 0.0, 0.02166);
    }
    var move3: f32 = 0.0; // greens
    if (hsl_adjustments[3].hue != 0.0) {
        move3 = hsl2_gain(hsl_adjustments[3].hue / 30.0, vec3<f32>(35.69, 34.55, 0.9376)) * hsl2_strength(log_c, log_l, colourful, 0.0, -0.2329);
    }
    var move4: f32 = 0.0; // aquas
    if (hsl_adjustments[4].hue != 0.0) {
        move4 = hsl2_gain(hsl_adjustments[4].hue / 30.0, vec3<f32>(33.16, 64.36, 1.308)) * hsl2_strength(log_c, log_l, colourful, 0.0, 0.03546);
    }
    var move5: f32 = 0.0; // blues
    if (hsl_adjustments[5].hue != 0.0) {
        move5 = hsl2_gain(hsl_adjustments[5].hue / 30.0, vec3<f32>(86.03, 69.98, 0.6821)) * hsl2_strength(log_c, log_l, colourful, 0.0, -0.04186);
    }
    var move6: f32 = 0.0; // purples
    if (hsl_adjustments[6].hue != 0.0) {
        move6 = hsl2_gain(hsl_adjustments[6].hue / 30.0, vec3<f32>(61.75, 34.18, 0.9037)) * hsl2_strength(log_c, log_l, colourful, 0.3516, 0.2341);
    }
    var move7: f32 = 0.0; // magentas
    if (hsl_adjustments[7].hue != 0.0) {
        move7 = hsl2_gain(hsl_adjustments[7].hue / 30.0, vec3<f32>(24.71, 18.43, 1.059)) * hsl2_strength(log_c, log_l, colourful, 0.02949, -0.03665);
    }
    var hue_shift: f32 = 0.0;
    var chroma_change: f32 = 0.0;
    var lightness_change: f32 = 0.0;
    if (move0 != 0.0 || move1 != 0.0 || move2 != 0.0 || move3 != 0.0 || move4 != 0.0 || move5 != 0.0 || move6 != 0.0 || move7 != 0.0) {
        if (move0 != 0.0) { hue_shift += move0 * hsl2_window(hue, 9.345, vec4<f32>(22.44, 43.46, 1.026, 0.8489)); }
        if (move1 != 0.0) { hue_shift += move1 * hsl2_window(hue, 53.65, vec4<f32>(51.83, 42.74, 0.9879, 1.013)); }
        if (move2 != 0.0) { hue_shift += move2 * hsl2_window(hue, 90.43, vec4<f32>(46.72, 52.09, 1.371, 1.376)); }
        if (move3 != 0.0) { hue_shift += move3 * hsl2_window(hue, 133.4, vec4<f32>(57.07, 53.85, 2.05, 2.104)); }
        if (move4 != 0.0) { hue_shift += move4 * hsl2_window(hue, 171.8, vec4<f32>(32.82, 89.98, 1.406, 1.453)); }
        if (move5 != 0.0) { hue_shift += move5 * hsl2_window(hue, 255.6, vec4<f32>(67.75, 59.46, 0.5855, 0.5488)); }
        if (move6 != 0.0) { hue_shift += move6 * hsl2_window(hue, 312.4, vec4<f32>(62.21, 38.51, 0.9922, 0.6129)); }
        if (move7 != 0.0) { hue_shift += move7 * hsl2_window(hue, 345.0, vec4<f32>(25.76, 38.31, 2.973, 2.992)); }
        for (var n = 0u; n < 6u; n = n + 1u) {
            var next: f32 = 0.0;
            if (move0 != 0.0) { next += move0 * hsl2_window(hue + 0.0005369 * hue_shift, 9.345, vec4<f32>(22.44, 43.46, 1.026, 0.8489)); }
            if (move1 != 0.0) { next += move1 * hsl2_window(hue + 0.1249 * hue_shift, 53.65, vec4<f32>(51.83, 42.74, 0.9879, 1.013)); }
            if (move2 != 0.0) { next += move2 * hsl2_window(hue + 0.003912 * hue_shift, 90.43, vec4<f32>(46.72, 52.09, 1.371, 1.376)); }
            if (move3 != 0.0) { next += move3 * hsl2_window(hue + 0.04865 * hue_shift, 133.4, vec4<f32>(57.07, 53.85, 2.05, 2.104)); }
            if (move4 != 0.0) { next += move4 * hsl2_window(hue + 0.0 * hue_shift, 171.8, vec4<f32>(32.82, 89.98, 1.406, 1.453)); }
            if (move5 != 0.0) { next += move5 * hsl2_window(hue + 0.2494 * hue_shift, 255.6, vec4<f32>(67.75, 59.46, 0.5855, 0.5488)); }
            if (move6 != 0.0) { next += move6 * hsl2_window(hue + 0.1296 * hue_shift, 312.4, vec4<f32>(62.21, 38.51, 0.9922, 0.6129)); }
            if (move7 != 0.0) { next += move7 * hsl2_window(hue + 0.0 * hue_shift, 345.0, vec4<f32>(25.76, 38.31, 2.973, 2.992)); }
            hue_shift = 0.5 * hue_shift + 0.5 * next;
        }
        if (move0 != 0.0) {
            chroma_change += hsl2_window(hue, 9.345, vec4<f32>(22.44, 43.46, 1.026, 0.8489)) * -0.2421 * abs(move0 * hsl2_window(hue + 0.0005369 * hue_shift, 9.345, vec4<f32>(22.44, 43.46, 1.026, 0.8489))) / 30.0;
        }
        if (move1 != 0.0) {
            chroma_change += hsl2_window(hue, 53.65, vec4<f32>(51.83, 42.74, 0.9879, 1.013)) * 0.01775 * abs(move1 * hsl2_window(hue + 0.1249 * hue_shift, 53.65, vec4<f32>(51.83, 42.74, 0.9879, 1.013))) / 30.0;
        }
        if (move2 != 0.0) {
            chroma_change += hsl2_window(hue, 90.43, vec4<f32>(46.72, 52.09, 1.371, 1.376)) * 0.01302 * abs(move2 * hsl2_window(hue + 0.003912 * hue_shift, 90.43, vec4<f32>(46.72, 52.09, 1.371, 1.376))) / 30.0;
        }
        if (move3 != 0.0) {
            chroma_change += hsl2_window(hue, 133.4, vec4<f32>(57.07, 53.85, 2.05, 2.104)) * 0.1001 * abs(move3 * hsl2_window(hue + 0.04865 * hue_shift, 133.4, vec4<f32>(57.07, 53.85, 2.05, 2.104))) / 30.0;
        }
        if (move4 != 0.0) {
            chroma_change += hsl2_window(hue, 171.8, vec4<f32>(32.82, 89.98, 1.406, 1.453)) * -0.1009 * abs(move4 * hsl2_window(hue + 0.0 * hue_shift, 171.8, vec4<f32>(32.82, 89.98, 1.406, 1.453))) / 30.0;
        }
        if (move5 != 0.0) {
            chroma_change += hsl2_window(hue, 255.6, vec4<f32>(67.75, 59.46, 0.5855, 0.5488)) * 0.00483 * abs(move5 * hsl2_window(hue + 0.2494 * hue_shift, 255.6, vec4<f32>(67.75, 59.46, 0.5855, 0.5488))) / 30.0;
        }
        if (move6 != 0.0) {
            chroma_change += hsl2_window(hue, 312.4, vec4<f32>(62.21, 38.51, 0.9922, 0.6129)) * 0.1922 * abs(move6 * hsl2_window(hue + 0.1296 * hue_shift, 312.4, vec4<f32>(62.21, 38.51, 0.9922, 0.6129))) / 30.0;
        }
        if (move7 != 0.0) {
            chroma_change += hsl2_window(hue, 345.0, vec4<f32>(25.76, 38.31, 2.973, 2.992)) * 0.1549 * abs(move7 * hsl2_window(hue + 0.0 * hue_shift, 345.0, vec4<f32>(25.76, 38.31, 2.973, 2.992))) / 30.0;
        }
    }
    if (hsl_adjustments[0].saturation != 0.0) { // reds
        let change = hsl2_window(hue, 3.728, vec4<f32>(19.22, 51.69, 1.526, 1.536)) * hsl2_strength(log_c, log_l, colourful, 0.04521, -0.08886) * hsl2_gain(hsl_adjustments[0].saturation, vec3<f32>(0.9817, 0.8595, 1.143));
        chroma_change += change;
        lightness_change += change * -0.07219 * 0.1;
    }
    if (hsl_adjustments[1].saturation != 0.0) { // oranges
        let change = hsl2_window(hue, 50.23, vec4<f32>(46.38, 42.97, 0.7862, 0.7849)) * hsl2_strength(log_c, log_l, colourful, 0.0, 0.06412) * hsl2_gain(hsl_adjustments[1].saturation, vec3<f32>(0.9857, 0.7948, 1.112));
        chroma_change += change;
        lightness_change += change * -0.08975 * 0.1;
    }
    if (hsl_adjustments[2].saturation != 0.0) { // yellows
        let change = hsl2_window(hue, 94.28, vec4<f32>(49.99, 49.0, 1.438, 1.45)) * hsl2_strength(log_c, log_l, colourful, 0.0, -0.1249) * hsl2_gain(hsl_adjustments[2].saturation, vec3<f32>(0.9526, 0.7964, 1.124));
        chroma_change += change;
        lightness_change += change * 0.05667 * 0.1;
    }
    if (hsl_adjustments[3].saturation != 0.0) { // greens
        let change = hsl2_window(hue, 141.7, vec4<f32>(51.61, 32.39, 1.276, 1.295)) * hsl2_strength(log_c, log_l, colourful, 0.1111, -0.4927) * hsl2_gain(hsl_adjustments[3].saturation, vec3<f32>(0.9751, 1.151, 1.325));
        chroma_change += change;
        lightness_change += change * -0.09878 * 0.1;
    }
    if (hsl_adjustments[4].saturation != 0.0) { // aquas
        let change = hsl2_window(hue, 171.5, vec4<f32>(47.17, 82.31, 2.694, 2.785)) * hsl2_strength(log_c, log_l, colourful, 0.0, -0.2297) * hsl2_gain(hsl_adjustments[4].saturation, vec3<f32>(0.946, 0.8389, 1.023));
        chroma_change += change;
        lightness_change += change * 0.03637 * 0.1;
    }
    if (hsl_adjustments[5].saturation != 0.0) { // blues
        let change = hsl2_window(hue, 257.9, vec4<f32>(66.58, 57.55, 0.4506, 0.4681)) * hsl2_strength(log_c, log_l, colourful, 0.08132, -0.08518) * hsl2_gain(hsl_adjustments[5].saturation, vec3<f32>(0.9327, 1.124, 1.036));
        chroma_change += change;
        lightness_change += change * -0.3537 * 0.1;
    }
    if (hsl_adjustments[6].saturation != 0.0) { // purples
        let change = hsl2_window(hue, 326.6, vec4<f32>(73.31, 22.56, 1.247, 1.261)) * hsl2_strength(log_c, log_l, colourful, 0.1156, -0.156) * hsl2_gain(hsl_adjustments[6].saturation, vec3<f32>(0.9418, 0.8309, 0.9288));
        chroma_change += change;
        lightness_change += change * 0.1954 * 0.1;
    }
    if (hsl_adjustments[7].saturation != 0.0) { // magentas
        let change = hsl2_window(hue, 347.1, vec4<f32>(24.5, 24.17, 1.773, 1.771)) * hsl2_strength(log_c, log_l, colourful, 0.001466, -0.1087) * hsl2_gain(hsl_adjustments[7].saturation, vec3<f32>(0.9692, 1.109, 1.234));
        chroma_change += change;
        lightness_change += change * 0.0 * 0.1;
    }
    if (hsl_adjustments[0].luminance != 0.0) { // reds
        let change = hsl2_window(hue, 9.242, vec4<f32>(20.4, 44.0, 0.6776, 0.82)) * hsl2_strength(log_c, log_l, colourful, 0.0, 0.8986) * hsl2_gain(hsl_adjustments[0].luminance, vec3<f32>(0.07783, 0.07556, 0.9983));
        lightness_change += change * smoothstep(0.0, 0.05, chroma);
        chroma_change += change * 0.3672 * 5.0;
    }
    if (hsl_adjustments[1].luminance != 0.0) { // oranges
        let change = hsl2_window(hue, 52.13, vec4<f32>(41.22, 39.77, 0.7367, 0.6362)) * hsl2_strength(log_c, log_l, colourful, 0.0, 0.9892) * hsl2_gain(hsl_adjustments[1].luminance, vec3<f32>(0.1595, 0.1386, 1.005));
        lightness_change += change * smoothstep(0.0, 0.05, chroma);
        chroma_change += change * 0.3125 * 5.0;
    }
    if (hsl_adjustments[2].luminance != 0.0) { // yellows
        let change = hsl2_window(hue, 93.67, vec4<f32>(41.26, 39.51, 0.9953, 1.024)) * hsl2_strength(log_c, log_l, colourful, 0.1531, 1.785) * hsl2_gain(hsl_adjustments[2].luminance, vec3<f32>(0.2339, 0.1824, 1.099));
        lightness_change += change * smoothstep(0.0, 0.05, chroma);
        chroma_change += change * 0.1678 * 5.0;
    }
    if (hsl_adjustments[3].luminance != 0.0) { // greens
        let change = hsl2_window(hue, 129.5, vec4<f32>(35.71, 47.21, 1.043, 1.096)) * hsl2_strength(log_c, log_l, colourful, 0.0, 1.662) * hsl2_gain(hsl_adjustments[3].luminance, vec3<f32>(0.1362, 0.1224, 1.019));
        lightness_change += change * smoothstep(0.0, 0.05, chroma);
        chroma_change += change * 0.1648 * 5.0;
    }
    if (hsl_adjustments[4].luminance != 0.0) { // aquas
        let change = hsl2_window(hue, 164.2, vec4<f32>(33.36, 86.12, 3.0, 0.8911)) * hsl2_strength(log_c, log_l, colourful, 0.0001443, 1.074) * hsl2_gain(hsl_adjustments[4].luminance, vec3<f32>(0.09233, 0.08666, 0.9878));
        lightness_change += change * smoothstep(0.0, 0.05, chroma);
        chroma_change += change * 0.1425 * 5.0;
    }
    if (hsl_adjustments[5].luminance != 0.0) { // blues
        let change = hsl2_window(hue, 259.7, vec4<f32>(83.34, 57.17, 0.5664, 0.8062)) * hsl2_strength(log_c, log_l, colourful, 0.2181, 0.7007) * hsl2_gain(hsl_adjustments[5].luminance, vec3<f32>(0.2062, 0.1791, 1.436));
        lightness_change += change * smoothstep(0.0, 0.05, chroma);
        chroma_change += change * 0.5547 * 5.0;
    }
    if (hsl_adjustments[6].luminance != 0.0) { // purples
        let change = hsl2_window(hue, 324.3, vec4<f32>(74.2, 19.57, 0.979, 1.135)) * hsl2_strength(log_c, log_l, colourful, 0.8253, 1.29) * hsl2_gain(hsl_adjustments[6].luminance, vec3<f32>(0.1612, 0.1469, 0.9251));
        lightness_change += change * smoothstep(0.0, 0.05, chroma);
        chroma_change += change * 0.1462 * 5.0;
    }
    if (hsl_adjustments[7].luminance != 0.0) { // magentas
        let change = hsl2_window(hue, 344.9, vec4<f32>(25.06, 29.41, 1.764, 2.313)) * hsl2_strength(log_c, log_l, colourful, 0.0, 1.967) * hsl2_gain(hsl_adjustments[7].luminance, vec3<f32>(0.114, 0.1092, 1.005));
        lightness_change += change * smoothstep(0.0, 0.05, chroma);
        chroma_change += change * -0.02472 * 5.0;
    }
    let new_hue = radians(hue + hue_shift);
    let new_chroma = chroma * max(1.0 + chroma_change, 0.0);
    let new_lightness = max(lab.x + lightness_change, 0.0);
    let result = oklab_to_linear_srgb(vec3<f32>(new_lightness, new_chroma * cos(new_hue), new_chroma * sin(new_hue)));
    return gamut_floor(result);
}

// `hslVersion` 3: version 2 with Blues Hue, Saturation and Luminance and
// Purples Saturation refitted on 30 photographs against Camera Raw (30 more
// held out; notes: benchmark-results/hsl4-blue-purple-2026-11-15): their
// windows have a flat top and an edge of their own on either side
// (`hsl3_window`), a falloff exponent and a side effect per slider
// direction (Camera Raw's Saturation band is narrower when raising than
// when lowering, its Luminance band wider), and a Hue move also changes the
// lightness in proportion to the colour's chroma. Saturation −100 keeps 2 %
// of the chroma, so the colour's hue stays defined. The other sliders keep
// version 2's numbers. The Hue move d solves d = Σ G w(hue + β d) with two
// plain iterations over the channels that have a destination share β of at
// least 0.01 (oranges, greens, blues, purples); the side effects use the
// windows of the last iteration.

// The window at `hue` of a channel centred at `centre`; `shape` = flat top
// below, edge width below, flat top above, edge width above (degrees).
fn hsl3_window(hue: f32, centre: f32, shape: vec4<f32>) -> f32 {
    let e = hue - centre;
    let d = e - 360.0 * round(e / 360.0);
    let below = d < 0.0;
    let x = clamp((abs(d) - select(shape.z, shape.x, below)) / select(shape.w, shape.y, below), 0.0, 1.0);
    return 1.0 - x * x * (3.0 - 2.0 * x);
}

// Window weight `w` (0…1) to the falloff exponent of the slider's direction.
fn hsl3_power(w: f32, exponent: f32) -> f32 {
    return select(0.0, exp2(exponent * log2(max(w, 1.0e-20))), w > 0.0);
}

// `hsl2_strength` with one exponential: min(2^(a·log_c), 4) = 2^min(a·log_c, 2).
fn hsl3_strength(log_c: f32, log_l: f32, colourful: f32, a: f32, b: f32) -> f32 {
    return colourful * exp2(min(a * log_c, 2.0) + b * log_l);
}

fn apply_hsl_panel_v3(color: vec3<f32>, hsl_adjustments: array<HslColor, 8>) -> vec3<f32> {
    let safe_color = gamut_floor(color);
    var moved = false;
    for (var i = 0u; i < 8u; i = i + 1u) {
        moved = moved || hsl_adjustments[i].hue != 0.0 || hsl_adjustments[i].saturation != 0.0
            || hsl_adjustments[i].luminance != 0.0;
    }
    if (!moved) {
        return safe_color;
    }
    let lab = linear_srgb_to_oklab(safe_color);
    let chroma = length(lab.yz);
    let colourful = smoothstep(0.0, 0.03, chroma);
    if (colourful < 0.001) {
        return safe_color;
    }
    let hue = degrees(atan2(lab.z, lab.y));
    let log_c = log2(max(chroma, 1.0e-4) / 0.06);
    let log_l = log2(max(lab.x, 0.05) / 0.6);

    // Generated from the fitted parameters (notes:
    // benchmark-results/hsl4-blue-purple-2026-11-15/tools/gen_v3.py).
    var move0: f32 = 0.0; // reds
    if (hsl_adjustments[0].hue != 0.0) {
        move0 = hsl2_gain(hsl_adjustments[0].hue / 30.0, vec3<f32>(20.69, 33.89, 1.078)) * hsl3_strength(log_c, log_l, colourful, 0.3187, -0.3019);
    }
    var move1: f32 = 0.0; // oranges
    if (hsl_adjustments[1].hue != 0.0) {
        move1 = hsl2_gain(hsl_adjustments[1].hue / 30.0, vec3<f32>(42.76, 49.22, 0.8552)) * hsl3_strength(log_c, log_l, colourful, 0.0, 0.04971);
    }
    var move2: f32 = 0.0; // yellows
    if (hsl_adjustments[2].hue != 0.0) {
        move2 = hsl2_gain(hsl_adjustments[2].hue / 30.0, vec3<f32>(45.97, 41.36, 1.003)) * hsl3_strength(log_c, log_l, colourful, 0.0, 0.02166);
    }
    var move3: f32 = 0.0; // greens
    if (hsl_adjustments[3].hue != 0.0) {
        move3 = hsl2_gain(hsl_adjustments[3].hue / 30.0, vec3<f32>(35.69, 34.55, 0.9376)) * hsl3_strength(log_c, log_l, colourful, 0.0, -0.2329);
    }
    var move4: f32 = 0.0; // aquas
    if (hsl_adjustments[4].hue != 0.0) {
        move4 = hsl2_gain(hsl_adjustments[4].hue / 30.0, vec3<f32>(33.16, 64.36, 1.308)) * hsl3_strength(log_c, log_l, colourful, 0.0, 0.03546);
    }
    var move5: f32 = 0.0; // blues
    if (hsl_adjustments[5].hue != 0.0) {
        move5 = hsl2_gain(hsl_adjustments[5].hue / 30.0, vec3<f32>(86.08, 70.67, 0.6721)) * hsl3_strength(log_c, log_l, colourful, 0.006966, -0.05808);
    }
    var move6: f32 = 0.0; // purples
    if (hsl_adjustments[6].hue != 0.0) {
        move6 = hsl2_gain(hsl_adjustments[6].hue / 30.0, vec3<f32>(61.75, 34.18, 0.9037)) * hsl3_strength(log_c, log_l, colourful, 0.3516, 0.2341);
    }
    var move7: f32 = 0.0; // magentas
    if (hsl_adjustments[7].hue != 0.0) {
        move7 = hsl2_gain(hsl_adjustments[7].hue / 30.0, vec3<f32>(24.71, 18.43, 1.059)) * hsl3_strength(log_c, log_l, colourful, 0.02949, -0.03665);
    }
    var hue_shift: f32 = 0.0;
    var chroma_change: f32 = 0.0;
    var lightness_change: f32 = 0.0;
    if (move0 != 0.0 || move1 != 0.0 || move2 != 0.0 || move3 != 0.0 || move4 != 0.0 || move5 != 0.0 || move6 != 0.0 || move7 != 0.0) {
        // Each moved channel's window at the colour's own hue.
        var own0: f32 = 0.0;
        if (move0 != 0.0) { own0 = hsl2_window(hue, 9.345, vec4<f32>(22.44, 43.46, 1.026, 0.8489)); }
        var own1: f32 = 0.0;
        if (move1 != 0.0) { own1 = hsl2_window(hue, 53.65, vec4<f32>(51.83, 42.74, 0.9879, 1.013)); }
        var own2: f32 = 0.0;
        if (move2 != 0.0) { own2 = hsl2_window(hue, 90.43, vec4<f32>(46.72, 52.09, 1.371, 1.376)); }
        var own3: f32 = 0.0;
        if (move3 != 0.0) { own3 = hsl2_window(hue, 133.4, vec4<f32>(57.07, 53.85, 2.05, 2.104)); }
        var own4: f32 = 0.0;
        if (move4 != 0.0) { own4 = hsl2_window(hue, 171.8, vec4<f32>(32.82, 89.98, 1.406, 1.453)); }
        var own5: f32 = 0.0;
        if (move5 != 0.0) { own5 = hsl3_window(hue, 254.5, vec4<f32>(3.548, 79.38, 4.208, 67.67)); }
        var own6: f32 = 0.0;
        if (move6 != 0.0) { own6 = hsl2_window(hue, 312.4, vec4<f32>(62.21, 38.51, 0.9922, 0.6129)); }
        var own7: f32 = 0.0;
        if (move7 != 0.0) { own7 = hsl2_window(hue, 345.0, vec4<f32>(25.76, 38.31, 2.973, 2.992)); }
        let fixed_shift = move0 * own0 + move2 * own2 + move4 * own4 + move7 * own7;
        var at1 = own1; // oranges: its window at the destination hue
        var at3 = own3; // greens: its window at the destination hue
        var at5 = own5; // blues: its window at the destination hue
        var at6 = own6; // purples: its window at the destination hue
        hue_shift = fixed_shift + move1 * at1 + move3 * at3 + move5 * at5 + move6 * at6;
        for (var n = 0u; n < 2u; n = n + 1u) {
            if (move1 != 0.0) { at1 = hsl2_window(hue + 0.1249 * hue_shift, 53.65, vec4<f32>(51.83, 42.74, 0.9879, 1.013)); }
            if (move3 != 0.0) { at3 = hsl2_window(hue + 0.04865 * hue_shift, 133.4, vec4<f32>(57.07, 53.85, 2.05, 2.104)); }
            if (move5 != 0.0) { at5 = hsl3_window(hue + 0.2982 * hue_shift, 254.5, vec4<f32>(3.548, 79.38, 4.208, 67.67)); }
            if (move6 != 0.0) { at6 = hsl2_window(hue + 0.1296 * hue_shift, 312.4, vec4<f32>(62.21, 38.51, 0.9922, 0.6129)); }
            hue_shift = fixed_shift + move1 * at1 + move3 * at3 + move5 * at5 + move6 * at6;
        }
        let side0 = own0 * abs(move0 * own0) / 30.0;
        chroma_change += side0 * -0.2421;
        let side1 = own1 * abs(move1 * at1) / 30.0;
        chroma_change += side1 * 0.01775;
        let side2 = own2 * abs(move2 * own2) / 30.0;
        chroma_change += side2 * 0.01302;
        let side3 = own3 * abs(move3 * at3) / 30.0;
        chroma_change += side3 * 0.1001;
        let side4 = own4 * abs(move4 * own4) / 30.0;
        chroma_change += side4 * -0.1009;
        let side5 = own5 * abs(move5 * at5) / 30.0;
        chroma_change += side5 * select(0.04112, -0.09396, move5 > 0.0);
        lightness_change += side5 * select(-0.1056, 0.0789, move5 > 0.0) * 0.1 * min(exp2(log_c), 4.0);
        let side6 = own6 * abs(move6 * at6) / 30.0;
        chroma_change += side6 * 0.1922;
        let side7 = own7 * abs(move7 * own7) / 30.0;
        chroma_change += side7 * 0.1549;
    }
    if (hsl_adjustments[0].saturation != 0.0) { // reds
        let change = hsl2_window(hue, 3.728, vec4<f32>(19.22, 51.69, 1.526, 1.536)) * hsl3_strength(log_c, log_l, colourful, 0.04521, -0.08886) * hsl2_gain(hsl_adjustments[0].saturation, vec3<f32>(0.9817, 0.8595, 1.143));
        chroma_change += change;
        lightness_change += change * -0.07219 * 0.1;
    }
    if (hsl_adjustments[1].saturation != 0.0) { // oranges
        let change = hsl2_window(hue, 50.23, vec4<f32>(46.38, 42.97, 0.7862, 0.7849)) * hsl3_strength(log_c, log_l, colourful, 0.0, 0.06412) * hsl2_gain(hsl_adjustments[1].saturation, vec3<f32>(0.9857, 0.7948, 1.112));
        chroma_change += change;
        lightness_change += change * -0.08975 * 0.1;
    }
    if (hsl_adjustments[2].saturation != 0.0) { // yellows
        let change = hsl2_window(hue, 94.28, vec4<f32>(49.99, 49.0, 1.438, 1.45)) * hsl3_strength(log_c, log_l, colourful, 0.0, -0.1249) * hsl2_gain(hsl_adjustments[2].saturation, vec3<f32>(0.9526, 0.7964, 1.124));
        chroma_change += change;
        lightness_change += change * 0.05667 * 0.1;
    }
    if (hsl_adjustments[3].saturation != 0.0) { // greens
        let change = hsl2_window(hue, 141.7, vec4<f32>(51.61, 32.39, 1.276, 1.295)) * hsl3_strength(log_c, log_l, colourful, 0.1111, -0.4927) * hsl2_gain(hsl_adjustments[3].saturation, vec3<f32>(0.9751, 1.151, 1.325));
        chroma_change += change;
        lightness_change += change * -0.09878 * 0.1;
    }
    if (hsl_adjustments[4].saturation != 0.0) { // aquas
        let change = hsl2_window(hue, 171.5, vec4<f32>(47.17, 82.31, 2.694, 2.785)) * hsl3_strength(log_c, log_l, colourful, 0.0, -0.2297) * hsl2_gain(hsl_adjustments[4].saturation, vec3<f32>(0.946, 0.8389, 1.023));
        chroma_change += change;
        lightness_change += change * 0.03637 * 0.1;
    }
    if (hsl_adjustments[5].saturation != 0.0) { // blues
        let change = hsl3_power(hsl3_window(hue, 254.0, vec4<f32>(10.61, 63.26, 4.519, 64.8)), select(0.6672, 1.159, hsl_adjustments[5].saturation > 0.0)) * hsl3_strength(log_c, log_l, colourful, 0.3344, 0.008208) * hsl2_gain(hsl_adjustments[5].saturation, vec3<f32>(1.096, 1.292, 1.137));
        chroma_change += change;
        lightness_change += change * select(-0.1525, -0.2609, hsl_adjustments[5].saturation > 0.0) * 0.1;
    }
    if (hsl_adjustments[6].saturation != 0.0) { // purples
        let change = hsl3_power(hsl3_window(hue, 329.1, vec4<f32>(0.01315, 73.05, 0.6617, 13.51)), select(1.192, 2.242, hsl_adjustments[6].saturation > 0.0)) * hsl3_strength(log_c, log_l, colourful, 0.0, 0.3306) * hsl2_gain(hsl_adjustments[6].saturation, vec3<f32>(1.078, 1.458, 0.8248));
        chroma_change += change;
        lightness_change += change * select(0.06974, 0.0635, hsl_adjustments[6].saturation > 0.0) * 0.1;
    }
    if (hsl_adjustments[7].saturation != 0.0) { // magentas
        let change = hsl2_window(hue, 347.1, vec4<f32>(24.5, 24.17, 1.773, 1.771)) * hsl3_strength(log_c, log_l, colourful, 0.001466, -0.1087) * hsl2_gain(hsl_adjustments[7].saturation, vec3<f32>(0.9692, 1.109, 1.234));
        chroma_change += change;
        lightness_change += change * -4.095e-05 * 0.1;
    }
    if (hsl_adjustments[0].luminance != 0.0) { // reds
        let change = hsl2_window(hue, 9.242, vec4<f32>(20.4, 44.0, 0.6776, 0.82)) * hsl3_strength(log_c, log_l, colourful, 0.0, 0.8986) * hsl2_gain(hsl_adjustments[0].luminance, vec3<f32>(0.07783, 0.07556, 0.9983));
        lightness_change += change * smoothstep(0.0, 0.05, chroma);
        chroma_change += change * 0.3672 * 5.0;
    }
    if (hsl_adjustments[1].luminance != 0.0) { // oranges
        let change = hsl2_window(hue, 52.13, vec4<f32>(41.22, 39.77, 0.7367, 0.6362)) * hsl3_strength(log_c, log_l, colourful, 0.0, 0.9892) * hsl2_gain(hsl_adjustments[1].luminance, vec3<f32>(0.1595, 0.1386, 1.005));
        lightness_change += change * smoothstep(0.0, 0.05, chroma);
        chroma_change += change * 0.3125 * 5.0;
    }
    if (hsl_adjustments[2].luminance != 0.0) { // yellows
        let change = hsl2_window(hue, 93.67, vec4<f32>(41.26, 39.51, 0.9953, 1.024)) * hsl3_strength(log_c, log_l, colourful, 0.1531, 1.785) * hsl2_gain(hsl_adjustments[2].luminance, vec3<f32>(0.2339, 0.1824, 1.099));
        lightness_change += change * smoothstep(0.0, 0.05, chroma);
        chroma_change += change * 0.1678 * 5.0;
    }
    if (hsl_adjustments[3].luminance != 0.0) { // greens
        let change = hsl2_window(hue, 129.5, vec4<f32>(35.71, 47.21, 1.043, 1.096)) * hsl3_strength(log_c, log_l, colourful, 0.0, 1.662) * hsl2_gain(hsl_adjustments[3].luminance, vec3<f32>(0.1362, 0.1224, 1.019));
        lightness_change += change * smoothstep(0.0, 0.05, chroma);
        chroma_change += change * 0.1648 * 5.0;
    }
    if (hsl_adjustments[4].luminance != 0.0) { // aquas
        let change = hsl2_window(hue, 164.2, vec4<f32>(33.36, 86.12, 3.0, 0.8911)) * hsl3_strength(log_c, log_l, colourful, 0.0001443, 1.074) * hsl2_gain(hsl_adjustments[4].luminance, vec3<f32>(0.09233, 0.08666, 0.9878));
        lightness_change += change * smoothstep(0.0, 0.05, chroma);
        chroma_change += change * 0.1425 * 5.0;
    }
    if (hsl_adjustments[5].luminance != 0.0) { // blues
        let change = hsl3_power(hsl3_window(hue, 243.6, vec4<f32>(3.055, 65.28, 3.896, 90.0)), select(1.488, 1.449, hsl_adjustments[5].luminance > 0.0)) * hsl3_strength(log_c, log_l, colourful, 0.3019, -0.2108) * hsl2_gain(hsl_adjustments[5].luminance, vec3<f32>(0.1672, 0.1246, 1.029));
        lightness_change += change * smoothstep(0.0, 0.05, chroma);
        chroma_change += change * select(0.3353, 0.07596, hsl_adjustments[5].luminance > 0.0) * 5.0;
    }
    if (hsl_adjustments[6].luminance != 0.0) { // purples
        let change = hsl2_window(hue, 324.3, vec4<f32>(74.2, 19.57, 0.979, 1.135)) * hsl3_strength(log_c, log_l, colourful, 0.8253, 1.29) * hsl2_gain(hsl_adjustments[6].luminance, vec3<f32>(0.1612, 0.1469, 0.9251));
        lightness_change += change * smoothstep(0.0, 0.05, chroma);
        chroma_change += change * 0.1462 * 5.0;
    }
    if (hsl_adjustments[7].luminance != 0.0) { // magentas
        let change = hsl2_window(hue, 344.9, vec4<f32>(25.06, 29.41, 1.764, 2.313)) * hsl3_strength(log_c, log_l, colourful, 0.0, 1.967) * hsl2_gain(hsl_adjustments[7].luminance, vec3<f32>(0.114, 0.1092, 1.005));
        lightness_change += change * smoothstep(0.0, 0.05, chroma);
        chroma_change += change * -0.02472 * 5.0;
    }
    let new_hue = radians(hue + hue_shift);
    let new_chroma = chroma * max(1.0 + chroma_change, 0.02);
    let new_lightness = max(lab.x + lightness_change, 0.0);
    let result = oklab_to_linear_srgb(vec3<f32>(new_lightness, new_chroma * cos(new_hue), new_chroma * sin(new_hue)));
    return gamut_floor(result);
}

fn apply_color_grading(color: vec3<f32>, shadows: ColorGradeSettings, midtones: ColorGradeSettings, highlights: ColorGradeSettings, global: ColorGradeSettings, blending: f32, balance: f32) -> vec3<f32> {
    let luma = get_luma(max(vec3(0.0), color));
    let base_shadow_crossover = 0.1;
    let base_highlight_crossover = 0.5;
    let balance_range = 0.5;
    let shadow_crossover = base_shadow_crossover + max(0.0, -balance) * balance_range;
    let highlight_crossover = base_highlight_crossover - max(0.0, balance) * balance_range;
    let feather = 0.2 * blending;
    let final_shadow_crossover = min(shadow_crossover, highlight_crossover - 0.01);
    let shadow_mask = 1.0 - smoothstep(final_shadow_crossover - feather, final_shadow_crossover + feather, luma);
    let highlight_mask = smoothstep(highlight_crossover - feather, highlight_crossover + feather, luma);
    let midtone_mask = max(0.0, 1.0 - shadow_mask - highlight_mask);
    let global_mask = 1.0;
    var graded_color = color;
    let shadow_sat_strength = 0.1;
    let shadow_lum_strength = 0.5;
    let midtone_sat_strength = 0.6;
    let midtone_lum_strength = 0.8;
    let highlight_sat_strength = 0.8;
    let highlight_lum_strength = 1.0;
    let global_sat_strength = 1.0;
    let global_lum_strength = 1.0;
    if (shadows.saturation > 0.001) { let tint_rgb = hsv_to_rgb(vec3<f32>(shadows.hue, 1.0, 1.0)); graded_color += (tint_rgb - 0.5) * shadows.saturation * shadow_mask * shadow_sat_strength; }
    graded_color += shadows.luminance * shadow_mask * shadow_lum_strength;
    if (midtones.saturation > 0.001) { let tint_rgb = hsv_to_rgb(vec3<f32>(midtones.hue, 1.0, 1.0)); graded_color += (tint_rgb - 0.5) * midtones.saturation * midtone_mask * midtone_sat_strength; }
    graded_color += midtones.luminance * midtone_mask * midtone_lum_strength;
    if (highlights.saturation > 0.001) { let tint_rgb = hsv_to_rgb(vec3<f32>(highlights.hue, 1.0, 1.0)); graded_color += (tint_rgb - 0.5) * highlights.saturation * highlight_mask * highlight_sat_strength; }
    graded_color += highlights.luminance * highlight_mask * highlight_lum_strength;
    if (global.saturation > 0.001) { let tint_rgb = hsv_to_rgb(vec3<f32>(global.hue, 1.0, 1.0)); graded_color += (tint_rgb - 0.5) * global.saturation * global_mask * global_sat_strength; }
    graded_color += global.luminance * global_mask * global_lum_strength;
    return graded_color;
}

// Lightroom-style colour grading on display values: Oklab (dL, da, db) by
// display lightness from a 32-entry table the CPU builds per recipe and
// layer (color_grading.rs, fitted to Camera Raw). Layer 0 is the photo,
// layer i the mask layer i - 1.
fn grading_shift(layer: u32, lightness: f32) -> vec3<f32> {
    let x = clamp(lightness, 0.0, 1.0) * 31.0;
    let i = min(u32(x), 30u);
    let f = x - f32(i);
    var a: vec4<f32>;
    var b: vec4<f32>;
    if (layer == 0u) {
        a = adjustments.global.grading_lut[i];
        b = adjustments.global.grading_lut[i + 1u];
    } else {
        a = adjustments.mask_adjustments[layer - 1u].grading_lut[i];
        b = adjustments.mask_adjustments[layer - 1u].grading_lut[i + 1u];
    }
    return mix(a.xyz, b.xyz, f);
}

// B&W Toning (`blackAndWhiteToning`, bw_toning.rs): the tint of the grey's
// Oklab lightness after the curves, (dL, da, db) from a 32-entry table the CPU
// builds per recipe and fits into the sRGB cube.
fn apply_bw_toning(display: vec3<f32>) -> vec3<f32> {
    let lab = linear_srgb_to_oklab(display_to_linear(display));
    let x = clamp(lab.x, 0.0, 1.0) * 31.0;
    let i = min(u32(x), 30u);
    let f = x - f32(i);
    let shift = mix(adjustments.global.bw_toning_lut[i].xyz, adjustments.global.bw_toning_lut[i + 1u].xyz, f);
    return linear_to_display(oklab_to_linear_srgb(lab + shift));
}

// `grading_active` 1 (colorGradingVersion 1 and 2): the table's shift; the
// output mapping deals with what leaves the gamut. Kept as it was, apart
// from the newer path, so that saved edits render byte for byte.
fn apply_grading_shift(display: vec3<f32>, layer: u32) -> vec3<f32> {
    let lab = linear_srgb_to_oklab(display_to_linear(display));
    let graded = oklab_to_linear_srgb(lab + grading_shift(layer, lab.x));
    return linear_to_display(graded);
}

// The Luminance sliders' curve of colorGradingVersion 3 (the table's fourth
// value: the Oklab lightness change of a grey of that lightness).
fn grading_luminance(layer: u32, lightness: f32) -> f32 {
    let x = clamp(lightness, 0.0, 1.0) * 31.0;
    let i = min(u32(x), 30u);
    let f = x - f32(i);
    if (layer == 0u) {
        return mix(adjustments.global.grading_lut[i].w, adjustments.global.grading_lut[i + 1u].w, f);
    }
    return mix(adjustments.mask_adjustments[layer - 1u].grading_lut[i].w,
        adjustments.mask_adjustments[layer - 1u].grading_lut[i + 1u].w, f);
}

// `grading_active` 2 and 3 (colorGradingVersion 3, as Camera Raw renders;
// notes: benchmark-results/cg2-colour-grading-2026-11-15): grading does not
// push a channel beyond the sRGB cube (a channel already beyond it stays
// where it was at most), so a strong tint of a dark or light colour is
// limited per channel, which bends its hue and changes its lightness,
// instead of being brought back along its hue at the output. With 3 the
// Luminance sliders' curve is applied to each channel by its own cube root,
// as a tone curve acts, before the tint; the tint is looked up by the
// lightness before the curve, so a grey renders as the table says.
fn apply_grading_limited(display: vec3<f32>, layer: u32, mode: u32) -> vec3<f32> {
    let linear = display_to_linear(display);
    let lab = linear_srgb_to_oklab(linear);
    var base = lab;
    if (mode == 3u) {
        let root = sign(linear) * pow(abs(linear), vec3<f32>(1.0 / 3.0));
        let curved = root + vec3<f32>(
            grading_luminance(layer, root.x),
            grading_luminance(layer, root.y),
            grading_luminance(layer, root.z),
        );
        base = linear_srgb_to_oklab(curved * curved * curved);
    }
    let graded = linear_to_display(oklab_to_linear_srgb(base + grading_shift(layer, lab.x)));
    return clamp(graded, min(display, vec3<f32>(0.0)), max(display, vec3<f32>(1.0)));
}

// How much of the tint per channel `grading_active` 4 and 5 mix in
// (colorGradingVersion 4; color_grading::GRADING_CHANNEL_WEIGHT).
const GRADING_CHANNEL_WEIGHT: f32 = 0.5;

// `grading_active` 4 and 5 (colorGradingVersion 4; notes:
// benchmark-results/cg3-2026-11-17): version 3's path (5 with the Luminance
// curve per channel) plus part of the tint applied to each channel by its
// own lightness: each channel moves as the same channel of a grey of that
// channel's level would, so a tint depends on the colour it lands on (a
// yellow pixel's low blue channel takes the darker tones' tint), as Camera
// Raw's does. For a grey both are the same, so a grey renders as the table
// says. Its own function, so that versions 1 to 3 keep their code.
fn apply_grading_tint_per_channel(display: vec3<f32>, layer: u32, mode: u32) -> vec3<f32> {
    let linear = display_to_linear(display);
    let lab = linear_srgb_to_oklab(linear);
    let root = sign(linear) * pow(abs(linear), vec3<f32>(1.0 / 3.0));
    var base = lab;
    if (mode == 5u) {
        let curved = root + vec3<f32>(
            grading_luminance(layer, root.x),
            grading_luminance(layer, root.y),
            grading_luminance(layer, root.z),
        );
        base = linear_srgb_to_oklab(curved * curved * curved);
    }
    let shift = grading_shift(layer, lab.x);
    let whole = oklab_to_linear_srgb(lab + shift);
    let per_channel = vec3<f32>(
        oklab_to_linear_srgb(vec3<f32>(root.x, 0.0, 0.0) + grading_shift(layer, root.x)).x,
        oklab_to_linear_srgb(vec3<f32>(root.y, 0.0, 0.0) + grading_shift(layer, root.y)).y,
        oklab_to_linear_srgb(vec3<f32>(root.z, 0.0, 0.0) + grading_shift(layer, root.z)).z,
    );
    let graded_linear = oklab_to_linear_srgb(base + shift) + GRADING_CHANNEL_WEIGHT * (per_channel - whole);
    let graded = linear_to_display(graded_linear);
    return clamp(graded, min(display, vec3<f32>(0.0)), max(display, vec3<f32>(1.0)));
}

fn apply_grading(display: vec3<f32>, layer: u32) -> vec3<f32> {
    var mode = adjustments.global.grading_active;
    if (layer != 0u) {
        mode = adjustments.mask_adjustments[layer - 1u].grading_active;
    }
    if (mode >= 4u) {
        return apply_grading_tint_per_channel(display, layer, mode);
    }
    if (mode >= 2u) {
        return apply_grading_limited(display, layer, mode);
    }
    return apply_grading_shift(display, layer);
}

// Black & white after Lightroom's B&W mix, on display values (Oklab of the
// rendered colour): each channel lightens or darkens the colours of its hue
// range in proportion to chroma / lightness, lowering more strongly than
// raising; the neutral conversion adds a small hue-dependent offset (reds
// and yellows a little darker, blues lighter). Fitted per pixel to Camera
// Raw's colour and B&W renders (notes: reference/black-and-white.md).
const BW_CENTRES = array<f32, 8>(18.6, 55.2, 94.3, 134.9, 181.9, 236.0, 312.1, 348.0);
const BW_REACH = array<f32, 8>(33.9, 41.8, 38.7, 41.4, 42.1, 84.8, 60.6, 31.1);
const BW_RAISE = array<f32, 8>(1.986, 3.3, 2.106, 2.203, 2.27, 4.216, 2.117, 1.248);
const BW_LOWER = array<f32, 8>(3.117, 5.741, 7.863, 4.676, 2.995, 6.053, 2.099, 1.677);
// Neutral offset every 15 degrees of Oklab hue from 0.
const BW_BASE = array<f32, 24>(-0.071, -0.13, -0.194, -0.144, -0.058, -0.006, 0.021, 0.004, 0.061, 0.115, 0.209, 0.238, 0.133, 0.045, 0.031, 0.033, -0.042, 0.068, 0.169, 0.158, 0.153, 0.058, -0.119, -0.129);
const BW_CHROMA_POWER: f32 = 1.077;
const BW_MIN_LIGHTNESS: f32 = 0.075;

fn apply_black_and_white(display: vec3<f32>) -> vec3<f32> {
    let lab = linear_srgb_to_oklab(display_to_linear(display));
    let chroma = length(lab.yz);
    let hue = (degrees(atan2(lab.z, lab.y)) + 360.0) % 360.0;
    let position = hue / 15.0;
    let index = u32(position) % 24u;
    var k = mix(BW_BASE[index], BW_BASE[(index + 1u) % 24u], fract(position));
    for (var i = 0u; i < 8u; i = i + 1u) {
        let m = adjustments.global.bw_mix[i / 4u][i % 4u];
        if (m == 0.0) { continue; }
        let distance_deg = abs(((hue - BW_CENTRES[i]) % 360.0 + 540.0) % 360.0 - 180.0);
        let w = 0.5 + 0.5 * cos(clamp(distance_deg / BW_REACH[i], 0.0, 1.0) * 3.14159265);
        k += w * m * select(BW_LOWER[i], BW_RAISE[i], m > 0.0);
    }
    let lightness = lab.x * exp(k * pow(chroma, BW_CHROMA_POWER) / max(lab.x, BW_MIN_LIGHTNESS));
    let grey = clamp(lightness * lightness * lightness, 0.0, 1.0);
    return linear_to_srgb(vec3<f32>(grey));
}

// `bwVersion` 2: the same conversion at 0 (BW_BASE), each channel lowering
// more strongly the further it is pulled (gain + q · |slider|), as Lightroom's
// and Capture One's mixes do; windows and gains fitted to Camera Raw on 15
// photographs, gains then × 1.1 to match Lightroom's own B&W (its Adobe
// Monochrome profile) on Rawtonic's colour (notes:
// benchmark-results/bw2-black-white-2026-11-03).
const BW2_CENTRES = array<f32, 8>(17.8, 52.4, 93.3, 135.0, 182.9, 247.0, 310.9, 350.5);
const BW2_REACH = array<f32, 8>(28.6, 39.4, 41.9, 38.1, 45.4, 77.4, 51.7, 25.3);
const BW2_RAISE = array<f32, 8>(2.386, 3.153, 3.062, 2.108, 1.883, 3.223, 2.463, 1.852);
const BW2_RAISE_Q = array<f32, 8>(-0.53, -0.326, 0.446, -0.096, 0.184, 0.378, -0.083, 0.07);
const BW2_LOWER = array<f32, 8>(2.512, 4.448, 3.21, 2.751, 2.096, 3.468, 2.206, 1.747);
const BW2_LOWER_Q = array<f32, 8>(1.442, 2.665, 5.972, 2.618, 2.0, 3.241, 1.35, 1.056);

fn apply_black_and_white_v2(display: vec3<f32>) -> vec3<f32> {
    let lab = linear_srgb_to_oklab(display_to_linear(display));
    let chroma = length(lab.yz);
    let hue = (degrees(atan2(lab.z, lab.y)) + 360.0) % 360.0;
    let position = hue / 15.0;
    let index = u32(position) % 24u;
    var k = mix(BW_BASE[index], BW_BASE[(index + 1u) % 24u], fract(position));
    for (var i = 0u; i < 8u; i = i + 1u) {
        let m = adjustments.global.bw_mix[i / 4u][i % 4u];
        if (m == 0.0) { continue; }
        let distance_deg = abs(((hue - BW2_CENTRES[i]) % 360.0 + 540.0) % 360.0 - 180.0);
        let w = 0.5 + 0.5 * cos(clamp(distance_deg / BW2_REACH[i], 0.0, 1.0) * 3.14159265);
        let gain = select(BW2_LOWER[i] + BW2_LOWER_Q[i] * abs(m), BW2_RAISE[i] + BW2_RAISE_Q[i] * abs(m), m > 0.0);
        k += w * m * gain;
    }
    let lightness = lab.x * exp(k * pow(chroma, BW_CHROMA_POWER) / max(lab.x, BW_MIN_LIGHTNESS));
    let grey = clamp(lightness * lightness * lightness, 0.0, 1.0);
    return linear_to_srgb(vec3<f32>(grey));
}

// Capture One's Levels (Photoshop semantics) on display values: the RGB
// composite first, then each channel.
fn level(v: f32, p: vec4<f32>, white: f32) -> f32 {
    let x = clamp((v - p.x) / max(p.y - p.x, 1.0e-4), 0.0, 1.0);
    return p.w + (white - p.w) * pow(x, p.z);
}

fn apply_levels(c: vec3<f32>) -> vec3<f32> {
    let l = adjustments.global.levels;
    let w = adjustments.global.levels_white;
    let o = vec3<f32>(level(c.r, l[0], w.x), level(c.g, l[0], w.x), level(c.b, l[0], w.x));
    return vec3<f32>(level(o.r, l[1], w.y), level(o.g, l[2], w.z), level(o.b, l[3], w.w));
}

// Lightroom's Defringe, fitted to Camera Raw (notes: reference/defringe.md):
// near luminance edges (within 2 original pixels at about one stop of
// contrast, within 10 at 1.5 stops), colours whose
// Oklab hue lies in the purple or green range lose chroma, at amount 20
// about half of it. Lightness is kept.
fn in_hue_range(hue: f32, lo: f32, hi: f32) -> f32 {
    // Soft shoulders of about 15 degrees each side (Camera Raw's ranges
    // reach that far past the slider values); ranges may wrap past 360.
    let centre = 0.5 * (lo + hi);
    let half = 0.5 * (hi - lo);
    let d = abs(((hue - centre) % 360.0 + 540.0) % 360.0 - 180.0);
    return 1.0 - smoothstep(half - 5.0, half + 15.0, d);
}

// Camera Raw's Defringe removes about as much at amount 10 as at 20 (chroma
// kept at edges, per 30° hue bin, X-T3/X-T5/X100V: 0.17–0.89 at 10 and
// 0.24–0.88 at 20): the share rises quickly to its full strength by about
// amount 7 (notes: reference/defringe.md).
const DEFRINGE_STRENGTH: f32 = 0.5;
const DEFRINGE_RAMP: f32 = 0.35;
// A layer's Defringe (Lightroom's local Defringe, measured in Camera Raw):
// colour of any hue along edges loses chroma, up to this share at +100.
const LOCAL_DEFRINGE_STRENGTH: f32 = 0.6;

// `defringeVersion` 2 (notes: reference/defringe.md "Fringe detector"):
// colour in range is a fringe when the edge across it does not explain it.
// Pairs of samples on opposite sides of the pixel, in four directions and
// at three widths (sharp fringes to wide out-of-focus ones), stand for the
// two sides of an edge. Blur mixes the sides in linear light, so at the
// pixel's own luminance the edge predicts the mix of the two sides' colours
// at that share; a fringe is colour beyond that prediction (axial CA blurs
// red and blue differently from green, so their share differs). Only a
// pair with a much brighter, lit side counts (fringes are light spilling
// from a brighter neighbour), and a patch of the colour (its neighbours all
// round share its colour and brightness) is an object; a wide out-of-focus
// fringe lies on the edge's brightness ramp, so it is no patch. Next to a
// patch of its own hue the pixel is that object's edge (printed type, a
// petal). The fringe falls to the most neutral prediction across a clear
// edge, so a coloured edge keeps the colour its sides explain, and turns
// towards that prediction's hue when it lies outside the selected ranges (a
// thin dark branch against blue sky goes dark slate, not grey).
const DEFRINGE2_DISTANCES = array<f32, 3>(3.0, 7.0, 16.0);
const DEFRINGE2_DIRECTIONS = array<vec2<f32>, 4>(
    vec2<f32>(1.0, 0.0), vec2<f32>(0.70710678, 0.70710678),
    vec2<f32>(0.0, 1.0), vec2<f32>(-0.70710678, 0.70710678));
// Darkness floor of the contrast (linear luminance): deep shadows have no
// light to spill.
const DEFRINGE2_FLOOR: f32 = 0.01;
const DEFRINGE2_STRENGTH: f32 = 1.0;

fn defringe2_side(coord: vec2<i32>, offset: vec2<f32>, dims: vec2<i32>) -> vec4<f32> {
    let p = clamp(coord + vec2<i32>(round(offset)), vec2<i32>(0), dims - 1);
    let c = max(load_input(p).rgb, vec3<f32>(0.0));
    return vec4<f32>(c, get_luma(c));
}

// Whether the colour at a point (Oklab ab, luminance) fills a patch around
// it: its four neighbours `near` away share colour and brightness, 0…1.
fn defringe2_patch(coord: vec2<i32>, ab: vec2<f32>, y: f32, near: f32, dims: vec2<i32>) -> f32 {
    let chroma = length(ab);
    let f = DEFRINGE2_FLOOR;
    var alike = 0.0;
    for (var j = 0; j < 4; j = j + 1) {
        let o = select(vec2<f32>(0.0, near), vec2<f32>(near, 0.0), j < 2) * select(-1.0, 1.0, j % 2 == 0);
        let ns = defringe2_side(coord, o, dims);
        let n = linear_srgb_to_oklab(ns.rgb).yz;
        let nc = length(n);
        let cosine = dot(n, ab) / max(nc * chroma, 1.0e-8);
        alike += smoothstep(0.92, 0.98, cosine) * smoothstep(0.6, 0.9, nc / chroma)
            * (1.0 - smoothstep(0.3, 0.7, abs(log2((ns.w + f) / (y + f)))));
    }
    return smoothstep(2.5, 3.8, alike);
}

// How much of the pixel's colour is a fringe (x, 0…1) and the most neutral
// colour (Oklab ab, yz) a clear edge across it explains there.
fn defringe2_fringe(coord: vec2<i32>, pixel_scale: f32) -> vec3<f32> {
    let dims = vec2<i32>(input_dims());
    let rgb = max(load_input(coord).rgb, vec3<f32>(0.0));
    let ab = linear_srgb_to_oklab(rgb).yz;
    let y = get_luma(rgb);
    let chroma = length(ab);
    if (chroma < 0.005) { return vec3<f32>(0.0); }
    let f = DEFRINGE2_FLOOR;
    let near = max(1.5, 3.0 * pixel_scale);
    var best = 0.0;
    var least = 1.0;
    var goal = ab;
    for (var k = 0; k < 3; k = k + 1) {
        let d = max(1.0, DEFRINGE2_DISTANCES[k] * pixel_scale);
        for (var j = 0; j < 4; j = j + 1) {
            let s1 = defringe2_side(coord, DEFRINGE2_DIRECTIONS[j] * d, dims);
            let s2 = defringe2_side(coord, -DEFRINGE2_DIRECTIONS[j] * d, dims);
            let bright = select(s2, s1, s1.w >= s2.w);
            let dark = select(s1, s2, s1.w >= s2.w);
            // A strong edge (the pixel may be a thin dark line itself) with
            // the brighter side above the pixel and lit.
            let edge = smoothstep(0.3, 0.8, log2((bright.w + f) / (min(dark.w, y) + f)))
                * smoothstep(-0.2, 0.2, log2((bright.w + f) / (y + f)))
                * smoothstep(0.03, 0.12, bright.w);
            if (edge < 0.05) { continue; }
            // The mix of the sides at the pixel's luminance; below the
            // darker side (a thin dark line) the darker side's colour fades
            // with the pixel's darkness, as a darker copy of it does in
            // Oklab (cube root of the linear share).
            let t = clamp((y - dark.w) / max(bright.w - dark.w, 1.0e-6), 0.0, 1.0);
            var e = linear_srgb_to_oklab(mix(dark.rgb, bright.rgb, t)).yz;
            e *= pow(clamp((y + f) / (dark.w + f), 0.0, 1.0), 1.0 / 3.0);
            let ec = length(e);
            if (ec > chroma) { e *= chroma / ec; }
            // Even a small unexplained share counts: the fringe only moves as
            // far as the prediction, so a well explained pixel barely changes.
            let unexplained = smoothstep(0.05, 0.3, length(ab - e) / chroma);
            // Next to a patch of its own hue at no less chroma the pixel is
            // that object's edge (printed type, a petal), not a fringe.
            if (k < 2) {
                let dab = linear_srgb_to_oklab(dark.rgb).yz;
                let dc = length(dab);
                let same = smoothstep(0.92, 0.98, dot(dab, ab) / max(dc * chroma, 1.0e-8))
                    * smoothstep(0.7, 0.95, dc / chroma);
                if (same > 0.0) {
                    let at = coord + vec2<i32>(round(DEFRINGE2_DIRECTIONS[j] * d * select(-1.0, 1.0, s1.w < s2.w)));
                    let own = same * defringe2_patch(clamp(at, vec2<i32>(0), dims - 1), dab, dark.w, near, dims);
                    least = min(least, 1.0 - own);
                }
            }
            if (edge >= 0.5 && dot(e, ab) < dot(goal, ab)) { goal = e; }
            best = max(best, edge * unexplained);
        }
    }
    // Clear evidence counts in full.
    let evidence = smoothstep(0.02, 0.25, best * least);
    if (evidence <= 0.0) { return vec3<f32>(0.0); }
    // A patch of the colour (its neighbours all round share its colour and
    // brightness) is an object.
    var alike = 0.0;
    for (var j = 0; j < 4; j = j + 1) {
        for (var sgn = -1.0; sgn <= 1.0; sgn = sgn + 2.0) {
            let ns = defringe2_side(coord, DEFRINGE2_DIRECTIONS[j] * near * sgn, dims);
            let n = linear_srgb_to_oklab(ns.rgb).yz;
            let nc = length(n);
            let cosine = dot(n, ab) / max(nc * chroma, 1.0e-8);
            let flat = 1.0 - smoothstep(0.3, 0.7, abs(log2((ns.w + f) / (y + f))));
            alike += smoothstep(0.92, 0.98, cosine) * smoothstep(0.6, 0.9, nc / chroma) * flat;
        }
    }
    let region = smoothstep(5.0, 7.5, alike);
    return vec3<f32>(evidence * (1.0 - region), goal);
}

fn apply_defringe(color: vec3<f32>, coord: vec2<i32>, local: f32) -> vec3<f32> {
    // A negative local amount holds the photo's Defringe back (−100: none).
    let protect = select(1.0, max(0.0, 1.0 + local), local < 0.0);
    let purple = adjustments.global.defringe[0];
    let green = adjustments.global.defringe[1];
    if (purple.w >= 2.0) {
        return apply_defringe2(color, coord, local, protect);
    }
    let lab = linear_srgb_to_oklab(gamut_floor(color));
    let chroma = length(lab.yz);
    if (chroma < 0.01) { return color; }
    let hue = (degrees(atan2(lab.z, lab.y)) + 360.0) % 360.0;
    let selected = protect * max(purple.x * in_hue_range(hue, purple.y, purple.z),
        green.x * in_hue_range(hue, green.y, green.z));
    let local_amount = max(local, 0.0) * LOCAL_DEFRINGE_STRENGTH;
    if (selected <= 0.0 && local_amount <= 0.0) { return color; }
    // Fringes run along edges, axial ones on out-of-focus edges up to
    // about 20 original pixels wide: the contrast is taken on rings at 2
    // and 10 pixels (following the preview scale; detail_scale 0 = full
    // resolution).
    let pixel_scale = select(1.0, adjustments.global.detail_scale, adjustments.global.detail_scale > 0.0);
    let dims = vec2<i32>(input_dims());
    var stops = 0.0;
    for (var ring = 0; ring < 2; ring = ring + 1) {
        let radius = max(1, i32(round(select(10.0, 2.0, ring == 0) * pixel_scale)));
        var lo = 1.0e9;
        var hi = 0.0;
        for (var dy = -radius; dy <= radius; dy = dy + radius) {
            for (var dx = -radius; dx <= radius; dx = dx + radius) {
                let p = clamp(coord + vec2<i32>(dx, dy), vec2<i32>(0), dims - 1);
                let y = get_luma(max(load_input(p).rgb, vec3<f32>(0.0)));
                lo = min(lo, y);
                hi = max(hi, y);
            }
        }
        // The wide ring needs a stronger edge.
        stops = max(stops, log2((hi + 0.002) / (lo + 0.002)) - f32(ring) * 0.5);
    }
    let edge = smoothstep(0.75, 1.75, stops);
    // The local Defringe takes only fringes: colour that neither side of
    // the edge has (sampled across it, 10 and 18 original pixels away). A
    // coloured object keeps its edge, as in Camera Raw.
    var fringe = 0.0;
    if (local_amount > 0.0 && edge > 0.0) {
        let step = max(1, i32(round(2.0 * pixel_scale)));
        let gx = get_luma(max(load_input(clamp(coord + vec2<i32>(step, 0), vec2<i32>(0), dims - 1)).rgb, vec3<f32>(0.0)))
            - get_luma(max(load_input(clamp(coord - vec2<i32>(step, 0), vec2<i32>(0), dims - 1)).rgb, vec3<f32>(0.0)));
        let gy = get_luma(max(load_input(clamp(coord + vec2<i32>(0, step), vec2<i32>(0), dims - 1)).rgb, vec3<f32>(0.0)))
            - get_luma(max(load_input(clamp(coord - vec2<i32>(0, step), vec2<i32>(0), dims - 1)).rgb, vec3<f32>(0.0)));
        let g = length(vec2<f32>(gx, gy));
        let dir = select(vec2<f32>(1.0, 0.0), vec2<f32>(gx, gy) / g, g > 1.0e-6);
        // A blend of the two sides (green leaf on blue sky gives cyan) is
        // not a fringe: the colour is explained when it lies near the mix of
        // the sides' colours (their ab segment); a purple seam between grey
        // sides is far from it.
        var nearest = 1.0e9;
        for (var k = 0; k < 2; k = k + 1) {
            let distance = select(10.0, 18.0, k == 1) * pixel_scale;
            let p1 = clamp(coord + vec2<i32>(round(dir * distance)), vec2<i32>(0), dims - 1);
            let p2 = clamp(coord - vec2<i32>(round(dir * distance)), vec2<i32>(0), dims - 1);
            let a1 = linear_srgb_to_oklab(max(load_input(p1).rgb, vec3<f32>(0.0))).yz;
            let a2 = linear_srgb_to_oklab(max(load_input(p2).rgb, vec3<f32>(0.0))).yz;
            let seg = a2 - a1;
            let t = clamp(dot(lab.yz - a1, seg) / max(dot(seg, seg), 1.0e-8), 0.0, 1.0);
            nearest = min(nearest, length(lab.yz - (a1 + seg * t)));
        }
        fringe = smoothstep(0.3, 0.7, nearest / chroma);
    }
    let keep = (1.0 - clamp(smoothstep(0.0, DEFRINGE_RAMP, selected) * edge * DEFRINGE_STRENGTH, 0.0, 1.0))
        * (1.0 - clamp(local_amount * edge * fringe, 0.0, 1.0));
    return gamut_floor(oklab_to_linear_srgb(vec3<f32>(lab.x, lab.yz * keep)));
}

// How far an Oklab colour (ab) lies in the photo's selected Defringe hue
// ranges (only ranges with an amount count), 0…1.
fn defringe2_in_ranges(ab: vec2<f32>, purple: vec4<f32>, green: vec4<f32>, selected: vec2<f32>) -> f32 {
    let hue = (degrees(atan2(ab.y, ab.x)) + 360.0) % 360.0;
    return max(selected.x * in_hue_range(hue, purple.y, purple.z),
        selected.y * in_hue_range(hue, green.y, green.z));
}

fn apply_defringe2(color: vec3<f32>, coord: vec2<i32>, local: f32, protect: f32) -> vec3<f32> {
    let purple = adjustments.global.defringe[0];
    let green = adjustments.global.defringe[1];
    let lab = linear_srgb_to_oklab(gamut_floor(color));
    let chroma = length(lab.yz);
    if (chroma < 0.01) { return color; }
    let hue = (degrees(atan2(lab.z, lab.y)) + 360.0) % 360.0;
    let selected = protect * max(purple.x * in_hue_range(hue, purple.y, purple.z),
        green.x * in_hue_range(hue, green.y, green.z));
    let local_amount = max(local, 0.0);
    if (selected <= 0.0 && local_amount <= 0.0) { return color; }
    let pixel_scale = select(1.0, adjustments.global.detail_scale, adjustments.global.detail_scale > 0.0);
    let fringe = defringe2_fringe(coord, pixel_scale);
    if (fringe.x <= 0.0) { return color; }
    // The photo's amount reaches its full strength by about amount 7, a
    // layer's at +100 (any hue); together they combine like two filters.
    let global_share = smoothstep(0.0, DEFRINGE_RAMP, selected) * DEFRINGE2_STRENGTH;
    let local_share = local_amount * DEFRINGE2_STRENGTH;
    let share = clamp(fringe.x * (1.0 - (1.0 - global_share) * (1.0 - local_share)), 0.0, 1.0);
    // The pixel falls to the part of the explained colour along its hue and
    // turns by the part across it, as far as that part lies outside the
    // selected ranges (the D800's lavender sky by a spruce edge turns back
    // to the sky's blue, a thin branch against the sky goes dark slate). A
    // turn that leaves the colour in range only adds chroma there, so it is
    // dropped. The prediction comes from the input before colour noise
    // reduction (its chroma noise and CA rests were removed later), so the
    // turn is only taken where it leaves the ranges.
    let selected_at = vec2<f32>(step(1.0e-6, purple.x), step(1.0e-6, green.x));
    let u = lab.yz / chroma;
    let along = clamp(dot(fringe.yz, u), 0.0, chroma) * u;
    let across = fringe.yz - dot(fringe.yz, u) * u;
    let turned = along + (1.0 - defringe2_in_ranges(fringe.yz, purple, green, selected_at)) * across;
    let aim = mix(turned, along, defringe2_in_ranges(turned, purple, green, selected_at));
    return gamut_floor(oklab_to_linear_srgb(vec3<f32>(lab.x, mix(lab.yz, aim, share))));
}

// Capture One's Advanced Color Editor / Lightroom's Point Color on display
// values: every range selects colours around a sampled Oklab colour (hue
// window, chroma and lightness band, soft edges), evens them out towards
// the sample (uniformity) and shifts hue, chroma and lightness. Weights come
// from the colour before any range, so ranges do not cascade.
fn band_weight(x: f32, lo: f32, hi: f32, soft: f32) -> f32 {
    let feather = 0.5 * soft * max(hi - lo, 0.0) + 0.004;
    return smoothstep(lo - feather, lo + feather, x) * (1.0 - smoothstep(hi - feather, hi + feather, x));
}

struct ColorRange {
    a: vec4<f32>,
    b: vec4<f32>,
    s: vec4<f32>,
    u: vec4<f32>,
}

// Range r of the photo (layer 0) or of mask layer `layer - 1`.
// Indexed in place: binding the uniform array to a local first copied all
// of it (512 bytes) for every range and pixel, tripling the frame time.
fn color_range(layer: u32, r: u32) -> ColorRange {
    let i = r * 4u;
    if (layer == 0u) {
        return ColorRange(
            adjustments.global.color_ranges[i],
            adjustments.global.color_ranges[i + 1u],
            adjustments.global.color_ranges[i + 2u],
            adjustments.global.color_ranges[i + 3u],
        );
    }
    let l = layer - 1u;
    return ColorRange(
        adjustments.mask_adjustments[l].color_ranges[i],
        adjustments.mask_adjustments[l].color_ranges[i + 1u],
        adjustments.mask_adjustments[l].color_ranges[i + 2u],
        adjustments.mask_adjustments[l].color_ranges[i + 3u],
    );
}

fn color_range_weight(range: ColorRange, lab: vec3<f32>, chroma: f32, hue: f32) -> f32 {
    let a = range.a;
    let b = range.b;
    let soft = b.w;
    let d = abs(((hue - a.x) % 360.0 + 540.0) % 360.0 - 180.0);
    let wh = 1.0 - smoothstep(b.x * (1.0 - soft), b.x * (1.0 + soft), d);
    let wc = band_weight(chroma, b.y, b.z, soft);
    var wl = 1.0;
    if (a.w < 1.0) {
        wl = band_weight(lab.x, a.z - a.w, a.z + a.w, soft);
    }
    // Hue is undefined for greys.
    return wh * wc * wl * smoothstep(0.004, 0.015, chroma);
}

fn apply_color_ranges(display: vec3<f32>, layer: u32, count: u32) -> vec3<f32> {
    let lab = linear_srgb_to_oklab(display_to_linear(display));
    let chroma = length(lab.yz);
    let hue = (degrees(atan2(lab.z, lab.y)) + 360.0) % 360.0;
    var dh = 0.0;
    var chroma_scale = 1.0;
    var dc = 0.0;
    var dl = 0.0;
    for (var r = 0u; r < count; r = r + 1u) {
        let range = color_range(layer, r);
        let w = color_range_weight(range, lab, chroma, hue);
        if (w <= 0.0) { continue; }
        let to_sample = ((range.a.x - hue) % 360.0 + 540.0) % 360.0 - 180.0;
        dh += w * (range.u.x * to_sample + range.s.x);
        dc += w * range.u.y * (range.a.y - chroma);
        // Lightness scales (s.z at L 0.5): dark tones of the range are
        // lifted less and keep their depth, as in Lightroom's Point Color.
        dl += w * (range.u.z * (range.a.z - lab.x) + range.s.z * 2.0 * lab.x);
        chroma_scale *= max(1.0 + w * range.s.y, 0.0);
    }
    let new_chroma = max(chroma + dc, 0.0) * chroma_scale;
    let new_hue = radians(hue + dh);
    let out = vec3<f32>(clamp(lab.x + dl, 0.0, 1.0), new_chroma * cos(new_hue), new_chroma * sin(new_hue));
    return linear_to_display(oklab_to_linear_srgb(out));
}

fn color_range_view_weight(display: vec3<f32>, r: u32) -> f32 {
    let lab = linear_srgb_to_oklab(srgb_to_linear(clamp(display, vec3<f32>(0.0), vec3<f32>(1.0))));
    let chroma = length(lab.yz);
    let hue = (degrees(atan2(lab.z, lab.y)) + 360.0) % 360.0;
    return color_range_weight(color_range(0u, r), lab, chroma, hue);
}

// Lightroom's region tone curve, a 256-entry table per channel
// (region_curve.rs), on display values before the point curve.
fn region_curve_value(v: f32) -> f32 {
    let x = clamp(v, 0.0, 1.0) * 255.0;
    let i = min(u32(x), 254u);
    let f = x - f32(i);
    let a = adjustments.global.region_curve[i / 4u][i % 4u];
    let b = adjustments.global.region_curve[(i + 1u) / 4u][(i + 1u) % 4u];
    return mix(a, b, f);
}

fn apply_region_curve(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(region_curve_value(c.r), region_curve_value(c.g), region_curve_value(c.b));
}

// Lightroom's Calibration as Camera Raw renders it (calibration.rs): a
// white-keeping matrix on linear ProPhoto that turns and scales the
// primaries, then the shadows tint (less green in the shadows for magenta,
// less red and blue for green).
fn apply_camera_raw_calibration(color: vec3<f32>) -> vec3<f32> {
    let before = srgb_to_prophoto(color);
    var pro = adjustments.global.calibration_matrix * before;
    let keep = adjustments.global.calibration_luma.x;
    if (keep != 0.0) {
        let y_weights = vec3<f32>(0.2880402, 0.7118741, 0.0000857);
        let y0 = dot(before, y_weights);
        let y1 = dot(pro, y_weights);
        if (y1 > 1.0e-6) {
            pro *= max(y1 + keep * (y0 - y1), 0.0) / y1;
        }
    }
    let tint = adjustments.global.calibration_tint;
    if (tint.x != 0.0) {
        let y = max(dot(pro, vec3<f32>(0.2880402, 0.7118741, 0.0000857)), 0.0);
        let shadow = exp(-pow(y / tint.z, tint.w));
        let cut = tint.y * abs(tint.x) * shadow;
        if (tint.x > 0.0) {
            pro.y *= 1.0 - cut;
        } else {
            pro.x *= 1.0 - cut;
            pro.z *= 1.0 - cut;
        }
    }
    return prophoto_to_srgb(pro);
}

// Lightroom's post-crop vignette (Highlight Priority) on display values,
// fitted to Camera Raw (notes: reference/vignette.md): a smooth ramp over the
// frame-normalised elliptical distance d (roundness +1 turns it into a
// circle, negative roundness pushes it into the corners), darkening by
// multiplication or lightening towards white.
const VIGNETTE_GAIN: f32 = 1.32;
const VIGNETTE_AMOUNT_POWER: f32 = 0.731;
const VIGNETTE_LIGHTEN: f32 = 0.9;
const VIGNETTE_CENTRE: f32 = 0.958;
const VIGNETTE_CENTRE_PER_MIDPOINT: f32 = 0.677;
const VIGNETTE_WIDTH: f32 = 0.02;
const VIGNETTE_WIDTH_PER_FEATHER: f32 = 1.313;
const VIGNETTE_RAMP_POWER: f32 = 1.02;
const VIGNETTE_CIRCLE_SCALE: f32 = 0.864;
const VIGNETTE_CORNER_SCALE: f32 = 0.315;
const VIGNETTE_PROTECT_PIVOT: f32 = 0.6;
const VIGNETTE_PROTECT_POWER: f32 = 0.6;

fn apply_vignette(display: vec3<f32>, coord: vec2<f32>, dims: vec2<f32>) -> vec3<f32> {
    let a = adjustments.global.vignette_amount;
    let midpoint = adjustments.global.vignette_midpoint;
    let feather = adjustments.global.vignette_feather;
    let roundness = adjustments.global.vignette_roundness;
    let uv = (coord / dims - 0.5) * 2.0;
    let ellipse = length(uv);
    var d = ellipse;
    if (roundness >= 0.0) {
        let circle = length(vec2<f32>(uv.x * dims.x / dims.y, uv.y)) * VIGNETTE_CIRCLE_SCALE;
        d = mix(ellipse, circle, roundness);
    } else {
        d = ellipse * (1.0 + roundness * VIGNETTE_CORNER_SCALE);
    }
    let centre = VIGNETTE_CENTRE + VIGNETTE_CENTRE_PER_MIDPOINT * (midpoint - 0.5);
    let width = VIGNETTE_WIDTH + VIGNETTE_WIDTH_PER_FEATHER * feather;
    let t = clamp((d - centre) / width + 0.5, 0.0, 1.0);
    let ramp = pow(t * t * (3.0 - 2.0 * t), VIGNETTE_RAMP_POWER);
    let strength = VIGNETTE_GAIN * pow(abs(a), VIGNETTE_AMOUNT_POWER) * ramp;
    let c = display_unit(display);
    let style = adjustments.global.vignette_style.x;
    let luma = get_luma(c);
    if (a < 0.0) {
        // Highlight Priority: bright areas darken less (Camera Raw at the
        // frame edge, Amount −50: ×0.61 for dark tones, ×0.88 near white);
        // normalised to mid-tones, where the strength was fitted. Colour
        // Priority protects less; Paint Overlay darkens all tones alike and
        // a little less. Highlights spares bright areas further.
        var protect = 0.86;
        if (style < 2u) {
            let power = select(VIGNETTE_PROTECT_POWER, 0.5 * VIGNETTE_PROTECT_POWER, style == 1u);
            protect = pow(max(1.0 - luma, 0.0) / VIGNETTE_PROTECT_PIVOT, power);
            let highlights = f32(adjustments.global.vignette_style.y) / 1000.0;
            protect *= 1.0 - highlights * 0.65 * smoothstep(0.55, 1.0, luma);
        }
        return c * (1.0 - min(strength * protect, 1.0));
    }
    let lighten = VIGNETTE_LIGHTEN * select(select(1.0, 0.55, style == 1u), 0.33, style == 2u);
    return c + (vec3<f32>(1.0) - c) * min(strength * lighten, 1.0);
}

const GRAIN_GAIN: f32 = 1.93;
const GRAIN_FINE_BOOST: f32 = 2.0;

fn apply_local_contrast(
    processed_color_linear: vec3<f32>,
    blurred_color_input_space: vec3<f32>,
    amount: f32,
    is_raw: u32,
    mode: u32,
    threshold: f32
) -> vec3<f32> {
    if (amount == 0.0) {
        return processed_color_linear;
    }

    var blurred_color_linear: vec3<f32>;
    if (is_raw == 1u) {
        blurred_color_linear = blurred_color_input_space;
    } else {
        blurred_color_linear = srgb_to_linear(blurred_color_input_space);
    }

    if (amount < 0.0) {
        var blur_amount = -amount;
        if (mode == 0u) {
            blur_amount = blur_amount * 0.5;
        }
        return mix(processed_color_linear, blurred_color_linear, blur_amount);
    }

    let center_luma = get_luma(processed_color_linear);

    let shadow_threshold = select(0.03, 0.1, is_raw == 1u);
    let shadow_protection = smoothstep(0.0, shadow_threshold, center_luma);
    let highlight_protection = 1.0 - smoothstep(0.9, 1.0, center_luma);
    let midtone_mask = shadow_protection * highlight_protection;

    if (midtone_mask < 0.001) {
        return processed_color_linear;
    }

    let blurred_luma = get_luma(blurred_color_linear);
    let safe_center_luma = max(center_luma, 0.0001);
    let safe_blurred_luma = max(blurred_luma, 0.0001);

    let log_ratio = log2(safe_center_luma / safe_blurred_luma);
    var effective_amount = amount;

    if (mode == 0u) {
        let edge_magnitude = abs(log_ratio);
        let normalized_edge = clamp(edge_magnitude / 3.0, 0.0, 1.0);
        let edge_dampener = 1.0 - pow(normalized_edge, 0.5);
        let edge_mask = smoothstep(threshold * 0.5, threshold * 1.5, edge_magnitude);
        effective_amount = amount * edge_dampener * edge_mask * 0.8;
    } else {
        effective_amount = amount;
    }

    let contrast_factor = exp2(log_ratio * effective_amount);
    let final_color = processed_color_linear * contrast_factor;

    return mix(processed_color_linear, final_color, midtone_mask);
}

// Clarity and Structure as in Capture One and Lightroom: the luminance ratio
// to a blurred copy (the band above that blur's scale) is raised or lowered in
// log space, the same model in both directions. Protection is judged after
// exposure, so it does not depend on how the RAW was exposed: only the
// noise floor is spared. Large edges are soft-limited to keep halos down.
// Gains calibrated against Capture One 16 and Lightroom Classic exports at ±50
// (notes: reference/tone-controls.md): both lower local contrast less than they
// raise it; Structure sits between Lightroom's Texture and Capture One's
// Structure.
const CLARITY_GAIN_RAISE: f32 = 1.0;
const CLARITY_GAIN_LOWER: f32 = 0.25;
const STRUCTURE_GAIN_RAISE: f32 = 1.5;
const STRUCTURE_GAIN_LOWER: f32 = 0.8;

fn band_amount(value: f32, raise: f32, lower: f32) -> f32 {
    return value * select(lower, raise, value > 0.0);
}

fn apply_band_contrast(
    color_linear: vec3<f32>,
    blurred_input_space: vec3<f32>,
    amount: f32,
    is_raw: u32,
    exposure_gain: f32
) -> vec3<f32> {
    if (amount == 0.0) {
        return color_linear;
    }
    var blurred_linear = blurred_input_space;
    if (is_raw != 1u) {
        blurred_linear = srgb_to_linear(blurred_input_space);
    }
    let luma = max(get_luma(color_linear), 0.0001);
    let blurred_luma = max(get_luma(blurred_linear), 0.0001);
    let band = 2.0 * tanh(log2(luma / blurred_luma) * 0.5);
    let noise_floor = smoothstep(0.0, 0.004, luma * exposure_gain);
    return mix(color_linear, color_linear * exp2(band * amount), noise_floor);
}

// Clarity version 2 (clarity_base): amounts, the level range in EV over which
// a base sample counts, the ring spacing in units of the large blur's sigma
// and the small blur's weight.
const CLARITY2_GAIN_RAISE: f32 = 1.3;
const CLARITY2_GAIN_LOWER: f32 = 0.32;
const CLARITY_RANGE: f32 = 0.2;
const CLARITY_SIDE: f32 = 0.5;
const CLARITY_FINE_PRIOR: f32 = 0.12;
// The base a pixel's Clarity band (version 2) is measured against, in log2
// luminance: the large blur's mean log luminance at the pixel and on two
// rings of eight points around it, and the small blur's at the pixel, each
// weighted by how close it is to the pixel's own level. Near a narrow bright
// edge the samples on the pixel's own side count, so the edge does not pull
// the base of its darker surroundings up (the dark halo of a plain blur).
// The outer ring stays within the 128 px the blur tiles extend beyond their
// tile (gpu_processing.rs TILE_OVERLAP), so tiles join exactly.
// log2 luminance of a blur's colour as blur.wgsl's `log_luma` takes it.
fn blur_log_luma(c: vec3<f32>) -> f32 {
    var lin = clamp(c, vec3<f32>(-65504.0), vec3<f32>(65504.0));
    if (adjustments.global.is_raw_image != 1u) {
        let s = max(lin, vec3<f32>(0.0));
        lin = select(pow((s + 0.055) / 1.055, vec3<f32>(2.4)), s / 12.92, s <= vec3<f32>(0.04045));
    }
    return log2(max(dot(lin, vec3<f32>(0.2126, 0.7152, 0.0722)), 0.0001));
}

// The small blur's mean log2 luminance at `coords`: tone version 6 stores it
// against the log luminance of the blur's colour (blur.wgsl flag bit 2),
// for its precision in deep shadows.
fn small_blur_mean_log(coords: vec2<i32>) -> f32 {
    let s = textureLoad(clarity_blur_texture, coords, 0);
    if (adjustments.global.tone_version > 5.5) {
        return s.a + blur_log_luma(s.rgb);
    }
    return s.a;
}

fn clarity_base(coords: vec2<i32>, own_log: f32, scale: f32) -> f32 {
    let dims = vec2<i32>(textureDimensions(structure_blur_texture)) - vec2<i32>(1);
    let d = clamp(CLARITY_SIDE * 20.0 * scale, 1.0, 60.0);
    let dd = i32(round(d));
    let dg = i32(round(d * 0.7071));
    let offsets = array<vec2<i32>, 9>(
        vec2<i32>(0, 0), vec2<i32>(dd, 0), vec2<i32>(-dd, 0), vec2<i32>(0, dd), vec2<i32>(0, -dd),
        vec2<i32>(dg, dg), vec2<i32>(-dg, dg), vec2<i32>(dg, -dg), vec2<i32>(-dg, -dg));
    var sum = 0.0;
    var wsum = 0.0;
    for (var ring = 1; ring <= 2; ring = ring + 1) {
        for (var k = select(1u, 0u, ring == 1); k < 9u; k = k + 1u) {
            let g = textureLoad(structure_blur_texture, clamp(coords + offsets[k] * ring, vec2<i32>(0), dims), 0).a;
            let t = (g - own_log) / CLARITY_RANGE;
            let w = exp(-0.5 * t * t) + 1e-4;
            sum += w * g;
            wsum += w;
        }
    }
    let fine = small_blur_mean_log(coords);
    let tf = (fine - own_log) / CLARITY_RANGE;
    let wf = CLARITY_FINE_PRIOR * exp(-0.5 * tf * tf);
    return (sum + wf * fine) / (wsum + wf);
}

fn apply_band_contrast_log(
    color_linear: vec3<f32>,
    coords: vec2<i32>,
    scale: f32,
    amount: f32,
    exposure_gain: f32
) -> vec3<f32> {
    if (amount == 0.0) {
        return color_linear;
    }
    let luma = max(get_luma(color_linear), 0.0001);
    let own_log = log2(luma);
    let band = 2.0 * tanh((own_log - clarity_base(coords, own_log, scale)) * 0.5);
    let noise_floor = smoothstep(0.0, 0.004, luma * exposure_gain);
    return mix(color_linear, color_linear * exp2(band * amount), noise_floor);
}

// Clarity version 3 (`PRESENCE_V3`, `clarity3_base`): as version 2 with its
// two rings of large-blur samples twice as far out, a narrower level range,
// and a third ring of eight small-blur samples. Beside a strong edge every
// large-blur sample near the pixel is pulled towards the other side, so
// version 2's base still sat below a bright pixel next to a dark edge (a
// light halo) and above a dark one next to a bright edge; the small blur a
// few pixels away on the pixel's own side is not, and the narrow range lets
// only samples at the pixel's level count. Lowering Clarity keeps version
// 2 (at the slider atlas's level of both references; with the new base it
// took more fine detail than medium-scale contrast out of some photos).
// Its own functions so that older versions compile as before.
// Raising: version 2's gain × 1.2, the most at which no family of the atlas
// cells got worse than version 2's (more turned the tone bands further
// from both references).
const CLARITY3_GAIN_RAISE: f32 = 1.3 * 1.2;
const CLARITY3_RANGE: f32 = 0.12;
// Ring spacing in units of the large blur's sigma (version 2: 0.5).
const CLARITY3_SIDE: f32 = 1.0;
// The small-blur ring: its distance in units of the small blur's sigma and
// the weight of each of its samples (a large-blur sample weighs 1).
const CLARITY3_FINE_SIDE: f32 = 4.0;
const CLARITY3_FINE_WEIGHT: f32 = 0.5;

fn clarity3_base(coords: vec2<i32>, own_log: f32, scale: f32) -> f32 {
    let dims = vec2<i32>(textureDimensions(structure_blur_texture)) - vec2<i32>(1);
    let d = clamp(CLARITY3_SIDE * 20.0 * scale, 1.0, 60.0);
    let dd = i32(round(d));
    let dg = i32(round(d * 0.7071));
    let offsets = array<vec2<i32>, 9>(
        vec2<i32>(0, 0), vec2<i32>(dd, 0), vec2<i32>(-dd, 0), vec2<i32>(0, dd), vec2<i32>(0, -dd),
        vec2<i32>(dg, dg), vec2<i32>(-dg, dg), vec2<i32>(dg, -dg), vec2<i32>(-dg, -dg));
    var sum = 0.0;
    var wsum = 0.0;
    for (var ring = 1; ring <= 2; ring = ring + 1) {
        for (var k = select(1u, 0u, ring == 1); k < 9u; k = k + 1u) {
            let g = textureLoad(structure_blur_texture, clamp(coords + offsets[k] * ring, vec2<i32>(0), dims), 0).a;
            let t = (g - own_log) / CLARITY3_RANGE;
            let w = exp(-0.5 * t * t) + 1e-4;
            sum += w * g;
            wsum += w;
        }
    }
    let fine_dims = vec2<i32>(textureDimensions(clarity_blur_texture)) - vec2<i32>(1);
    let fd = clamp(CLARITY3_FINE_SIDE * 4.0 * scale, 1.0, 60.0);
    let fdd = i32(round(fd));
    let fdg = i32(round(fd * 0.7071));
    let fine_offsets = array<vec2<i32>, 8>(
        vec2<i32>(fdd, 0), vec2<i32>(-fdd, 0), vec2<i32>(0, fdd), vec2<i32>(0, -fdd),
        vec2<i32>(fdg, fdg), vec2<i32>(-fdg, fdg), vec2<i32>(fdg, -fdg), vec2<i32>(-fdg, -fdg));
    for (var k = 0u; k < 8u; k = k + 1u) {
        let g = small_blur_mean_log(clamp(coords + fine_offsets[k], vec2<i32>(0), fine_dims));
        let t = (g - own_log) / CLARITY3_RANGE;
        let w = CLARITY3_FINE_WEIGHT * exp(-0.5 * t * t);
        sum += w * g;
        wsum += w;
    }
    let fine = small_blur_mean_log(coords);
    let tf = (fine - own_log) / CLARITY3_RANGE;
    let wf = CLARITY_FINE_PRIOR * exp(-0.5 * tf * tf);
    return (sum + wf * fine) / (wsum + wf);
}

fn apply_band_contrast_log_v3(
    color_linear: vec3<f32>,
    coords: vec2<i32>,
    scale: f32,
    amount: f32,
    exposure_gain: f32
) -> vec3<f32> {
    if (amount == 0.0) {
        return color_linear;
    }
    let luma = max(get_luma(color_linear), 0.0001);
    let own_log = log2(luma);
    var base: f32;
    if (amount > 0.0) {
        base = clarity3_base(coords, own_log, scale);
    } else {
        base = clarity_base(coords, own_log, scale);
    }
    let band = 2.0 * tanh((own_log - base) * 0.5);
    let noise_floor = smoothstep(0.0, 0.004, luma * exposure_gain);
    return mix(color_linear, color_linear * exp2(band * amount), noise_floor);
}

// Clarity version 5: the band against the pixel's level plus its
// surroundings' offsets from that level, each softly clipped and fading out
// across strong steps before it is blurred (gpu crate `clarity_base` level
// fields, `shaders/clarity_levels.wgsl`; the tile's large blur holds that
// blurred offset D in alpha, read at the pixel's level in the input). The
// local mean where the surroundings are near the pixel's level, the
// pixel's own level where they are far: no structure is measured against
// the other side of a strong step, whatever its width. Version 3/4's
// normalised level weights found no sample at the level of a structure
// narrower than their rings (a lit post or twig against a dark room) and
// measured it against the dark: up to 24 L* at +50, over its whole width or
// in bands along its edges whose boundary followed the noise (VAUD1 F1);
// clipping blurred samples instead (this version's first form) drew wider
// halos inside wide bright areas. Inside a wide bright area on a darker
// ground Clarity still brightens softly towards the edges, within version
// 4's (up to 2.8 L* at +100 on the test charts against 3.8; notes:
// benchmark-results/clrim1-2026-11-29).
// The band is the blurred offsets alone (−D, read at the input's level as
// the fields were made): the processed pixel is not compared with the
// input's level, so the sharpening's and noise reduction's own changes are
// not raised. Both directions.
// Amounts: version 3's (raising) and version 2's (lowering) × 0.95, the
// largest that keeps the halo of a wide bright area on a moderately darker
// ground within version 4's (× 1.25 was closer to Camera Raw on CORP1 val
// but raised that halo to 3.5 L* at +100 against version 4's 3.0; notes:
// benchmark-results/clrim1-2026-11-29).
const CLARITY5_GAIN_RAISE: f32 = CLARITY3_GAIN_RAISE * 0.95;
const CLARITY5_GAIN_LOWER: f32 = CLARITY2_GAIN_LOWER * 0.95;

fn apply_band_contrast_log_v5(
    color_linear: vec3<f32>,
    coords: vec2<i32>,
    amount: f32,
    exposure_gain: f32
) -> vec3<f32> {
    if (amount == 0.0) {
        return color_linear;
    }
    let luma = max(get_luma(color_linear), 0.0001);
    let band = 2.0 * tanh(-textureLoad(structure_blur_texture, coords, 0).a * 0.5);
    let noise_floor = smoothstep(0.0, 0.004, luma * exposure_gain);
    return mix(color_linear, color_linear * exp2(band * amount), noise_floor);
}

// Lowered Clarity of `clarityVersion` 5 (`CLARITY_LOWER`; notes:
// benchmark-results/cldz1-2026-12-11 CLM-AT, cldm1-2026-12-11). A gain in EV
// on the scene-linear colour after Exposure, of three terms on the pixel's
// log luminance e and its fields (clarity_lower.wgsl, `clarity_lower_texture`):
//   the fine band   −a₁ · h · 2 tanh((e − B₁) / 2)   (B₁: guided filter, 1.2 %)
//   the coarse band −a₂ · h · 2 tanh((B₁ − B₂) / 2)  (B₂: guided filter, 2.5 %)
//   the glow        log2 G(2^e) − G(e), faded in above L* 4–20 (G: 1 % Gaussian)
// with amounts by the pixel's display lightness L* (the default tone curve of
// its level): a_i = 1 − exp(−max(L* − 12, 0) / τ_i), and h = 1 − 0.7 ·
// smoothstep(88, 99, L*) keeping small near-white areas bright. Strengths per
// term at −50 and −100, quadratic through 0 between them; fitted on half of
// the photo gate's val photos against Camera Raw, measured on the other half;
// the fine band's radius went from 0.8 % to 1.2 % (strength × 0.95) to halve
// the rims it left on medium grounds (notes: benchmark-results/
// cldfb1-2026-12-12).
// Known gap (G06): the edge band (Halo90) stays below Camera Raw's in the
// median, but it ends above Camera Raw's on 5 of 89 val photos at −50 and 6
// at −100, and more than the photo gate's 0.25 L* above it on 1 and 2 of
// them (at most 0.44 L*; none of the 36 chk photos), on lit edges against
// dark ground. The trade: against the 0.8 % band the change sits further
// from Camera Raw's (val −100 median 0.35 → 0.37 dE00, 55 of 89 photos
// worse, mean +0.015) and a sine probe's flattening moves away from Camera
// Raw's (rms 0.074 → 0.084), which missed CLDFB1's stop rule; shipping it for
// fewer halos was the coordinator's decision (2026-12-12) under the user's
// rule that the better result wins on Camera Raw's weak points such as halos
// (2026-12-11; notes: benchmark-results/cldm1-2026-12-11, cldfb1-2026-12-12).
const CLARITY_LOWER_TAU: vec2<f32> = vec2<f32>(45.0, 30.0);
const CLARITY_LOWER_FROM: f32 = 12.0;
const CLARITY_LOWER_K50: vec3<f32> = vec3<f32>(0.645463, 0.259682, 0.142419);
const CLARITY_LOWER_K100: vec3<f32> = vec3<f32>(1.074962, 0.426822, 0.194691);
const CLARITY_LOWER_E: vec2<f32> = vec2<f32>(-16.0, 4.0);

// Block side of `clarity_lower_texture` for a photo whose long edge is `long`
// pixels: the largest power of two up to a quarter of the block
// grid span (0.8 % of the long edge), at most 16 (clarity_lower.rs `block_step`).
fn clarity_lower_step(long: u32) -> u32 {
    let span = max(u32(round(0.008 * f32(long))), 1u);
    let quarter = max(span / 4u, 1u);
    return min(1u << firstLeadingBit(quarter), 16u);
}

// The log2 luminance the fields are made of (clarity_lower.wgsl `level_of`).
fn clarity_lower_level(c: vec3<f32>, is_raw: u32) -> f32 {
    var lin = clamp(c, vec3(-65504.0), vec3(65504.0));
    if (is_raw == 0u) {
        let s = max(lin, vec3<f32>(0.0));
        lin = select(pow((s + 0.055) / 1.055, vec3<f32>(2.4)), s / 12.92, s <= vec3<f32>(0.04045));
    }
    let y = dot(lin, vec3<f32>(0.2126, 0.7152, 0.0722));
    return clamp(log2(max(y, exp2(CLARITY_LOWER_E.x))), CLARITY_LOWER_E.x, CLARITY_LOWER_E.y);
}

// The fields at photo pixel `p`, bilinear between block centres: x the
// coefficients (A₁, B₁, A₂, B₂), y.x the glow.
fn clarity_lower_fields(p: vec2<i32>, step: u32) -> array<vec4<f32>, 2> {
    let f = f32(step);
    let origin = vec2<f32>(
        f32(adjustments.source_window.x / step),
        f32(adjustments.source_window.y / step)
    );
    let u = (vec2<f32>(p) + vec2<f32>(0.5)) / f - vec2<f32>(0.5) - origin;
    let b = floor(u);
    let t = u - b;
    let dims = vec2<i32>(textureDimensions(clarity_lower_texture));
    let rows = dims.y / 2;
    let last = vec2<i32>(dims.x, rows) - vec2<i32>(1);
    let b0 = clamp(vec2<i32>(b), vec2<i32>(0), last);
    let b1 = clamp(vec2<i32>(b) + vec2<i32>(1), vec2<i32>(0), last);
    var out: array<vec4<f32>, 2>;
    for (var k = 0; k < 2; k = k + 1) {
        let down = vec2<i32>(0, k * rows);
        let v00 = textureLoad(clarity_lower_texture, b0 + down, 0);
        let v10 = textureLoad(clarity_lower_texture, vec2<i32>(b1.x, b0.y) + down, 0);
        let v01 = textureLoad(clarity_lower_texture, vec2<i32>(b0.x, b1.y) + down, 0);
        let v11 = textureLoad(clarity_lower_texture, b1 + down, 0);
        out[k] = mix(mix(v00, v10, t.x), mix(v01, v11, t.x), t.y);
    }
    return out;
}

// The display L* the default tone curve gives a neutral scene level (EV,
// the curve's input; white at 0).
fn clarity_lower_lightness(level: f32) -> f32 {
    let position = clamp((level - DEFAULT_TONE_CURVE_START_EV) * 4.0, 0.0, 48.0);
    let i = min(u32(floor(position)), 47u);
    let display = mix(DEFAULT_TONE_CURVE[i], DEFAULT_TONE_CURVE[i + 1u], position - f32(i));
    return lstar_of_luma(exp2(display));
}

// The gain (EV) lowered Clarity `amount` (renderer value, below 0) gives the
// pixel `p` of colour `rgb` (scene-linear, after Exposure).
fn clarity_lower_gain(rgb: vec3<f32>, p: vec2<i32>, amount: f32, is_raw: u32) -> f32 {
    let long = max(adjustments.source_window.z, adjustments.source_window.w);
    let fields = clarity_lower_fields(p, clarity_lower_step(long));
    let e = clarity_lower_level(load_input(p).rgb, is_raw);
    let base1 = fields[0].x * e + fields[0].y;
    let base2 = fields[0].z * e + fields[0].w;
    let level = log2(max(get_luma(rgb), 1e-9)) + adjustments.global.baseline_exposure;
    let l = clarity_lower_lightness(level);
    let a = vec2<f32>(1.0) - exp(-vec2<f32>(max(l - CLARITY_LOWER_FROM, 0.0)) / CLARITY_LOWER_TAU);
    let keep = 1.0 - 0.7 * smoothstep(88.0, 99.0, l);
    let fine = -a.x * keep * 2.0 * tanh(clamp((e - base1) * 0.5, -9.0, 9.0));
    let coarse = -a.y * keep * 2.0 * tanh(clamp((base1 - base2) * 0.5, -9.0, 9.0));
    let glow = fields[1].x * smoothstep(4.0, 20.0, l);
    // Slider / 100 (the renderer value is slider / 125); a layer on top of
    // the photo's own may go beyond −100, up to −150.
    let u = clamp(-amount * 1.25, 0.0, 1.5);
    let k = (4.0 * CLARITY_LOWER_K50 - CLARITY_LOWER_K100) * u
        + (2.0 * CLARITY_LOWER_K100 - 4.0 * CLARITY_LOWER_K50) * (u * u);
    return k.x * fine + k.y * coarse + k.z * glow;
}

// Structure version 3 (`PRESENCE_V3`, `structure3_base`): the fine band in
// log luminance against the small blur at the pixel and on a ring of eight
// points around it (1.5 small-blur sigmas out), each weighted
// by how close its level is to the pixel's own (Gaussian over
// STRUCTURE3_RANGE EV). The plain small blur beside a strong edge is pulled
// towards the other side, so raising Structure darkened the dark side of
// bright edges into a rim and lowering it lifted that side; samples at the
// pixel's own level keep the base on its side. The amounts come from the
// CPU (`structure_amount_v3`).
const STRUCTURE3_RANGE: f32 = 0.2;

fn structure3_base(coords: vec2<i32>, own_log: f32, scale: f32) -> f32 {
    let dims = vec2<i32>(textureDimensions(clarity_blur_texture)) - vec2<i32>(1);
    let d = clamp(6.0 * scale, 1.0, 60.0);
    let dd = i32(round(d));
    let dg = i32(round(d * 0.7071));
    let offsets = array<vec2<i32>, 8>(
        vec2<i32>(dd, 0), vec2<i32>(-dd, 0), vec2<i32>(0, dd), vec2<i32>(0, -dd),
        vec2<i32>(dg, dg), vec2<i32>(-dg, dg), vec2<i32>(dg, -dg), vec2<i32>(-dg, -dg));
    let c = blur_log_luma(textureLoad(clarity_blur_texture, coords, 0).rgb);
    let tc = (c - own_log) / STRUCTURE3_RANGE;
    var wsum = exp(-0.5 * tc * tc) + 1e-4;
    var sum = wsum * c;
    for (var k = 0u; k < 8u; k = k + 1u) {
        let g = blur_log_luma(textureLoad(clarity_blur_texture, clamp(coords + offsets[k], vec2<i32>(0), dims), 0).rgb);
        let t = (g - own_log) / STRUCTURE3_RANGE;
        let w = exp(-0.5 * t * t) + 1e-4;
        sum += w * g;
        wsum += w;
    }
    return sum / wsum;
}

fn apply_structure_v3(
    color_linear: vec3<f32>,
    coords: vec2<i32>,
    scale: f32,
    amount: f32,
    exposure_gain: f32
) -> vec3<f32> {
    if (amount == 0.0) {
        return color_linear;
    }
    let luma = max(get_luma(color_linear), 0.0001);
    let own_log = log2(luma);
    let band = 2.0 * tanh((own_log - structure3_base(coords, own_log, scale)) * 0.5);
    let noise_floor = smoothstep(0.0, 0.004, luma * exposure_gain);
    return mix(color_linear, color_linear * exp2(band * amount), noise_floor);
}

// Structure version 4 (`STRUCTURE_V4`, `apply_structure_v4`): fixed-in-pixels
// two-scale edge-aware high-pass (fine σ 1.23 px + medium σ 17 px level
// fields from `texture_levels_texture`), evaluated at the post-detail pixel
// luminance so luminance noise reduction is not undone and dark high-ISO
// photos keep full range (floor 2^−11, noise floor scaled by baseline
// exposure). Notes: benchmark-results/tex1-2026-12-11.
const TEX_V4_FLOOR: f32 = 0.00048828125;
const TEX_V4_CLIP: f32 = 1.5;
const TEX_V4_EDGE: f32 = 1.2;
const TEX_V4_LEVEL_LO: f32 = -11.0;
const TEX_V4_LEVEL_STEP: f32 = 0.5;
const TEX_V4_LEVELS: u32 = 31u;
const TEX_V4_SIGMA1: f32 = 1.23;
const TEX_V4_W1: f32 = 0.11;
const TEX_V4_W2: f32 = 0.62;
// Amounts map structure_amount_v2(±100)/SCALES.structure (+29.5/125 = +0.236
// and −41.0/125 = −0.328) to the calibrated raising / lowering factors
// (+1.15 / −1.00).
const STRUCTURE4_GAIN_RAISE: f32 = 1.15 / 0.236;
const STRUCTURE4_GAIN_LOWER: f32 = 1.00 / 0.328;

fn tex_v4_psi(x: f32) -> f32 {
    let t = x / TEX_V4_EDGE;
    return TEX_V4_CLIP * tanh(clamp(x / TEX_V4_CLIP, -9.0, 9.0)) * exp(-0.5 * t * t);
}

fn tex_v4_input_log_luma(c: vec3<f32>, is_raw: u32) -> f32 {
    var lin = clamp(c, vec3<f32>(-65504.0), vec3<f32>(65504.0));
    if (is_raw != 1u) {
        let s = max(lin, vec3<f32>(0.0));
        lin = select(pow((s + 0.055) / 1.055, vec3<f32>(2.4)), s / 12.92, s <= vec3<f32>(0.04045));
    }
    return log2(max(get_luma(lin), 0.0001) + TEX_V4_FLOOR);
}

fn tex_v4_block_step(radius: u32) -> u32 {
    let q = (radius * 2u) / 8u;
    if (q <= 1u) { return 1u; }
    if (q <= 3u) { return 2u; }
    if (q <= 7u) { return 4u; }
    if (q <= 15u) { return 8u; }
    return 16u;
}

fn tex_v4_level_at(p: vec2<i32>, k: i32, step: u32) -> f32 {
    let f = f32(step);
    let origin = vec2<f32>(
        f32(adjustments.source_window.x / step),
        f32(adjustments.source_window.y / step)
    );
    let u = (vec2<f32>(p) + vec2<f32>(0.5)) / f - vec2<f32>(0.5) - origin;
    let b = floor(u);
    let t = u - b;
    let last = vec2<i32>(textureDimensions(texture_levels_texture)) - vec2<i32>(1);
    let b0 = clamp(vec2<i32>(b), vec2<i32>(0), last);
    let b1 = clamp(vec2<i32>(b) + vec2<i32>(1), vec2<i32>(0), last);
    let v00 = textureLoad(texture_levels_texture, b0, k, 0).r;
    let v10 = textureLoad(texture_levels_texture, vec2<i32>(b1.x, b0.y), k, 0).r;
    let v01 = textureLoad(texture_levels_texture, vec2<i32>(b0.x, b1.y), k, 0).r;
    let v11 = textureLoad(texture_levels_texture, b1, k, 0).r;
    return mix(mix(v00, v10, t.x), mix(v01, v11, t.x), t.y);
}

fn apply_structure_v4(
    color_linear: vec3<f32>,
    abs_coord: vec2<i32>,
    amount: f32,
    is_raw: u32,
    exposure_gain: f32
) -> vec3<f32> {
    if (amount == 0.0) {
        return color_linear;
    }
    let luma = max(get_luma(color_linear), 0.0001);
    let l_post = log2(luma + TEX_V4_FLOOR);
    let detail_scale = select(1.0, adjustments.global.detail_scale, adjustments.global.detail_scale > 0.0);

    // Medium scale (σ = 17 px in source pixels) from the cached level fields.
    let r2 = u32(max(floor(34.0 * detail_scale + 0.5), 1.0));
    let step = tex_v4_block_step(r2);
    let tf = clamp((l_post - TEX_V4_LEVEL_LO) / TEX_V4_LEVEL_STEP, 0.0, f32(TEX_V4_LEVELS - 1u));
    let k0 = min(i32(floor(tf)), i32(TEX_V4_LEVELS) - 2);
    let w_lvl = tf - f32(k0);
    let g0 = TEX_V4_LEVEL_LO + f32(k0) * TEX_V4_LEVEL_STEP;
    let g1 = g0 + TEX_V4_LEVEL_STEP;
    let d2 = -mix(
        tex_v4_level_at(abs_coord, k0, step) - tex_v4_psi(l_post - g0),
        tex_v4_level_at(abs_coord, k0 + 1, step) - tex_v4_psi(l_post - g1),
        w_lvl
    );

    // Fine scale (σ = 1.23 px in source pixels), exact ψ over the 7 × 7
    // neighbourhood of the input, skipping the centre tap (whose ψ(0) = 0)
    // so removed sensor noise at the centre pixel is not put back.
    var d1 = 0.0;
    let sigma1 = TEX_V4_SIGMA1 * detail_scale;
    if (sigma1 >= 0.25) {
        let reach = min(i32(ceil(2.5 * sigma1)), 3);
        let inv2s2 = 0.5 / (sigma1 * sigma1);
        let win_lo = vec2<i32>(adjustments.source_window.xy);
        let win_hi = win_lo + vec2<i32>(textureDimensions(input_texture)) - vec2<i32>(1);
        var sum = 0.0;
        var wsum = 1.0;
        for (var dy = -reach; dy <= reach; dy = dy + 1) {
            for (var dx = -reach; dx <= reach; dx = dx + 1) {
                if (dx == 0 && dy == 0) {
                    continue;
                }
                let r2_px = f32(dx * dx + dy * dy);
                let w = exp(-r2_px * inv2s2);
                wsum += w;
                let q = clamp(abs_coord + vec2<i32>(dx, dy), win_lo, win_hi);
                let lq = tex_v4_input_log_luma(load_input(q).rgb, is_raw);
                sum += w * tex_v4_psi(lq - l_post);
            }
        }
        d1 = -(sum / wsum);
    }

    let band = 2.0 * tanh((TEX_V4_W1 * d1 + TEX_V4_W2 * d2) * 0.5);
    let noise_floor = smoothstep(0.0, 0.004, luma * exposure_gain * exp2(adjustments.global.baseline_exposure));
    return mix(color_linear, color_linear * exp2(band * amount), noise_floor);
}

fn sharpen_perc(c: vec3<f32>, is_raw: u32) -> f32 {
    let y = max(get_luma(c), 0.0);
    if (is_raw == 1u) { return sqrt(y); }
    return y;
}

// Set by the luminance noise reduction for the sharpening that follows it
// at the same pixel: the input before noise reduction and the share of
// its finest band that stood out of the noise. Sharpening takes its
// high-pass from that input, weighted by the share; with its blur of the
// (noisy) input subtracted from the denoised pixel it put the removed
// noise back, more the stronger the noise reduction.
var<private> nr_active: bool = false;
var<private> nr_input: vec3<f32> = vec3<f32>(0.0);
var<private> nr_fine_keep: f32 = 1.0;
// Luminance the edge-preserving average took out of the kept finest band
// (luma_nr_edge_smooth): the sharpening does not lift that grain again.
var<private> nr_edge_removed: f32 = 0.0;
// Share of the sharpening a noise-like isolated extreme loses (luma_speck).
var<private> nr_speck_sharpen: f32 = 0.0;

/// The sharpening high-pass of `l` against `blur`, after noise reduction
/// from the input it started from.
fn sharpen_detail(l: f32, blur: f32, is_raw: u32) -> f32 {
    if (!nr_active) {
        return l - blur;
    }
    var l_in: f32;
    if (is_raw == 1u) {
        l_in = sqrt(max(get_luma(nr_input) - nr_edge_removed, 0.0));
    } else {
        l_in = get_luma(linear_to_srgb_extended(nr_input));
    }
    let d = (l_in - blur) * nr_fine_keep;
    if (nr_speck_sharpen > 0.0) {
        return d * (1.0 - nr_speck_sharpen);
    }
    return d;
}

const SHARPEN_GAIN: f32 = 1.2;
const FALLOFF_GAIN: f32 = 0.22;
const SHARPEN_RADIUS: f32 = 0.6;

// The variance per axis of the sampled Gaussian exp(-n² / 2σ²) over taps
// -reach…reach (the square kernels of the sharpening below).
fn sharpen_kernel_variance(sigma: f32, reach: i32) -> f32 {
    var w_sum = 1.0;
    var m_sum = 0.0;
    for (var n = 1; n <= reach; n = n + 1) {
        let w = exp(-f32(n * n) / (2.0 * sigma * sigma));
        w_sum += 2.0 * w;
        m_sum += 2.0 * f32(n * n) * w;
    }
    return m_sum / w_sum;
}

// The reach (taps each side) of the sharpening kernels at σ `sigma`.
fn sharpen_reach(radius: f32, tilt_active: bool, sigma: f32) -> i32 {
    return select(
        select(2, 3, tilt_active),
        min(i32(ceil(select(2.5, 5.0, tilt_active) * sigma)), 6),
        radius > 1.0,
    );
}

// The σ of a sampled Gaussian whose variance per axis is `v`.
fn sharpen_sigma_of_variance(v: f32) -> f32 {
    // From 0.6 px the sampled Gaussian's variance is σ² within 3 %.
    if (v >= 0.36) {
        return sqrt(v);
    }
    // Below, the σ whose taps at 1 and 2 px have variance v:
    // v = 2 (q + 4 q⁴) / (1 + 2 q + 2 q⁴), solved for q by fixed point.
    var t = v / (2.0 * (1.0 - v));
    for (var i = 0; i < 3; i = i + 1) {
        let t4 = t * t * t * t;
        t = (v + (2.0 * v - 8.0) * t4) / (2.0 * (1.0 - v));
    }
    return sqrt(-1.0 / (2.0 * log(max(t, 1.0e-12))));
}

// The frequency response (cycles per pixel `f`) of the sampled Gaussian
// exp(-n² / 2σ²) over taps -reach…reach, normalised, per axis.
fn sharpen_kernel_response(sigma: f32, reach: i32, f: f32) -> f32 {
    var w_sum = 1.0;
    var r_sum = 1.0;
    for (var n = 1; n <= reach; n = n + 1) {
        let w = exp(-f32(n * n) / (2.0 * sigma * sigma));
        w_sum += 2.0 * w;
        r_sum += 2.0 * w * cos(6.2831853 * f32(n) * f);
    }
    return r_sum / w_sum;
}

// A reduced render's kernel when the scaled export kernel is narrow (σ'
// below 1 px, where a sampled Gaussian's response departs from it): seven
// taps per axis, x = 1 when used and (1, y, z, w) the taps from the centre
// out. They keep the export kernel's variance at the reduced scale (its
// response to coarse detail, where Detail's two bands nearly cancel and
// the sign of what is left matters) and its response at ¼ and ½ cycle per
// reduced pixel. A sampled Gaussian of the same variance (`sharpen_sigma`)
// has the right response only for coarse detail: at Detail 100 a third of
// the export's sharpening was left.
fn sharpen_fir(sigma_full: f32, reach: i32, detail_scale: f32) -> vec4<f32> {
    let v = sharpen_kernel_variance(sigma_full, reach) * detail_scale * detail_scale;
    if (detail_scale >= 1.0 || v >= 1.0) {
        return vec4<f32>(0.0);
    }
    let g1 = sharpen_kernel_response(sigma_full, reach, 0.25 * detail_scale);
    let g2 = sharpen_kernel_response(sigma_full, reach, 0.5 * detail_scale);
    // c0 + 2 (c1 + c2 + c3) = 1, 2 (c1 + 4 c2 + 9 c3) = v,
    // c0 - 2 c2 = g1, c0 - 2 c1 + 2 c2 - 2 c3 = g2.
    let odd = (1.0 - g2) / 4.0;
    let even = (1.0 + g2) / 2.0;
    let c0 = (even + g1) / 2.0;
    let c2 = (even - g1) / 4.0;
    let c3 = (v - 8.0 * c2 - 2.0 * odd) / 16.0;
    let c1 = odd - c3;
    return vec4<f32>(1.0, c1 / c0, c2 / c0, c3 / c0);
}

// The weight at (x, y): `fir`'s taps when it is used, else `gaussian`.
fn sharpen_weight(fir: vec4<f32>, gaussian: f32, x: i32, y: i32) -> f32 {
    return select(gaussian, sharpen_tap(fir, x) * sharpen_tap(fir, y), fir.x > 0.5);
}

fn sharpen_tap(fir: vec4<f32>, n: i32) -> f32 {
    let a = abs(n);
    return select(select(select(0.0, fir.w, a == 3), fir.z, a == 2), select(fir.y, 1.0, a == 0), a <= 1);
}

// The sum of `fir`'s weights over its 7 x 7 taps.
fn sharpen_fir_sum(fir: vec4<f32>) -> f32 {
    let line = 1.0 + 2.0 * (fir.y + fir.z + fir.w);
    return line * line;
}

// The sharpening kernel's σ (`sigma_full` the full-resolution σ in pixels,
// `reach` the full-resolution kernel's taps each side) in a render at
// `detail_scale` (render pixels per original pixel; 1 for exports, which
// keep max(σ, 0.25) unchanged). A reduced render (preview, thumbnail)
// blurs with a sampled Gaussian whose variance is the export kernel's
// scaled to its pixels, so sharpening the reduced frame shows what
// sharpening the full frame and scaling it down shows. A σ scaled directly
// fell below the pixel: the kernel was the pixel itself and Radius 1 left a
// 2070 px fit view unsharpened (notes: benchmark-results/
// tpx-thumb-parity-2026-11-12).
fn sharpen_sigma(sigma_full: f32, detail_scale: f32, reach: i32) -> f32 {
    if (detail_scale >= 1.0) {
        return max(sigma_full * detail_scale, 0.25);
    }
    return sharpen_sigma_of_variance(sharpen_kernel_variance(sigma_full, reach) * detail_scale * detail_scale);
}

// The Detail band's wide kernel (2σ at full resolution) as 2σ'² for the
// exponent: 8σ² for exports, in a reduced render the variance of the
// full-resolution wide kernel (over its `reach`) scaled like the narrow
// one; twice the reduced σ was three times too wide there and took the
// fine band back out.
fn sharpen_wide_den(sigma_full: f32, sigma: f32, detail_scale: f32, reach: i32) -> f32 {
    if (detail_scale >= 1.0) {
        return 8.0 * sigma * sigma;
    }
    let wide = sharpen_sigma_of_variance(sharpen_kernel_variance(2.0 * sigma_full, reach) * detail_scale * detail_scale);
    return 2.0 * wide * wide;
}
const SHARPEN_PROGRESSION: f32 = 0.8;
const SHARPEN_HALO_LIMIT: f32 = 0.08;
const SHARPEN_THRESHOLD_SCALE: f32 = 0.01;
// Detail -> exp2 exponent per 25 units for the halo limit and the gain,
// and Masking -> neighbourhood spread threshold per unit (fitted to Camera
// Raw, notes: reference/detail.md).
const SHARPEN_DETAIL_HALO_LOW: f32 = 0.5;
const SHARPEN_DETAIL_HALO_HIGH: f32 = -0.3;
const SHARPEN_DETAIL_GAIN_LOW: f32 = 1.18;
const SHARPEN_DETAIL_GAIN_HIGH: f32 = 0.4;
const SHARPEN_MASK_SCALE: f32 = 0.0004;
// Detail above 25 tilts the response towards the finest band, as Camera
// Raw's does (Detail 100: fine ×1.81, coarse ×1.18 of its default gain;
// more gain alone lifted all bands ×1.52): with d = (Detail − 25) / 25 the
// band between the σ and 2σ blurs is taken out of the signal at tilt and
// the gain rises by (1 + d)^fine, where tilt = scale·d^exponent, growing
// with the amount by (amount / 0.8)^amount_exponent (Camera Raw's coarse
// band barely grows from Amount 40 to 80 at Detail 100). A narrower kernel cannot do it: below
// about 0.5 px a sampled Gaussian is nearly the pixel itself.
const SHARPEN_DETAIL_TILT: f32 = 0.096;
const SHARPEN_DETAIL_TILT_EXPONENT: f32 = 0.53;
const SHARPEN_DETAIL_FINE: f32 = 0.15;
const SHARPEN_DETAIL_TILT_AMOUNT: f32 = 0.87;
// Below 25 the band is added instead (Camera Raw's Detail 0 keeps relatively
// more of the coarse bands: 0.43 / 0.48 / 0.57), at low·(−d).
const SHARPEN_DETAIL_TILT_LOW: f32 = 0.21;
// At high Detail the halo limit also tightens with the amount by
// (amount / 0.8)^(−halo_amount·d/3) (Camera Raw's edge overshoot grows only
// ×1.15 from Amount 40 to 80 at Detail 100).
const SHARPEN_DETAIL_HALO_AMOUNT: f32 = 0.6;
// Above Detail 25 the halo limiter's knee hardens towards this exponent
// (d / (1 + (|d| / limit)^n)^(1/n), n from 1 at Detail 25): fine texture
// passes almost unchanged while strong edges saturate, so the limit can
// keep Camera Raw's small edge overshoot without costing texture.
const SHARPEN_DETAIL_KNEE: f32 = 3.0;
// Above Detail 25 the gain also drops where the neighbourhood's spread
// (perceptual levels) exceeds `edge_spread` (0.03: medium edges carry
// halos too): by 1 / (1 + edge·d/3·(amount /
// 0.8)^a·(spread / edge_spread − 1)). Strong edges, where halos form, get
// less; fine texture, whose spread is small, keeps its gain. The amount
// enters as (amount / 0.8)^edge_amount.
const SHARPEN_EDGE_SPREAD: f32 = 0.03;
const SHARPEN_EDGE_DAMP: f32 = 1.0;
const SHARPEN_EDGE_AMOUNT: f32 = 2.0;

fn apply_sharpen(
    color: vec3<f32>,
    b1_in: vec3<f32>,
    b2_in: vec3<f32>,
    coords_i: vec2<i32>,
    amount: f32,
    threshold: f32,
    is_raw: u32
) -> vec3<f32> {
    if (abs(amount) < 0.0005) {
        return color;
    }

    if (amount < 0.0) {
        var b1_lin = b1_in;
        if (is_raw == 0u) { b1_lin = srgb_to_linear(b1_in); }
        return mix(color, b1_lin, clamp(-amount * 0.5, 0.0, 1.0));
    }

    let extended = adjustments.global.sharpen_radius_offset != 0.0
        || adjustments.global.sharpen_detail_offset != 0.0
        || adjustments.global.sharpen_masking > 0.0;
    // Response 2 (`sharpen_falloff.w`) away from Amount 40 with the other
    // controls at their defaults, where it equals the default path below;
    // response 3 at every amount (its lightness weight differs there too).
    let response = adjustments.global.sharpen_falloff.w;
    // Response 4 differs from 3 only below Radius 1 or with Masking.
    // Response 5 differs from 4 only with Masking.
    // Response 7 differs from 6 only with Masking, on RAW photos.
    // Response 8 differs from 7 on RAW photos with a measured noise level.
    // Response 9 differs from 8 only beside highlights rendered near white.
    if (SHARPEN_V8 && response >= 9.0 && is_raw == 1u && adjustments.global.noise_level > 0.0) {
        return apply_sharpen_v9(color, coords_i, amount, threshold, is_raw);
    }
    if (SHARPEN_V8 && response >= 8.0 && is_raw == 1u && adjustments.global.noise_level > 0.0) {
        return apply_sharpen_v8(color, coords_i, amount, threshold, is_raw);
    }
    if (SHARPEN_V7 && response >= 7.0 && adjustments.global.sharpen_masking > 0.0 && is_raw == 1u) {
        return apply_sharpen_v7(color, coords_i, amount, threshold, is_raw);
    }
    if (response >= 5.0 && adjustments.global.sharpen_masking > 0.0) {
        return apply_sharpen_v5(color, coords_i, amount, threshold, is_raw);
    }
    if (response >= 4.0 && (adjustments.global.sharpen_radius_offset < 0.0 || adjustments.global.sharpen_masking > 0.0)) {
        return apply_sharpen_v4(color, coords_i, amount, threshold, is_raw);
    }
    if (response >= 3.0 || (response >= 2.0 && (extended || abs(amount - 0.8) > 1e-6))) {
        return apply_sharpen_v2(color, coords_i, amount, threshold, is_raw);
    }
    // Lightroom's Radius / Detail / Masking away from their defaults
    // (1.0 / 25 / 0) take the extended path; the default path below is the
    // calibrated one, unchanged, so default exports stay bit-identical.
    if (adjustments.global.sharpen_radius_offset != 0.0
        || adjustments.global.sharpen_detail_offset != 0.0
        || adjustments.global.sharpen_masking > 0.0) {
        return apply_sharpen_extended(color, b1_in, b2_in, coords_i, amount, threshold, is_raw);
    }
    var color_enc = color;
    if (is_raw == 0u) {
        color_enc = linear_to_srgb_extended(color);
    }
    let l = select(get_luma(color_enc), sqrt(max(get_luma(color), 0.0)), is_raw == 1u);

    // Lightroom-like capture sharpening (notes: reference/detail.md): an
    // unsharp mask of perceptual luminance with a 0.6 px Gaussian, which
    // matches Lightroom's radius 1.0 and Detail 25 on its band gains; large
    // differences are limited softly to Lightroom's halo strength, and
    // Threshold keeps noise from being sharpened. The radius is in original
    // pixels, so scaled-down previews show it smaller, as in Lightroom.
    let detail_scale = select(1.0, adjustments.global.detail_scale, adjustments.global.detail_scale > 0.0);
    let sigma = select(sharpen_sigma(SHARPEN_RADIUS, detail_scale, 2), max(SHARPEN_RADIUS * detail_scale, 0.25), LEGACY_DETAIL_SCALE);
    let dims_s = vec2<i32>(input_dims()) - vec2<i32>(1);
    var blur_sum = 0.0;
    var blur_w = 0.0;
    for (var sy = -2; sy <= 2; sy = sy + 1) {
        for (var sx = -2; sx <= 2; sx = sx + 1) {
            let w = exp(-f32(sx * sx + sy * sy) / (2.0 * sigma * sigma));
            let c = clamp(coords_i + vec2<i32>(sx, sy), vec2<i32>(0), dims_s);
            blur_sum += sharpen_perc(load_input(c).rgb, is_raw) * w;
            blur_w += w;
        }
    }
    let d = sharpen_detail(l, blur_sum / blur_w, is_raw);
    let t_gate = max(threshold * SHARPEN_THRESHOLD_SCALE, 1e-4);
    let gate = smoothstep(t_gate * 0.2, t_gate, abs(d));
    // Halos grow linearly with the amount in Lightroom while fine
    // detail grows faster, so the limit shrinks with the progression.
    let halo_limit = SHARPEN_HALO_LIMIT / (1.0 + SHARPEN_PROGRESSION * amount);
    let limited = d / (1.0 + abs(d) / halo_limit);
    // Lightroom's response grows faster than the amount (80 gives three
    // times the fine-detail gain of 40).
    let strength = amount * (1.0 + SHARPEN_PROGRESSION * amount) * SHARPEN_GAIN;
    let l_sharp = max(l + limited * gate * strength, l * 0.4);
    let shadow_floor_lr = select(0.03, 0.10, is_raw == 1u);
    let protect = smoothstep(0.0, shadow_floor_lr, l) * (1.0 - smoothstep(0.92, 1.0, l));
    let l_out = max(mix(l, l_sharp, protect), 0.0);
    let ratio_lr = l_out / max(l, 1e-4);
    if (is_raw == 1u) {
        return color * (ratio_lr * ratio_lr);
    }
    return srgb_to_linear(max(color_enc * ratio_lr, vec3<f32>(0.0)));
}

fn apply_sharpen_extended(
    color: vec3<f32>,
    b1_in: vec3<f32>,
    b2_in: vec3<f32>,
    coords_i: vec2<i32>,
    amount: f32,
    threshold: f32,
    is_raw: u32
) -> vec3<f32> {
    if (abs(amount) < 0.0005) {
        return color;
    }

    if (amount < 0.0) {
        var b1_lin = b1_in;
        if (is_raw == 0u) { b1_lin = srgb_to_linear(b1_in); }
        return mix(color, b1_lin, clamp(-amount * 0.5, 0.0, 1.0));
    }

    var color_enc = color;
    if (is_raw == 0u) {
        color_enc = linear_to_srgb_extended(color);
    }
    let l = select(get_luma(color_enc), sqrt(max(get_luma(color), 0.0)), is_raw == 1u);

    // Lightroom-like capture sharpening (notes: reference/detail.md): an
    // unsharp mask of perceptual luminance with a 0.6 px Gaussian, which
    // matches Lightroom's radius 1.0 and Detail 25 on its band gains; large
    // differences are limited softly to Lightroom's halo strength, and
    // Threshold keeps noise from being sharpened. The radius is in original
    // pixels, so scaled-down previews show it smaller, as in Lightroom.
    // Lightroom's Radius (0.5-3), Detail (0-100) and Masking (0-100), kept
    // as offsets from its defaults 1.0 / 25 / 0 (fitted to Camera Raw,
    // notes: reference/detail.md).
    let radius = 1.0 + adjustments.global.sharpen_radius_offset;
    let detail = (adjustments.global.sharpen_detail_offset) / 25.0;
    let masking = adjustments.global.sharpen_masking;
    let detail_scale = select(1.0, adjustments.global.detail_scale, adjustments.global.detail_scale > 0.0);
    // Below 1 the kernel narrows with the square root (a linear one left
    // almost nothing at 0.5); the gain is normalised so that, as in Camera
    // Raw, the radius moves the response between bands rather than scaling it.
    let radius_shape = select(sqrt(radius), radius, radius >= 1.0);
    let radius_gain = select(pow(radius, -0.75), pow(radius, -0.85), radius >= 1.0);
    let tilt = select(
        SHARPEN_DETAIL_TILT_LOW * detail,
        SHARPEN_DETAIL_TILT * pow(max(detail, 1e-6), SHARPEN_DETAIL_TILT_EXPONENT)
            * pow(amount / 0.8, SHARPEN_DETAIL_TILT_AMOUNT),
        detail > 0.0,
    );
    let full_reach = sharpen_reach(radius, tilt != 0.0, max(SHARPEN_RADIUS * radius_shape, 0.25));
    let sigma = select(
        sharpen_sigma(SHARPEN_RADIUS * radius_shape, detail_scale, full_reach),
        max(SHARPEN_RADIUS * detail_scale * radius_shape, 0.25),
        LEGACY_DETAIL_SCALE,
    );
    let wide_den = sharpen_wide_den(SHARPEN_RADIUS * radius_shape, sigma, detail_scale, full_reach);
    let narrow_fir = sharpen_fir(SHARPEN_RADIUS * radius_shape, full_reach, detail_scale);
    let wide_fir = sharpen_fir(2.0 * SHARPEN_RADIUS * radius_shape, full_reach, detail_scale);
    let scaled_reach = select(
        select(2, 3, tilt != 0.0),
        min(i32(ceil(select(2.5, 5.0, tilt != 0.0) * sigma)), 6),
        radius > 1.0,
    );
    let reach = select(max(scaled_reach, select(0, 3, narrow_fir.x > 0.5 || wide_fir.x > 0.5)), scaled_reach, LEGACY_DETAIL_SCALE);
    var wide_sum = 0.0;
    var wide_w = 0.0;

    let dims_s = vec2<i32>(input_dims()) - vec2<i32>(1);
    var blur_sum = 0.0;
    var blur_sq = 0.0;
    var blur_w = 0.0;
    for (var sy = -reach; sy <= reach; sy = sy + 1) {
        for (var sx = -reach; sx <= reach; sx = sx + 1) {
            let w = select(
                sharpen_weight(narrow_fir, exp(-f32(sx * sx + sy * sy) / (2.0 * sigma * sigma)), sx, sy),
                exp(-f32(sx * sx + sy * sy) / (2.0 * sigma * sigma)),
                LEGACY_DETAIL_SCALE,
            );
            let c = clamp(coords_i + vec2<i32>(sx, sy), vec2<i32>(0), dims_s);
            let p = sharpen_perc(load_input(c).rgb, is_raw);
            blur_sum += p * w;
            blur_sq += p * p * w;
            blur_w += w;
            if (tilt != 0.0) {
                let w2 = select(
                    sharpen_weight(wide_fir, exp(-f32(sx * sx + sy * sy) / wide_den), sx, sy),
                    exp(-f32(sx * sx + sy * sy) / (8.0 * sigma * sigma)),
                    LEGACY_DETAIL_SCALE,
                );
                wide_sum += p * w2;
                wide_w += w2;
            }
        }
    }
    var d = sharpen_detail(l, blur_sum / blur_w, is_raw);
    if (tilt != 0.0) {
        // The band of the input around the pixel, kept where noise
        // reduction kept the detail.
        let band = (blur_sum / blur_w - wide_sum / wide_w) * select(1.0, nr_fine_keep, nr_active);
        d -= tilt * band;
    }
    let t_gate = max(threshold * SHARPEN_THRESHOLD_SCALE, 1e-4);
    var gate = smoothstep(t_gate * 0.2, t_gate, abs(d));
    // Masking: sharpen only where the neighbourhood varies more than a
    // threshold that rises with the slider (edges, not flat areas or noise).
    if (masking > 0.0) {
        let mean = blur_sum / blur_w;
        let spread = sqrt(max(blur_sq / blur_w - mean * mean, 0.0));
        let t_mask = masking * sqrt(masking / 50.0) * SHARPEN_MASK_SCALE;
        gate *= smoothstep(0.5 * t_mask, 1.5 * t_mask, spread);
        if (SHARPEN_VIEW && adjustments.global.show_clipping == SHARPEN_VIEW_MASK) {
            return sharpen_view_mark(smoothstep(0.5 * t_mask, 1.5 * t_mask, spread));
        }
    }
    if (detail > 0.0) {
        let mean_e = blur_sum / blur_w;
        let spread_e = sqrt(max(blur_sq / blur_w - mean_e * mean_e, 0.0));
        let excess = max(spread_e / SHARPEN_EDGE_SPREAD - 1.0, 0.0);
        gate /= 1.0 + SHARPEN_EDGE_DAMP * detail / 3.0 * pow(amount / 0.8, SHARPEN_EDGE_AMOUNT) * excess;
    }
    // Halos grow linearly with the amount in Lightroom while fine
    // detail grows faster, so the limit shrinks with the progression;
    // Detail lifts the limit and the gain (Lightroom's halo suppression).
    let halo_limit = SHARPEN_HALO_LIMIT / (1.0 + SHARPEN_PROGRESSION * amount)
        * exp2(select(SHARPEN_DETAIL_HALO_LOW, SHARPEN_DETAIL_HALO_HIGH, detail > 0.0) * detail)
        * pow(amount / 0.8, -SHARPEN_DETAIL_HALO_AMOUNT * max(detail, 0.0) / 3.0);
    let knee = 1.0 + (SHARPEN_DETAIL_KNEE - 1.0) * clamp(detail / 3.0, 0.0, 1.0);
    let limited = d / pow(1.0 + pow(abs(d) / halo_limit, knee), 1.0 / knee);
    // Lightroom's response grows faster than the amount (80 gives three
    // times the fine-detail gain of 40).
    let detail_gain = select(exp2(SHARPEN_DETAIL_GAIN_LOW * detail), pow(1.0 + detail, SHARPEN_DETAIL_GAIN_HIGH), detail > 0.0);
    let strength = amount * (1.0 + SHARPEN_PROGRESSION * amount) * SHARPEN_GAIN
        * detail_gain * radius_gain * pow(1.0 + max(detail, 0.0), SHARPEN_DETAIL_FINE);
    let l_sharp = max(l + limited * gate * strength, l * 0.4);
    let shadow_floor_lr = select(0.03, 0.10, is_raw == 1u);
    let protect = smoothstep(0.0, shadow_floor_lr, l) * (1.0 - smoothstep(0.92, 1.0, l));
    let l_out = max(mix(l, l_sharp, protect), 0.0);
    let ratio_lr = l_out / max(l, 1e-4);
    if (is_raw == 1u) {
        return color * (ratio_lr * ratio_lr);
    }
    return srgb_to_linear(max(color_enc * ratio_lr, vec3<f32>(0.0)));
}

// Sharpening response 2 (`sharpenVersion` 2, notes: reference/detail.md
// "Sharpening response 2"). Version 1 let the halo ceiling (limit ×
// strength) grow linearly with the amount, and the Detail tilt and edge
// damping without bound: above Amount 80 its halos reached twice Camera
// Raw's and the coarse band inverted at Detail 100. Here the unsharp mask
// x = g·d is limited to a ceiling H, delta = x / (1 + (|x| / H)^n)^(1/n),
// with r = amount / 0.8 (slider / 40):
// - g ∝ r^q: the small-signal gain grows as Camera Raw's does on low-contrast
//   detail (q 1.75 from Detail 25 up, falling to 0.9 at Detail 0);
// - H ∝ r^0.05: Camera Raw's halos barely grow with the amount;
// - the Detail tilt stops growing at r = 1.4, and below Detail 100 the
//   amount adds a tilt of its own (0.1 per r above 1, fading out towards
//   Detail 100): Camera Raw's medium and coarse bands lag the fine one at
//   high amounts at every Detail;
// - Detail's gain is concave between 25 and 100 (Detail 50 was 10 % strong);
// - edge damping grows with r instead of r².
// At Amount 40, Detail 25, Radius 1, Masking 0 every factor is 1 and the
// maths is the default path's; `apply_sharpen` keeps that path there.
// Subtract the default amount before dividing so approximate GPU division
// cannot enable the wider kernel at Amount 40 and neutral Detail.
const SHARPEN_V2_GAIN_PROGRESSION: f32 = 1.75;
const SHARPEN_V2_GAIN_PROGRESSION_LOW: f32 = 0.85;
const SHARPEN_V2_HALO_AMOUNT: f32 = 0.05;
const SHARPEN_V2_TILT_AMOUNT_CAP: f32 = 1.4;
const SHARPEN_V2_TILT_FROM_AMOUNT: f32 = 0.1;
const SHARPEN_V2_DETAIL_CONCAVE: f32 = 0.5;
const SHARPEN_V2_EDGE_AMOUNT: f32 = 1.0;
// The default path's gain and halo ceiling at Amount 40: 1.2 · 0.8 · (1 + 0.8 · 0.8)
// and 0.08 / (1 + 0.8 · 0.8) times that gain.
const SHARPEN_V2_GAIN_40: f32 = 1.5744;
const SHARPEN_V2_HALO_40: f32 = 0.0768;
// Response 3 (`sharpenVersion` 3, notes: reference/detail.md "Sharpening
// response 3"): response 2 weighted by lightness. Camera Raw's sharpening
// gain on flat and textured areas alike falls towards the shadows (output
// Oklab L 10–20: about a fifth of its mid-tone gain, 20–30 half) and holds
// up in the highlights, at every Amount and Detail; response 2's was the
// same at every lightness, so it sharpened shadow noise up to five times
// as strongly as Camera Raw and drew dark rims around bright detail in
// shadows. The weight rises from 0 to 1 over the shadow range of the
// perceptual luminance `l` (0.03–0.27 lands at output L 15–45 through the
// default tone curve) and lifts the highlights (from l 0.4, about output
// L 70) by up to 1 + lift, where Rawtonic's gain had fallen below Camera
// Raw's after the tone curve's shoulder.
const SHARPEN_V3_SHADOW_LO: f32 = 0.03;
const SHARPEN_V3_SHADOW_HI: f32 = 0.27;
const SHARPEN_V3_HIGHLIGHT_LO: f32 = 0.4;
const SHARPEN_V3_HIGHLIGHT_HI: f32 = 0.65;
const SHARPEN_V3_HIGHLIGHT_LIFT: f32 = 1.0;

fn apply_sharpen_v2(
    color: vec3<f32>,
    coords_i: vec2<i32>,
    amount: f32,
    threshold: f32,
    is_raw: u32
) -> vec3<f32> {
    var color_enc = color;
    if (is_raw == 0u) {
        color_enc = linear_to_srgb_extended(color);
    }
    let l = select(get_luma(color_enc), sqrt(max(get_luma(color), 0.0)), is_raw == 1u);

    let radius = 1.0 + adjustments.global.sharpen_radius_offset;
    let detail = adjustments.global.sharpen_detail_offset / 25.0;
    let masking = adjustments.global.sharpen_masking;
    let detail_scale = select(1.0, adjustments.global.detail_scale, adjustments.global.detail_scale > 0.0);
    let radius_shape = select(sqrt(radius), radius, radius >= 1.0);
    let radius_gain = select(pow(radius, -0.75), pow(radius, -0.85), radius >= 1.0);
    let r = amount / 0.8;
    let r_above = max(amount - 0.8, 0.0) / 0.8;
    let detail_up = clamp(detail / 3.0, 0.0, 1.0);
    // Below Radius 1 the σ blur is nearly the pixel itself and the band
    // outweighs the signal: the tilts towards the fine band fall to half by
    // Radius 0.5.
    let tilt_radius = 0.5 + 0.5 * clamp(2.0 * radius - 1.0, 0.0, 1.0);
    let tilt = select(
        SHARPEN_DETAIL_TILT_LOW * detail,
        SHARPEN_DETAIL_TILT * pow(max(detail, 1e-6), SHARPEN_DETAIL_TILT_EXPONENT)
            * pow(min(r, SHARPEN_V2_TILT_AMOUNT_CAP), SHARPEN_DETAIL_TILT_AMOUNT) * tilt_radius,
        detail > 0.0,
    ) + select(0.0, SHARPEN_V2_TILT_FROM_AMOUNT * r_above * (1.0 - detail_up) * tilt_radius, detail >= 0.0);
    let tilt_active = abs(tilt) > 1e-5;
    let full_reach = sharpen_reach(radius, tilt_active, max(SHARPEN_RADIUS * radius_shape, 0.25));
    let sigma = select(
        sharpen_sigma(SHARPEN_RADIUS * radius_shape, detail_scale, full_reach),
        max(SHARPEN_RADIUS * detail_scale * radius_shape, 0.25),
        LEGACY_DETAIL_SCALE,
    );
    let wide_den = sharpen_wide_den(SHARPEN_RADIUS * radius_shape, sigma, detail_scale, full_reach);
    let narrow_fir = sharpen_fir(SHARPEN_RADIUS * radius_shape, full_reach, detail_scale);
    let wide_fir = sharpen_fir(2.0 * SHARPEN_RADIUS * radius_shape, full_reach, detail_scale);
    let scaled_reach = sharpen_reach(radius, tilt_active, sigma);
    let reach = select(max(scaled_reach, select(0, 3, narrow_fir.x > 0.5 || wide_fir.x > 0.5)), scaled_reach, LEGACY_DETAIL_SCALE);

    let dims_s = vec2<i32>(input_dims()) - vec2<i32>(1);
    var blur_sum = 0.0;
    var blur_sq = 0.0;
    var blur_w = 0.0;
    var wide_sum = 0.0;
    var wide_w = 0.0;
    for (var sy = -reach; sy <= reach; sy = sy + 1) {
        for (var sx = -reach; sx <= reach; sx = sx + 1) {
            let w = select(
                sharpen_weight(narrow_fir, exp(-f32(sx * sx + sy * sy) / (2.0 * sigma * sigma)), sx, sy),
                exp(-f32(sx * sx + sy * sy) / (2.0 * sigma * sigma)),
                LEGACY_DETAIL_SCALE,
            );
            let c = clamp(coords_i + vec2<i32>(sx, sy), vec2<i32>(0), dims_s);
            let p = sharpen_perc(load_input(c).rgb, is_raw);
            blur_sum += p * w;
            blur_sq += p * p * w;
            blur_w += w;
            if (tilt_active) {
                let w2 = select(
                    sharpen_weight(wide_fir, exp(-f32(sx * sx + sy * sy) / wide_den), sx, sy),
                    exp(-f32(sx * sx + sy * sy) / (8.0 * sigma * sigma)),
                    LEGACY_DETAIL_SCALE,
                );
                wide_sum += p * w2;
                wide_w += w2;
            }
        }
    }
    let mean = blur_sum / blur_w;
    var d = sharpen_detail(l, mean, is_raw);
    if (tilt_active) {
        let band = (mean - wide_sum / wide_w) * select(1.0, nr_fine_keep, nr_active);
        d -= tilt * band;
    }
    let t_gate = max(threshold * SHARPEN_THRESHOLD_SCALE, 1e-4);
    var gate = smoothstep(t_gate * 0.2, t_gate, abs(d));
    let spread = sqrt(max(blur_sq / blur_w - mean * mean, 0.0));
    if (masking > 0.0) {
        let t_mask = masking * sqrt(masking / 50.0) * SHARPEN_MASK_SCALE;
        gate *= smoothstep(0.5 * t_mask, 1.5 * t_mask, spread);
        if (SHARPEN_VIEW && adjustments.global.show_clipping == SHARPEN_VIEW_MASK) {
            return sharpen_view_mark(smoothstep(0.5 * t_mask, 1.5 * t_mask, spread));
        }
    }
    if (detail > 0.0) {
        let excess = max(spread / SHARPEN_EDGE_SPREAD - 1.0, 0.0);
        gate /= 1.0 + SHARPEN_EDGE_DAMP * detail / 3.0 * pow(r, SHARPEN_V2_EDGE_AMOUNT) * excess;
    }
    let progression = select(
        SHARPEN_V2_GAIN_PROGRESSION + SHARPEN_V2_GAIN_PROGRESSION_LOW * detail,
        SHARPEN_V2_GAIN_PROGRESSION,
        detail > 0.0,
    );
    let detail_gain = select(
        exp2(SHARPEN_DETAIL_GAIN_LOW * detail),
        pow(1.0 + detail, SHARPEN_DETAIL_GAIN_HIGH * (1.0 - SHARPEN_V2_DETAIL_CONCAVE * (1.0 - detail_up))),
        detail > 0.0,
    );
    let scale = detail_gain * radius_gain * pow(1.0 + max(detail, 0.0), SHARPEN_DETAIL_FINE);
    let gain = SHARPEN_V2_GAIN_40 * pow(r, progression) * scale;
    // Below Radius 1 the gain rises to keep the fine band; the halo
    // ceiling does not.
    let ceiling = SHARPEN_V2_HALO_40 * pow(r, SHARPEN_V2_HALO_AMOUNT) * scale / max(radius_gain, 1.0)
        * exp2(select(0.0, SHARPEN_DETAIL_HALO_HIGH, detail > 0.0) * detail);
    let knee = 1.0 + (SHARPEN_DETAIL_KNEE - 1.0) * detail_up;
    let x = gain * d;
    let delta = x / pow(1.0 + pow(abs(x) / ceiling, knee), 1.0 / knee);
    var weighted = delta * gate;
    if (adjustments.global.sharpen_falloff.w >= 3.0) {
        weighted *= smoothstep(SHARPEN_V3_SHADOW_LO, SHARPEN_V3_SHADOW_HI, l)
            * (1.0 + SHARPEN_V3_HIGHLIGHT_LIFT * smoothstep(SHARPEN_V3_HIGHLIGHT_LO, SHARPEN_V3_HIGHLIGHT_HI, l));
    }
    let l_sharp = max(l + weighted, l * 0.4);
    let shadow_floor_lr = select(0.03, 0.10, is_raw == 1u);
    let protect = smoothstep(0.0, shadow_floor_lr, l) * (1.0 - smoothstep(0.92, 1.0, l));
    let l_out = max(mix(l, l_sharp, protect), 0.0);
    let ratio_lr = l_out / max(l, 1e-4);
    if (is_raw == 1u) {
        return color * (ratio_lr * ratio_lr);
    }
    return srgb_to_linear(max(color_enc * ratio_lr, vec3<f32>(0.0)));
}

// Response 4 (`sharpenVersion` 4, notes: reference/detail.md "Sharpening
// response 4"): response 3 with Radius and Masking after Camera Raw's, in
// its own function so that responses 1-3 compile and render as before
// (GPU fast-math reorders shared code); from Radius 1 up without Masking
// `apply_sharpen` takes response 3's path.
// - Below Radius 1 the σ blur is nearly the pixel itself, so the unsharp
//   difference is a fraction of Radius 1's (σ 0.42 px: 0.36 of it) and the
//   Threshold gate, set for Radius 1, shut out low-contrast texture (fine
//   band 42–57 % low on the R5/R6 frames at Amount 40). The gate now reads
//   the difference rescaled to Radius 1's kernel (its high-pass share, one
//   minus the centre weight), and the gain rises by that ratio^0.15.
// - Masking measures the neighbourhood's spread over a 3 px Gaussian
//   instead of the σ window, where noise and texture look alike, and ramps
//   in from no spread with a threshold 1.75 times as high:
//   low-contrast texture keeps some sharpening (Camera Raw: a fifth on the
//   R5 frame at Masking 50, response 3 none) while flat noise stays at or
//   below Camera Raw's.
const SHARPEN_V4_GAIN_KERNEL: f32 = 0.15;
const SHARPEN_V4_MASK_SIGMA: f32 = 3.0;
const SHARPEN_V4_MASK_SCALE: f32 = 1.75;

fn apply_sharpen_v4(
    color: vec3<f32>,
    coords_i: vec2<i32>,
    amount: f32,
    threshold: f32,
    is_raw: u32
) -> vec3<f32> {
    var color_enc = color;
    if (is_raw == 0u) {
        color_enc = linear_to_srgb_extended(color);
    }
    let l = select(get_luma(color_enc), sqrt(max(get_luma(color), 0.0)), is_raw == 1u);

    let radius = 1.0 + adjustments.global.sharpen_radius_offset;
    let detail = adjustments.global.sharpen_detail_offset / 25.0;
    let masking = adjustments.global.sharpen_masking;
    let detail_scale = select(1.0, adjustments.global.detail_scale, adjustments.global.detail_scale > 0.0);
    let radius_shape = select(sqrt(radius), radius, radius >= 1.0);
    let radius_gain = select(pow(radius, -0.75), pow(radius, -0.85), radius >= 1.0);
    let r = amount / 0.8;
    let r_above = max(amount - 0.8, 0.0) / 0.8;
    let detail_up = clamp(detail / 3.0, 0.0, 1.0);
    // Below Radius 1 the σ blur is nearly the pixel itself and the band
    // outweighs the signal: the tilts towards the fine band fall to half by
    // Radius 0.5.
    let tilt_radius = 0.5 + 0.5 * clamp(2.0 * radius - 1.0, 0.0, 1.0);
    let tilt = select(
        SHARPEN_DETAIL_TILT_LOW * detail,
        SHARPEN_DETAIL_TILT * pow(max(detail, 1e-6), SHARPEN_DETAIL_TILT_EXPONENT)
            * pow(min(r, SHARPEN_V2_TILT_AMOUNT_CAP), SHARPEN_DETAIL_TILT_AMOUNT) * tilt_radius,
        detail > 0.0,
    ) + select(0.0, SHARPEN_V2_TILT_FROM_AMOUNT * r_above * (1.0 - detail_up) * tilt_radius, detail >= 0.0);
    let tilt_active = abs(tilt) > 1e-5;
    let full_reach = sharpen_reach(radius, tilt_active, max(SHARPEN_RADIUS * radius_shape, 0.25));
    let sigma = select(
        sharpen_sigma(SHARPEN_RADIUS * radius_shape, detail_scale, full_reach),
        max(SHARPEN_RADIUS * detail_scale * radius_shape, 0.25),
        LEGACY_DETAIL_SCALE,
    );
    let wide_den = sharpen_wide_den(SHARPEN_RADIUS * radius_shape, sigma, detail_scale, full_reach);
    let narrow_fir = sharpen_fir(SHARPEN_RADIUS * radius_shape, full_reach, detail_scale);
    let wide_fir = sharpen_fir(2.0 * SHARPEN_RADIUS * radius_shape, full_reach, detail_scale);
    let scaled_reach = sharpen_reach(radius, tilt_active, sigma);
    let reach = select(max(scaled_reach, select(0, 3, narrow_fir.x > 0.5 || wide_fir.x > 0.5)), scaled_reach, LEGACY_DETAIL_SCALE);

    let dims_s = vec2<i32>(input_dims()) - vec2<i32>(1);
    var blur_sum = 0.0;
    var blur_sq = 0.0;
    var blur_w = 0.0;
    var wide_sum = 0.0;
    var wide_w = 0.0;
    // Masking's neighbourhood: every pixel of the loop below, and beyond
    // it a sparse grid (see the masking step).
    let mask_sigma = max(SHARPEN_V4_MASK_SIGMA * detail_scale, 0.5);
    var m_sum = 0.0;
    var m_sq = 0.0;
    var m_w = 0.0;
    for (var sy = -reach; sy <= reach; sy = sy + 1) {
        for (var sx = -reach; sx <= reach; sx = sx + 1) {
            let w = select(
                sharpen_weight(narrow_fir, exp(-f32(sx * sx + sy * sy) / (2.0 * sigma * sigma)), sx, sy),
                exp(-f32(sx * sx + sy * sy) / (2.0 * sigma * sigma)),
                LEGACY_DETAIL_SCALE,
            );
            let c = clamp(coords_i + vec2<i32>(sx, sy), vec2<i32>(0), dims_s);
            let p = sharpen_perc(load_input(c).rgb, is_raw);
            blur_sum += p * w;
            blur_sq += p * p * w;
            blur_w += w;
            if (tilt_active) {
                let w2 = select(
                    sharpen_weight(wide_fir, exp(-f32(sx * sx + sy * sy) / wide_den), sx, sy),
                    exp(-f32(sx * sx + sy * sy) / (8.0 * sigma * sigma)),
                    LEGACY_DETAIL_SCALE,
                );
                wide_sum += p * w2;
                wide_w += w2;
            }
            if (masking > 0.0) {
                let wm = exp(-f32(sx * sx + sy * sy) / (2.0 * mask_sigma * mask_sigma));
                m_sum += p * wm;
                m_sq += p * p * wm;
                m_w += wm;
            }
        }
    }
    let mean = blur_sum / blur_w;
    var d = sharpen_detail(l, mean, is_raw);
    if (tilt_active) {
        let band = (mean - wide_sum / wide_w) * select(1.0, nr_fine_keep, nr_active);
        d -= tilt * band;
    }
    // Response 4: Radius 1's kernel high-pass share over this one's (1 at
    // and above Radius 1).
    var kernel_ratio = 1.0;
    if (radius < 1.0) {
        let sigma_1 = select(sharpen_sigma(SHARPEN_RADIUS, detail_scale, 2), max(SHARPEN_RADIUS * detail_scale, 0.25), LEGACY_DETAIL_SCALE);
        let fir_1 = sharpen_fir(SHARPEN_RADIUS, 2, detail_scale);
        var w_1 = 0.0;
        for (var ky = -2; ky <= 2; ky = ky + 1) {
            for (var kx = -2; kx <= 2; kx = kx + 1) {
                w_1 += exp(-f32(kx * kx + ky * ky) / (2.0 * sigma_1 * sigma_1));
            }
        }
        if (!LEGACY_DETAIL_SCALE && fir_1.x > 0.5) {
            w_1 = sharpen_fir_sum(fir_1);
        }
        kernel_ratio = max((1.0 - 1.0 / w_1) / max(1.0 - 1.0 / blur_w, 1e-3), 1.0);
    }
    let t_gate = max(threshold * SHARPEN_THRESHOLD_SCALE, 1e-4) / kernel_ratio;
    var gate = smoothstep(t_gate * 0.2, t_gate, abs(d));
    let spread = sqrt(max(blur_sq / blur_w - mean * mean, 0.0));
    if (masking > 0.0) {
        // Outside the dense core, from σ 2 px on: every other point of the
        // even grid (alternating by row), each weighted for the 8 pixels it
        // stands for. The dense core keeps patterns at the grid's own
        // period (2 or 4 px) from vanishing in the samples.
        let step = select(1, 2, mask_sigma >= 2.0);
        let mask_reach = min(i32(ceil(2.0 * mask_sigma / f32(step))) * step, 6);
        let stride = select(1, 2 * step, step > 1);
        let area = f32(stride * step);
        for (var my = -mask_reach; my <= mask_reach; my = my + step) {
            let shift = select(0, step, step > 1 && ((my / step) & 1) != 0);
            for (var mx = -mask_reach + shift; mx <= mask_reach; mx = mx + stride) {
                if (max(abs(mx), abs(my)) <= reach) {
                    continue;
                }
                let w = area * exp(-f32(mx * mx + my * my) / (2.0 * mask_sigma * mask_sigma));
                let c = clamp(coords_i + vec2<i32>(mx, my), vec2<i32>(0), dims_s);
                let p = sharpen_perc(load_input(c).rgb, is_raw);
                m_sum += p * w;
                m_sq += p * p * w;
                m_w += w;
            }
        }
        let m_mean = m_sum / m_w;
        let mask_spread = sqrt(max(m_sq / m_w - m_mean * m_mean, 0.0));
        let t_mask = masking * sqrt(masking / 50.0) * SHARPEN_MASK_SCALE * SHARPEN_V4_MASK_SCALE;
        gate *= smoothstep(0.0, 1.5 * t_mask, mask_spread);
        if (SHARPEN_VIEW && adjustments.global.show_clipping == SHARPEN_VIEW_MASK) {
            return sharpen_view_mark(smoothstep(0.0, 1.5 * t_mask, mask_spread));
        }
    }
    if (detail > 0.0) {
        let excess = max(spread / SHARPEN_EDGE_SPREAD - 1.0, 0.0);
        gate /= 1.0 + SHARPEN_EDGE_DAMP * detail / 3.0 * pow(r, SHARPEN_V2_EDGE_AMOUNT) * excess;
    }
    let progression = select(
        SHARPEN_V2_GAIN_PROGRESSION + SHARPEN_V2_GAIN_PROGRESSION_LOW * detail,
        SHARPEN_V2_GAIN_PROGRESSION,
        detail > 0.0,
    );
    let detail_gain = select(
        exp2(SHARPEN_DETAIL_GAIN_LOW * detail),
        pow(1.0 + detail, SHARPEN_DETAIL_GAIN_HIGH * (1.0 - SHARPEN_V2_DETAIL_CONCAVE * (1.0 - detail_up))),
        detail > 0.0,
    );
    let scale = detail_gain * radius_gain * pow(1.0 + max(detail, 0.0), SHARPEN_DETAIL_FINE);
    var gain = SHARPEN_V2_GAIN_40 * pow(r, progression) * scale;
    // Below Radius 1 the gain rises to keep the fine band; the halo
    // ceiling does not.
    let ceiling = SHARPEN_V2_HALO_40 * pow(r, SHARPEN_V2_HALO_AMOUNT) * scale / max(radius_gain, 1.0)
        * exp2(select(0.0, SHARPEN_DETAIL_HALO_HIGH, detail > 0.0) * detail);
    gain *= pow(kernel_ratio, SHARPEN_V4_GAIN_KERNEL);
    let knee = 1.0 + (SHARPEN_DETAIL_KNEE - 1.0) * detail_up;
    let x = gain * d;
    let delta = x / pow(1.0 + pow(abs(x) / ceiling, knee), 1.0 / knee);
    var weighted = delta * gate;
    weighted *= smoothstep(SHARPEN_V3_SHADOW_LO, SHARPEN_V3_SHADOW_HI, l)
        * (1.0 + SHARPEN_V3_HIGHLIGHT_LIFT * smoothstep(SHARPEN_V3_HIGHLIGHT_LO, SHARPEN_V3_HIGHLIGHT_HI, l));
    let l_sharp = max(l + weighted, l * 0.4);
    let shadow_floor_lr = select(0.03, 0.10, is_raw == 1u);
    let protect = smoothstep(0.0, shadow_floor_lr, l) * (1.0 - smoothstep(0.92, 1.0, l));
    let l_out = max(mix(l, l_sharp, protect), 0.0);
    let ratio_lr = l_out / max(l, 1e-4);
    if (is_raw == 1u) {
        return color * (ratio_lr * ratio_lr);
    }
    return srgb_to_linear(max(color_enc * ratio_lr, vec3<f32>(0.0)));
}

// Response 5 (`sharpenVersion` 5, notes: reference/detail.md "Sharpening
// response 5"): response 4 with Masking's ramp after Camera Raw's. Camera
// Raw's gate rises over a wider range of neighbourhood spread than response
// 4's smoothstep (25 % to 75 % kept over a spread ×2.6 against ×2.0) and
// keeps more where the spread is moderate. The gate is now q³ / (1 + q³)
// with q the spread over 0.6 · t_mask (half kept at 0.8 times response 4's
// half point): less sharpening than response 4 on flat noise, more on
// moderate texture, a longer tail on strong texture.
const SHARPEN_V5_MASK_HALF: f32 = 0.6;
// In its own function, as response 4 (shared code compiles differently).
fn apply_sharpen_v5(
    color: vec3<f32>,
    coords_i: vec2<i32>,
    amount: f32,
    threshold: f32,
    is_raw: u32
) -> vec3<f32> {
    var color_enc = color;
    if (is_raw == 0u) {
        color_enc = linear_to_srgb_extended(color);
    }
    let l = select(get_luma(color_enc), sqrt(max(get_luma(color), 0.0)), is_raw == 1u);

    let radius = 1.0 + adjustments.global.sharpen_radius_offset;
    let detail = adjustments.global.sharpen_detail_offset / 25.0;
    let masking = adjustments.global.sharpen_masking;
    let detail_scale = select(1.0, adjustments.global.detail_scale, adjustments.global.detail_scale > 0.0);
    let radius_shape = select(sqrt(radius), radius, radius >= 1.0);
    let radius_gain = select(pow(radius, -0.75), pow(radius, -0.85), radius >= 1.0);
    let r = amount / 0.8;
    let r_above = max(amount - 0.8, 0.0) / 0.8;
    let detail_up = clamp(detail / 3.0, 0.0, 1.0);
    // Below Radius 1 the σ blur is nearly the pixel itself and the band
    // outweighs the signal: the tilts towards the fine band fall to half by
    // Radius 0.5.
    let tilt_radius = 0.5 + 0.5 * clamp(2.0 * radius - 1.0, 0.0, 1.0);
    let tilt = select(
        SHARPEN_DETAIL_TILT_LOW * detail,
        SHARPEN_DETAIL_TILT * pow(max(detail, 1e-6), SHARPEN_DETAIL_TILT_EXPONENT)
            * pow(min(r, SHARPEN_V2_TILT_AMOUNT_CAP), SHARPEN_DETAIL_TILT_AMOUNT) * tilt_radius,
        detail > 0.0,
    ) + select(0.0, SHARPEN_V2_TILT_FROM_AMOUNT * r_above * (1.0 - detail_up) * tilt_radius, detail >= 0.0);
    let tilt_active = abs(tilt) > 1e-5;
    let full_reach = sharpen_reach(radius, tilt_active, max(SHARPEN_RADIUS * radius_shape, 0.25));
    let sigma = select(
        sharpen_sigma(SHARPEN_RADIUS * radius_shape, detail_scale, full_reach),
        max(SHARPEN_RADIUS * detail_scale * radius_shape, 0.25),
        LEGACY_DETAIL_SCALE,
    );
    let wide_den = sharpen_wide_den(SHARPEN_RADIUS * radius_shape, sigma, detail_scale, full_reach);
    let narrow_fir = sharpen_fir(SHARPEN_RADIUS * radius_shape, full_reach, detail_scale);
    let wide_fir = sharpen_fir(2.0 * SHARPEN_RADIUS * radius_shape, full_reach, detail_scale);
    let scaled_reach = sharpen_reach(radius, tilt_active, sigma);
    let reach = select(max(scaled_reach, select(0, 3, narrow_fir.x > 0.5 || wide_fir.x > 0.5)), scaled_reach, LEGACY_DETAIL_SCALE);

    let dims_s = vec2<i32>(input_dims()) - vec2<i32>(1);
    var blur_sum = 0.0;
    var blur_sq = 0.0;
    var blur_w = 0.0;
    var wide_sum = 0.0;
    var wide_w = 0.0;
    // Masking's neighbourhood: every pixel of the loop below, and beyond
    // it a sparse grid (see the masking step).
    let mask_sigma = max(SHARPEN_V4_MASK_SIGMA * detail_scale, 0.5);
    var m_sum = 0.0;
    var m_sq = 0.0;
    var m_w = 0.0;
    for (var sy = -reach; sy <= reach; sy = sy + 1) {
        for (var sx = -reach; sx <= reach; sx = sx + 1) {
            let w = select(
                sharpen_weight(narrow_fir, exp(-f32(sx * sx + sy * sy) / (2.0 * sigma * sigma)), sx, sy),
                exp(-f32(sx * sx + sy * sy) / (2.0 * sigma * sigma)),
                LEGACY_DETAIL_SCALE,
            );
            let c = clamp(coords_i + vec2<i32>(sx, sy), vec2<i32>(0), dims_s);
            let p = sharpen_perc(load_input(c).rgb, is_raw);
            blur_sum += p * w;
            blur_sq += p * p * w;
            blur_w += w;
            if (tilt_active) {
                let w2 = select(
                    sharpen_weight(wide_fir, exp(-f32(sx * sx + sy * sy) / wide_den), sx, sy),
                    exp(-f32(sx * sx + sy * sy) / (8.0 * sigma * sigma)),
                    LEGACY_DETAIL_SCALE,
                );
                wide_sum += p * w2;
                wide_w += w2;
            }
            if (masking > 0.0) {
                let wm = exp(-f32(sx * sx + sy * sy) / (2.0 * mask_sigma * mask_sigma));
                m_sum += p * wm;
                m_sq += p * p * wm;
                m_w += wm;
            }
        }
    }
    let mean = blur_sum / blur_w;
    var d = sharpen_detail(l, mean, is_raw);
    if (tilt_active) {
        let band = (mean - wide_sum / wide_w) * select(1.0, nr_fine_keep, nr_active);
        d -= tilt * band;
    }
    // Response 4: Radius 1's kernel high-pass share over this one's (1 at
    // and above Radius 1).
    var kernel_ratio = 1.0;
    if (radius < 1.0) {
        let sigma_1 = select(sharpen_sigma(SHARPEN_RADIUS, detail_scale, 2), max(SHARPEN_RADIUS * detail_scale, 0.25), LEGACY_DETAIL_SCALE);
        let fir_1 = sharpen_fir(SHARPEN_RADIUS, 2, detail_scale);
        var w_1 = 0.0;
        for (var ky = -2; ky <= 2; ky = ky + 1) {
            for (var kx = -2; kx <= 2; kx = kx + 1) {
                w_1 += exp(-f32(kx * kx + ky * ky) / (2.0 * sigma_1 * sigma_1));
            }
        }
        if (!LEGACY_DETAIL_SCALE && fir_1.x > 0.5) {
            w_1 = sharpen_fir_sum(fir_1);
        }
        kernel_ratio = max((1.0 - 1.0 / w_1) / max(1.0 - 1.0 / blur_w, 1e-3), 1.0);
    }
    let t_gate = max(threshold * SHARPEN_THRESHOLD_SCALE, 1e-4) / kernel_ratio;
    var gate = smoothstep(t_gate * 0.2, t_gate, abs(d));
    let spread = sqrt(max(blur_sq / blur_w - mean * mean, 0.0));
    if (masking > 0.0) {
        // Outside the dense core, from σ 2 px on: every other point of the
        // even grid (alternating by row), each weighted for the 8 pixels it
        // stands for. The dense core keeps patterns at the grid's own
        // period (2 or 4 px) from vanishing in the samples.
        let step = select(1, 2, mask_sigma >= 2.0);
        let mask_reach = min(i32(ceil(2.0 * mask_sigma / f32(step))) * step, 6);
        let stride = select(1, 2 * step, step > 1);
        let area = f32(stride * step);
        for (var my = -mask_reach; my <= mask_reach; my = my + step) {
            let shift = select(0, step, step > 1 && ((my / step) & 1) != 0);
            for (var mx = -mask_reach + shift; mx <= mask_reach; mx = mx + stride) {
                if (max(abs(mx), abs(my)) <= reach) {
                    continue;
                }
                let w = area * exp(-f32(mx * mx + my * my) / (2.0 * mask_sigma * mask_sigma));
                let c = clamp(coords_i + vec2<i32>(mx, my), vec2<i32>(0), dims_s);
                let p = sharpen_perc(load_input(c).rgb, is_raw);
                m_sum += p * w;
                m_sq += p * p * w;
                m_w += w;
            }
        }
        let m_mean = m_sum / m_w;
        let mask_spread = sqrt(max(m_sq / m_w - m_mean * m_mean, 0.0));
        let t_mask = masking * sqrt(masking / 50.0) * SHARPEN_MASK_SCALE * SHARPEN_V4_MASK_SCALE;
        // The floor keeps q³ finite for Masking near 0 (below about 0.1).
        let q = mask_spread / max(SHARPEN_V5_MASK_HALF * t_mask, 1e-6);
        let q3 = q * q * q;
        gate *= q3 / (1.0 + q3);
        if (SHARPEN_VIEW && adjustments.global.show_clipping == SHARPEN_VIEW_MASK) {
            return sharpen_view_mark(q3 / (1.0 + q3));
        }
    }
    if (detail > 0.0) {
        let excess = max(spread / SHARPEN_EDGE_SPREAD - 1.0, 0.0);
        gate /= 1.0 + SHARPEN_EDGE_DAMP * detail / 3.0 * pow(r, SHARPEN_V2_EDGE_AMOUNT) * excess;
    }
    let progression = select(
        SHARPEN_V2_GAIN_PROGRESSION + SHARPEN_V2_GAIN_PROGRESSION_LOW * detail,
        SHARPEN_V2_GAIN_PROGRESSION,
        detail > 0.0,
    );
    let detail_gain = select(
        exp2(SHARPEN_DETAIL_GAIN_LOW * detail),
        pow(1.0 + detail, SHARPEN_DETAIL_GAIN_HIGH * (1.0 - SHARPEN_V2_DETAIL_CONCAVE * (1.0 - detail_up))),
        detail > 0.0,
    );
    let scale = detail_gain * radius_gain * pow(1.0 + max(detail, 0.0), SHARPEN_DETAIL_FINE);
    var gain = SHARPEN_V2_GAIN_40 * pow(r, progression) * scale;
    // Below Radius 1 the gain rises to keep the fine band; the halo
    // ceiling does not.
    let ceiling = SHARPEN_V2_HALO_40 * pow(r, SHARPEN_V2_HALO_AMOUNT) * scale / max(radius_gain, 1.0)
        * exp2(select(0.0, SHARPEN_DETAIL_HALO_HIGH, detail > 0.0) * detail);
    gain *= pow(kernel_ratio, SHARPEN_V4_GAIN_KERNEL);
    let knee = 1.0 + (SHARPEN_DETAIL_KNEE - 1.0) * detail_up;
    let x = gain * d;
    let delta = x / pow(1.0 + pow(abs(x) / ceiling, knee), 1.0 / knee);
    var weighted = delta * gate;
    weighted *= smoothstep(SHARPEN_V3_SHADOW_LO, SHARPEN_V3_SHADOW_HI, l)
        * (1.0 + SHARPEN_V3_HIGHLIGHT_LIFT * smoothstep(SHARPEN_V3_HIGHLIGHT_LO, SHARPEN_V3_HIGHLIGHT_HI, l));
    let l_sharp = max(l + weighted, l * 0.4);
    let shadow_floor_lr = select(0.03, 0.10, is_raw == 1u);
    let protect = smoothstep(0.0, shadow_floor_lr, l) * (1.0 - smoothstep(0.92, 1.0, l));
    let l_out = max(mix(l, l_sharp, protect), 0.0);
    let ratio_lr = l_out / max(l, 1e-4);
    if (is_raw == 1u) {
        return color * (ratio_lr * ratio_lr);
    }
    return srgb_to_linear(max(color_enc * ratio_lr, vec3<f32>(0.0)));
}

// Response 7 (`sharpenVersion` 7, notes: reference/detail.md "Sharpening
// response 7"): response 6 with Masking reading the neighbourhood as it
// shows. Response 5's spread was taken on the input's square-root
// luminance, where noise is about equally strong at every brightness; the
// photo's tone curve compresses bright tones, so on noisy photos bright flat
// areas (skies, walls) passed as texture (EOS 77D ISO 3200 at Masking 50:
// half of the flat-area sharpening kept against Camera Raw's 6 %) while
// mid-tone texture on low-contrast photos was cut. Response 7 takes the
// photo's measured noise out of the spread (variance minus twice the noise
// variance) and weights the rest by the slope of the photo's tone curve
// (output lightness per input unit, `sharpen_v7_tone_weight`). RAW photos
// only (a JPEG's values are already as they show); without Masking it
// renders as 6.
const SHARPEN_V7_NOISE_FLOOR: f32 = 2.0;
const SHARPEN_V7_MASK_HALF: f32 = 0.842;
const SHARPEN_V7_MASK_EXPONENT: f32 = 0.7;
const SHARPEN_V7_TONE_WEIGHT_MAX: f32 = 4.0;

// Output lightness (Oklab-like, the cube root of display luminance) per unit
// of the input's square-root luminance `p`, under the photo's base tone
// curve and baseline exposure. Independent of the Exposure slider (the black
// level as at Exposure 0), so the detail stage stays cached while Exposure
// moves. Capped where the black ramp crushes the shadows (infinite slope).
fn sharpen_v7_tone_weight(p_in: f32) -> f32 {
    let p = max(p_in, 1e-3);
    var black = CAMERA_RAW_BLACK;
    if (adjustments.global.profile_curve[15].z > 0.5) {
        black = 0.0;
    } else if (adjustments.global.profile_curve[15].w > 1.5) {
        black = CAMERA_RAW_BLACK_NEUTRAL;
    }
    let ls = camera_raw_level_slope_black(p * p, black);
    // L = 2^(EV / 3): dL/dp = (2 / 3) · L · slope / p.
    return min((2.0 / 3.0) * exp2(ls.x / 3.0) * max(ls.y, 0.0) / p, SHARPEN_V7_TONE_WEIGHT_MAX);
}

// In its own function, as responses 4 and 5 (shared code compiles differently).
fn apply_sharpen_v7(
    color: vec3<f32>,
    coords_i: vec2<i32>,
    amount: f32,
    threshold: f32,
    is_raw: u32
) -> vec3<f32> {
    var color_enc = color;
    if (is_raw == 0u) {
        color_enc = linear_to_srgb_extended(color);
    }
    let l = select(get_luma(color_enc), sqrt(max(get_luma(color), 0.0)), is_raw == 1u);

    let radius = 1.0 + adjustments.global.sharpen_radius_offset;
    let detail = adjustments.global.sharpen_detail_offset / 25.0;
    let masking = adjustments.global.sharpen_masking;
    let detail_scale = select(1.0, adjustments.global.detail_scale, adjustments.global.detail_scale > 0.0);
    let radius_shape = select(sqrt(radius), radius, radius >= 1.0);
    let radius_gain = select(pow(radius, -0.75), pow(radius, -0.85), radius >= 1.0);
    let r = amount / 0.8;
    let r_above = max(amount - 0.8, 0.0) / 0.8;
    let detail_up = clamp(detail / 3.0, 0.0, 1.0);
    // Below Radius 1 the σ blur is nearly the pixel itself and the band
    // outweighs the signal: the tilts towards the fine band fall to half by
    // Radius 0.5.
    let tilt_radius = 0.5 + 0.5 * clamp(2.0 * radius - 1.0, 0.0, 1.0);
    let tilt = select(
        SHARPEN_DETAIL_TILT_LOW * detail,
        SHARPEN_DETAIL_TILT * pow(max(detail, 1e-6), SHARPEN_DETAIL_TILT_EXPONENT)
            * pow(min(r, SHARPEN_V2_TILT_AMOUNT_CAP), SHARPEN_DETAIL_TILT_AMOUNT) * tilt_radius,
        detail > 0.0,
    ) + select(0.0, SHARPEN_V2_TILT_FROM_AMOUNT * r_above * (1.0 - detail_up) * tilt_radius, detail >= 0.0);
    let tilt_active = abs(tilt) > 1e-5;
    let full_reach = sharpen_reach(radius, tilt_active, max(SHARPEN_RADIUS * radius_shape, 0.25));
    let sigma = select(
        sharpen_sigma(SHARPEN_RADIUS * radius_shape, detail_scale, full_reach),
        max(SHARPEN_RADIUS * detail_scale * radius_shape, 0.25),
        LEGACY_DETAIL_SCALE,
    );
    let wide_den = sharpen_wide_den(SHARPEN_RADIUS * radius_shape, sigma, detail_scale, full_reach);
    let narrow_fir = sharpen_fir(SHARPEN_RADIUS * radius_shape, full_reach, detail_scale);
    let wide_fir = sharpen_fir(2.0 * SHARPEN_RADIUS * radius_shape, full_reach, detail_scale);
    let scaled_reach = sharpen_reach(radius, tilt_active, sigma);
    let reach = select(max(scaled_reach, select(0, 3, narrow_fir.x > 0.5 || wide_fir.x > 0.5)), scaled_reach, LEGACY_DETAIL_SCALE);

    let dims_s = vec2<i32>(input_dims()) - vec2<i32>(1);
    var blur_sum = 0.0;
    var blur_sq = 0.0;
    var blur_w = 0.0;
    var wide_sum = 0.0;
    var wide_w = 0.0;
    // Masking's neighbourhood: every pixel of the loop below, and beyond
    // it a sparse grid (see the masking step).
    let mask_sigma = max(SHARPEN_V4_MASK_SIGMA * detail_scale, 0.5);
    var m_sum = 0.0;
    var m_sq = 0.0;
    var m_w = 0.0;
    for (var sy = -reach; sy <= reach; sy = sy + 1) {
        for (var sx = -reach; sx <= reach; sx = sx + 1) {
            let w = select(
                sharpen_weight(narrow_fir, exp(-f32(sx * sx + sy * sy) / (2.0 * sigma * sigma)), sx, sy),
                exp(-f32(sx * sx + sy * sy) / (2.0 * sigma * sigma)),
                LEGACY_DETAIL_SCALE,
            );
            let c = clamp(coords_i + vec2<i32>(sx, sy), vec2<i32>(0), dims_s);
            let p = sharpen_perc(load_input(c).rgb, is_raw);
            blur_sum += p * w;
            blur_sq += p * p * w;
            blur_w += w;
            if (tilt_active) {
                let w2 = select(
                    sharpen_weight(wide_fir, exp(-f32(sx * sx + sy * sy) / wide_den), sx, sy),
                    exp(-f32(sx * sx + sy * sy) / (8.0 * sigma * sigma)),
                    LEGACY_DETAIL_SCALE,
                );
                wide_sum += p * w2;
                wide_w += w2;
            }
            if (masking > 0.0) {
                let wm = exp(-f32(sx * sx + sy * sy) / (2.0 * mask_sigma * mask_sigma));
                m_sum += p * wm;
                m_sq += p * p * wm;
                m_w += wm;
            }
        }
    }
    let mean = blur_sum / blur_w;
    var d = sharpen_detail(l, mean, is_raw);
    if (tilt_active) {
        let band = (mean - wide_sum / wide_w) * select(1.0, nr_fine_keep, nr_active);
        d -= tilt * band;
    }
    // Response 4: Radius 1's kernel high-pass share over this one's (1 at
    // and above Radius 1).
    var kernel_ratio = 1.0;
    if (radius < 1.0) {
        let sigma_1 = select(sharpen_sigma(SHARPEN_RADIUS, detail_scale, 2), max(SHARPEN_RADIUS * detail_scale, 0.25), LEGACY_DETAIL_SCALE);
        let fir_1 = sharpen_fir(SHARPEN_RADIUS, 2, detail_scale);
        var w_1 = 0.0;
        for (var ky = -2; ky <= 2; ky = ky + 1) {
            for (var kx = -2; kx <= 2; kx = kx + 1) {
                w_1 += exp(-f32(kx * kx + ky * ky) / (2.0 * sigma_1 * sigma_1));
            }
        }
        if (!LEGACY_DETAIL_SCALE && fir_1.x > 0.5) {
            w_1 = sharpen_fir_sum(fir_1);
        }
        kernel_ratio = max((1.0 - 1.0 / w_1) / max(1.0 - 1.0 / blur_w, 1e-3), 1.0);
    }
    let t_gate = max(threshold * SHARPEN_THRESHOLD_SCALE, 1e-4) / kernel_ratio;
    var gate = smoothstep(t_gate * 0.2, t_gate, abs(d));
    let spread = sqrt(max(blur_sq / blur_w - mean * mean, 0.0));
    if (masking > 0.0) {
        // Outside the dense core, from σ 2 px on: every other point of the
        // even grid (alternating by row), each weighted for the 8 pixels it
        // stands for. The dense core keeps patterns at the grid's own
        // period (2 or 4 px) from vanishing in the samples.
        let step = select(1, 2, mask_sigma >= 2.0);
        let mask_reach = min(i32(ceil(2.0 * mask_sigma / f32(step))) * step, 6);
        let stride = select(1, 2 * step, step > 1);
        let area = f32(stride * step);
        for (var my = -mask_reach; my <= mask_reach; my = my + step) {
            let shift = select(0, step, step > 1 && ((my / step) & 1) != 0);
            for (var mx = -mask_reach + shift; mx <= mask_reach; mx = mx + stride) {
                if (max(abs(mx), abs(my)) <= reach) {
                    continue;
                }
                let w = area * exp(-f32(mx * mx + my * my) / (2.0 * mask_sigma * mask_sigma));
                let c = clamp(coords_i + vec2<i32>(mx, my), vec2<i32>(0), dims_s);
                let p = sharpen_perc(load_input(c).rgb, is_raw);
                m_sum += p * w;
                m_sq += p * p * w;
                m_w += w;
            }
        }
        let m_mean = m_sum / m_w;
        let mask_spread = sqrt(max(m_sq / m_w - m_mean * m_mean, 0.0));
        let t_mask = masking * pow(masking / 50.0, SHARPEN_V7_MASK_EXPONENT) * SHARPEN_MASK_SCALE * SHARPEN_V4_MASK_SCALE;
        // The photo's own noise leaves its spread out (`noise_level`, the
        // full-resolution noise in this square-root encoding; fewer pixels
        // per preview pixel average it down), and the rest is read as it
        // shows after the photo's tone curve.
        let noise = adjustments.global.noise_level * min(detail_scale, 1.0);
        let texture = sqrt(max(mask_spread * mask_spread - SHARPEN_V7_NOISE_FLOOR * noise * noise, 0.0));
        let shown = texture * sharpen_v7_tone_weight(m_mean);
        // The floor keeps q³ finite for Masking near 0 (below about 0.1).
        let q = shown / max(SHARPEN_V7_MASK_HALF * t_mask, 1e-6);
        let q3 = q * q * q;
        gate *= q3 / (1.0 + q3);
        if (SHARPEN_VIEW && adjustments.global.show_clipping == SHARPEN_VIEW_MASK) {
            return sharpen_view_mark(q3 / (1.0 + q3));
        }
    }
    if (detail > 0.0) {
        let excess = max(spread / SHARPEN_EDGE_SPREAD - 1.0, 0.0);
        gate /= 1.0 + SHARPEN_EDGE_DAMP * detail / 3.0 * pow(r, SHARPEN_V2_EDGE_AMOUNT) * excess;
    }
    let progression = select(
        SHARPEN_V2_GAIN_PROGRESSION + SHARPEN_V2_GAIN_PROGRESSION_LOW * detail,
        SHARPEN_V2_GAIN_PROGRESSION,
        detail > 0.0,
    );
    let detail_gain = select(
        exp2(SHARPEN_DETAIL_GAIN_LOW * detail),
        pow(1.0 + detail, SHARPEN_DETAIL_GAIN_HIGH * (1.0 - SHARPEN_V2_DETAIL_CONCAVE * (1.0 - detail_up))),
        detail > 0.0,
    );
    let scale = detail_gain * radius_gain * pow(1.0 + max(detail, 0.0), SHARPEN_DETAIL_FINE);
    var gain = SHARPEN_V2_GAIN_40 * pow(r, progression) * scale;
    // Below Radius 1 the gain rises to keep the fine band; the halo
    // ceiling does not.
    let ceiling = SHARPEN_V2_HALO_40 * pow(r, SHARPEN_V2_HALO_AMOUNT) * scale / max(radius_gain, 1.0)
        * exp2(select(0.0, SHARPEN_DETAIL_HALO_HIGH, detail > 0.0) * detail);
    gain *= pow(kernel_ratio, SHARPEN_V4_GAIN_KERNEL);
    let knee = 1.0 + (SHARPEN_DETAIL_KNEE - 1.0) * detail_up;
    let x = gain * d;
    let delta = x / pow(1.0 + pow(abs(x) / ceiling, knee), 1.0 / knee);
    var weighted = delta * gate;
    weighted *= smoothstep(SHARPEN_V3_SHADOW_LO, SHARPEN_V3_SHADOW_HI, l)
        * (1.0 + SHARPEN_V3_HIGHLIGHT_LIFT * smoothstep(SHARPEN_V3_HIGHLIGHT_LO, SHARPEN_V3_HIGHLIGHT_HI, l));
    let l_sharp = max(l + weighted, l * 0.4);
    let shadow_floor_lr = select(0.03, 0.10, is_raw == 1u);
    let protect = smoothstep(0.0, shadow_floor_lr, l) * (1.0 - smoothstep(0.92, 1.0, l));
    let l_out = max(mix(l, l_sharp, protect), 0.0);
    let ratio_lr = l_out / max(l, 1e-4);
    if (is_raw == 1u) {
        return color * (ratio_lr * ratio_lr);
    }
    return srgb_to_linear(max(color_enc * ratio_lr, vec3<f32>(0.0)));
}

// Response 8 (`sharpenVersion` 8, notes: reference/detail.md "Sharpening
// response 8"): response 7 with a noise gate on RAW photos, at every
// Masking value. Without Masking response 7 sharpened flat noise as much as
// texture (1.05 × Camera Raw's flat-area noise at matched detail, Capture
// One 0.87 ×); the gate leaves out what stands no more than the photo's
// measured noise (`noise_level`) out of the sharpening kernel's
// neighbourhood: 0.88 × at matched fine detail (14 frames; 0.84 on the 7
// tuning frames it was fitted on, half at 1, 1.5 or 2 noise spreads, floor
// 0 or 1; 0.90 on the 7 hold-outs), edges at least as sharp, halos at most
// Camera Raw's. A 1 px Gaussian of its own over 5 × 5 pixels cost 1–1.7 ms
// per preview frame; the kernel's spread costs nothing extra.
const SHARPEN_V8_NOISE_FLOOR: f32 = 1.0;
const SHARPEN_V8_GATE_HALF: f32 = 1.5;

// A copy of response 7's function with the noise gate (shared code compiles
// differently, see responses 4 and 5).
fn apply_sharpen_v8(
    color: vec3<f32>,
    coords_i: vec2<i32>,
    amount: f32,
    threshold: f32,
    is_raw: u32
) -> vec3<f32> {
    var color_enc = color;
    if (is_raw == 0u) {
        color_enc = linear_to_srgb_extended(color);
    }
    let l = select(get_luma(color_enc), sqrt(max(get_luma(color), 0.0)), is_raw == 1u);

    let radius = 1.0 + adjustments.global.sharpen_radius_offset;
    let detail = adjustments.global.sharpen_detail_offset / 25.0;
    let masking = adjustments.global.sharpen_masking;
    let detail_scale = select(1.0, adjustments.global.detail_scale, adjustments.global.detail_scale > 0.0);
    let radius_shape = select(sqrt(radius), radius, radius >= 1.0);
    let radius_gain = select(pow(radius, -0.75), pow(radius, -0.85), radius >= 1.0);
    let r = amount / 0.8;
    let r_above = max(amount - 0.8, 0.0) / 0.8;
    let detail_up = clamp(detail / 3.0, 0.0, 1.0);
    // Below Radius 1 the σ blur is nearly the pixel itself and the band
    // outweighs the signal: the tilts towards the fine band fall to half by
    // Radius 0.5.
    let tilt_radius = 0.5 + 0.5 * clamp(2.0 * radius - 1.0, 0.0, 1.0);
    let tilt = select(
        SHARPEN_DETAIL_TILT_LOW * detail,
        SHARPEN_DETAIL_TILT * pow(max(detail, 1e-6), SHARPEN_DETAIL_TILT_EXPONENT)
            * pow(min(r, SHARPEN_V2_TILT_AMOUNT_CAP), SHARPEN_DETAIL_TILT_AMOUNT) * tilt_radius,
        detail > 0.0,
    ) + select(0.0, SHARPEN_V2_TILT_FROM_AMOUNT * r_above * (1.0 - detail_up) * tilt_radius, detail >= 0.0);
    let tilt_active = abs(tilt) > 1e-5;
    let full_reach = sharpen_reach(radius, tilt_active, max(SHARPEN_RADIUS * radius_shape, 0.25));
    let sigma = select(
        sharpen_sigma(SHARPEN_RADIUS * radius_shape, detail_scale, full_reach),
        max(SHARPEN_RADIUS * detail_scale * radius_shape, 0.25),
        LEGACY_DETAIL_SCALE,
    );
    let wide_den = sharpen_wide_den(SHARPEN_RADIUS * radius_shape, sigma, detail_scale, full_reach);
    let narrow_fir = sharpen_fir(SHARPEN_RADIUS * radius_shape, full_reach, detail_scale);
    let wide_fir = sharpen_fir(2.0 * SHARPEN_RADIUS * radius_shape, full_reach, detail_scale);
    let scaled_reach = sharpen_reach(radius, tilt_active, sigma);
    let reach = select(max(scaled_reach, select(0, 3, narrow_fir.x > 0.5 || wide_fir.x > 0.5)), scaled_reach, LEGACY_DETAIL_SCALE);

    let dims_s = vec2<i32>(input_dims()) - vec2<i32>(1);
    // The spreads are summed around this pixel's own value, not around 0:
    // there the mean of squares less the squared mean cancels down to the
    // noise floor, and the rounding differences between the detail cache's
    // pipeline and a frame's became whole output codes (SH8C).
    let centre = sharpen_perc(load_input(clamp(coords_i, vec2<i32>(0), dims_s)).rgb, is_raw);
    var blur_sum = 0.0;
    var dev_sum = 0.0;
    var dev_sq = 0.0;
    var blur_w = 0.0;
    var blur_w2 = 0.0;
    var wide_sum = 0.0;
    var wide_w = 0.0;
    // Masking's neighbourhood: every pixel of the loop below, and beyond
    // it a sparse grid (see the masking step).
    let mask_sigma = max(SHARPEN_V4_MASK_SIGMA * detail_scale, 0.5);
    var m_sum = 0.0;
    var m_sq = 0.0;
    var m_w = 0.0;
    for (var sy = -reach; sy <= reach; sy = sy + 1) {
        for (var sx = -reach; sx <= reach; sx = sx + 1) {
            let w = select(
                sharpen_weight(narrow_fir, exp(-f32(sx * sx + sy * sy) / (2.0 * sigma * sigma)), sx, sy),
                exp(-f32(sx * sx + sy * sy) / (2.0 * sigma * sigma)),
                LEGACY_DETAIL_SCALE,
            );
            let c = clamp(coords_i + vec2<i32>(sx, sy), vec2<i32>(0), dims_s);
            let p = sharpen_perc(load_input(c).rgb, is_raw);
            blur_sum += p * w;
            dev_sum += (p - centre) * w;
            dev_sq += (p - centre) * (p - centre) * w;
            blur_w += w;
            blur_w2 += w * w;
            if (tilt_active) {
                let w2 = select(
                    sharpen_weight(wide_fir, exp(-f32(sx * sx + sy * sy) / wide_den), sx, sy),
                    exp(-f32(sx * sx + sy * sy) / (8.0 * sigma * sigma)),
                    LEGACY_DETAIL_SCALE,
                );
                wide_sum += p * w2;
                wide_w += w2;
            }
            if (masking > 0.0) {
                let wm = exp(-f32(sx * sx + sy * sy) / (2.0 * mask_sigma * mask_sigma));
                m_sum += (p - centre) * wm;
                m_sq += (p - centre) * (p - centre) * wm;
                m_w += wm;
            }
        }
    }
    let mean = blur_sum / blur_w;
    let dev_mean = dev_sum / blur_w;
    let kernel_var = max(dev_sq / blur_w - dev_mean * dev_mean, 0.0);
    var d = sharpen_detail(l, mean, is_raw);
    if (tilt_active) {
        let band = (mean - wide_sum / wide_w) * select(1.0, nr_fine_keep, nr_active);
        d -= tilt * band;
    }
    // Response 4: Radius 1's kernel high-pass share over this one's (1 at
    // and above Radius 1).
    var kernel_ratio = 1.0;
    if (radius < 1.0) {
        let sigma_1 = select(sharpen_sigma(SHARPEN_RADIUS, detail_scale, 2), max(SHARPEN_RADIUS * detail_scale, 0.25), LEGACY_DETAIL_SCALE);
        let fir_1 = sharpen_fir(SHARPEN_RADIUS, 2, detail_scale);
        var w_1 = 0.0;
        for (var ky = -2; ky <= 2; ky = ky + 1) {
            for (var kx = -2; kx <= 2; kx = kx + 1) {
                w_1 += exp(-f32(kx * kx + ky * ky) / (2.0 * sigma_1 * sigma_1));
            }
        }
        if (!LEGACY_DETAIL_SCALE && fir_1.x > 0.5) {
            w_1 = sharpen_fir_sum(fir_1);
        }
        kernel_ratio = max((1.0 - 1.0 / w_1) / max(1.0 - 1.0 / blur_w, 1e-3), 1.0);
    }
    let t_gate = max(threshold * SHARPEN_THRESHOLD_SCALE, 1e-4) / kernel_ratio;
    var gate = smoothstep(t_gate * 0.2, t_gate, abs(d));
    // Response 8: spread at the photo's noise level is noise, not detail.
    // The spread over the sharpening kernel less the noise's own share, as
    // it shows after the photo's tone curve (`sharpen_v7_tone_weight`, so
    // bright flat areas, whose noise the curve's shoulder compresses, are
    // not read as detail), over the noise's spread: q³ / (1 + q³), half at
    // SHARPEN_V8_GATE_HALF. Reduced renders keep the full-resolution level
    // (`luma_nr_sigma`): scaled by `detail_scale` as white noise, the gate
    // read correlated demosaiced noise as detail and reduced views showed up
    // to 1.6× (Radius 2.5) and 2.8× (Radius 2.5, Detail 100) the sharpening
    // of the export scaled down at ISO 6400–12800 (notes:
    // benchmark-results/tpx-thumb-parity-2026-11-12, TPX2).
    let noise = select(adjustments.global.noise_level, adjustments.global.noise_level * min(detail_scale, 1.0), LEGACY_DETAIL_SCALE);
    // What the mask view shows: the noise gate times Masking's.
    var view_gate = 1.0;
    if (noise > 0.0) {
        // The spread over the sharpening kernel (as `spread` below) against
        // the spread white noise of the photo's level has over it.
        let kernel_noise = noise * sqrt(max(1.0 - blur_w2 / (blur_w * blur_w), 1e-3));
        let above = sqrt(max(kernel_var - SHARPEN_V8_NOISE_FLOOR * kernel_noise * kernel_noise, 0.0));
        let qn = above * sharpen_v7_tone_weight(mean) / (SHARPEN_V8_GATE_HALF * kernel_noise);
        let qn3 = qn * qn * qn;
        gate *= qn3 / (1.0 + qn3);
        view_gate = qn3 / (1.0 + qn3);
    }
    let spread = sqrt(kernel_var);
    if (masking > 0.0) {
        // Outside the dense core, from σ 2 px on: every other point of the
        // even grid (alternating by row), each weighted for the 8 pixels it
        // stands for. The dense core keeps patterns at the grid's own
        // period (2 or 4 px) from vanishing in the samples.
        let step = select(1, 2, mask_sigma >= 2.0);
        let mask_reach = min(i32(ceil(2.0 * mask_sigma / f32(step))) * step, 6);
        let stride = select(1, 2 * step, step > 1);
        let area = f32(stride * step);
        for (var my = -mask_reach; my <= mask_reach; my = my + step) {
            let shift = select(0, step, step > 1 && ((my / step) & 1) != 0);
            for (var mx = -mask_reach + shift; mx <= mask_reach; mx = mx + stride) {
                if (max(abs(mx), abs(my)) <= reach) {
                    continue;
                }
                let w = area * exp(-f32(mx * mx + my * my) / (2.0 * mask_sigma * mask_sigma));
                let c = clamp(coords_i + vec2<i32>(mx, my), vec2<i32>(0), dims_s);
                let p = sharpen_perc(load_input(c).rgb, is_raw) - centre;
                m_sum += p * w;
                m_sq += p * p * w;
                m_w += w;
            }
        }
        // Summed around `centre`.
        let m_dev = m_sum / m_w;
        let m_mean = centre + m_dev;
        let mask_spread = sqrt(max(m_sq / m_w - m_dev * m_dev, 0.0));
        let t_mask = masking * pow(masking / 50.0, SHARPEN_V7_MASK_EXPONENT) * SHARPEN_MASK_SCALE * SHARPEN_V4_MASK_SCALE;
        // The photo's own noise leaves its spread out (`noise_level`, the
        // full-resolution noise in this square-root encoding; fewer pixels
        // per preview pixel average it down), and the rest is read as it
        // shows after the photo's tone curve.
        let texture = sqrt(max(mask_spread * mask_spread - SHARPEN_V7_NOISE_FLOOR * noise * noise, 0.0));
        let shown = texture * sharpen_v7_tone_weight(m_mean);
        // The floor keeps q³ finite for Masking near 0 (below about 0.1).
        let q = shown / max(SHARPEN_V7_MASK_HALF * t_mask, 1e-6);
        let q3 = q * q * q;
        gate *= q3 / (1.0 + q3);
        view_gate *= q3 / (1.0 + q3);
    }
    if (SHARPEN_VIEW && adjustments.global.show_clipping == SHARPEN_VIEW_MASK) {
        return sharpen_view_mark(view_gate);
    }
    if (detail > 0.0) {
        let excess = max(spread / SHARPEN_EDGE_SPREAD - 1.0, 0.0);
        gate /= 1.0 + SHARPEN_EDGE_DAMP * detail / 3.0 * pow(r, SHARPEN_V2_EDGE_AMOUNT) * excess;
    }
    let progression = select(
        SHARPEN_V2_GAIN_PROGRESSION + SHARPEN_V2_GAIN_PROGRESSION_LOW * detail,
        SHARPEN_V2_GAIN_PROGRESSION,
        detail > 0.0,
    );
    let detail_gain = select(
        exp2(SHARPEN_DETAIL_GAIN_LOW * detail),
        pow(1.0 + detail, SHARPEN_DETAIL_GAIN_HIGH * (1.0 - SHARPEN_V2_DETAIL_CONCAVE * (1.0 - detail_up))),
        detail > 0.0,
    );
    let scale = detail_gain * radius_gain * pow(1.0 + max(detail, 0.0), SHARPEN_DETAIL_FINE);
    var gain = SHARPEN_V2_GAIN_40 * pow(r, progression) * scale;
    // Below Radius 1 the gain rises to keep the fine band; the halo
    // ceiling does not.
    let ceiling = SHARPEN_V2_HALO_40 * pow(r, SHARPEN_V2_HALO_AMOUNT) * scale / max(radius_gain, 1.0)
        * exp2(select(0.0, SHARPEN_DETAIL_HALO_HIGH, detail > 0.0) * detail);
    gain *= pow(kernel_ratio, SHARPEN_V4_GAIN_KERNEL);
    let knee = 1.0 + (SHARPEN_DETAIL_KNEE - 1.0) * detail_up;
    let x = gain * d;
    let delta = x / pow(1.0 + pow(abs(x) / ceiling, knee), 1.0 / knee);
    var weighted = delta * gate;
    weighted *= smoothstep(SHARPEN_V3_SHADOW_LO, SHARPEN_V3_SHADOW_HI, l)
        * (1.0 + SHARPEN_V3_HIGHLIGHT_LIFT * smoothstep(SHARPEN_V3_HIGHLIGHT_LO, SHARPEN_V3_HIGHLIGHT_HI, l));
    let l_sharp = max(l + weighted, l * 0.4);
    let shadow_floor_lr = select(0.03, 0.10, is_raw == 1u);
    let protect = smoothstep(0.0, shadow_floor_lr, l) * (1.0 - smoothstep(0.92, 1.0, l));
    let l_out = max(mix(l, l_sharp, protect), 0.0);
    let ratio_lr = l_out / max(l, 1e-4);
    if (is_raw == 1u) {
        return color * (ratio_lr * ratio_lr);
    }
    return srgb_to_linear(max(color_enc * ratio_lr, vec3<f32>(0.0)));
}


// Response 9 (`sharpenVersion` 9, notes: benchmark-results/
// arts1-2026-11-29, ARTG1-SHP): beside a highlight the photo's tone curve
// renders at or near white, the halo's light half does not show (the
// curve's shoulder flattens it), so its dark half alone drew a dark line
// around clipped areas (Amount 100: 4.3 L* one pixel beside clipped white,
// against 1.5 on the dark side of an unclipped edge of about the same
// height). A pixel's darkening is cut by up to SHARPEN_V9_CLIPPED_UNDERSHOOT
// as the curve's slope weight (`sharpen_v7_tone_weight`) at the brightest
// pixel of the kernel falls from 0.4 to 0.1 of the weight at the kernel's
// mean; edges whose light side is shown keep response 8's halo. Like that
// weight it ignores the Exposure slider (the detail stage stays cached while
// Exposure moves): a highlight that reaches white only through raised
// Exposure keeps response 8's halo.
const SHARPEN_V9_CLIPPED_UNDERSHOOT: f32 = 0.5;
const SHARPEN_V9_HIDDEN_LO: f32 = 0.1;
const SHARPEN_V9_HIDDEN_HI: f32 = 0.4;

// Response 8's function with response 9's halo cut (a copy: shared code
// compiles differently, and response 8's exports stay byte-identical).
fn apply_sharpen_v9(
    color: vec3<f32>,
    coords_i: vec2<i32>,
    amount: f32,
    threshold: f32,
    is_raw: u32
) -> vec3<f32> {
    var color_enc = color;
    if (is_raw == 0u) {
        color_enc = linear_to_srgb_extended(color);
    }
    let l = select(get_luma(color_enc), sqrt(max(get_luma(color), 0.0)), is_raw == 1u);

    let radius = 1.0 + adjustments.global.sharpen_radius_offset;
    let detail = adjustments.global.sharpen_detail_offset / 25.0;
    let masking = adjustments.global.sharpen_masking;
    let detail_scale = select(1.0, adjustments.global.detail_scale, adjustments.global.detail_scale > 0.0);
    let radius_shape = select(sqrt(radius), radius, radius >= 1.0);
    let radius_gain = select(pow(radius, -0.75), pow(radius, -0.85), radius >= 1.0);
    let r = amount / 0.8;
    let r_above = max(amount - 0.8, 0.0) / 0.8;
    let detail_up = clamp(detail / 3.0, 0.0, 1.0);
    // Below Radius 1 the σ blur is nearly the pixel itself and the band
    // outweighs the signal: the tilts towards the fine band fall to half by
    // Radius 0.5.
    let tilt_radius = 0.5 + 0.5 * clamp(2.0 * radius - 1.0, 0.0, 1.0);
    let tilt = select(
        SHARPEN_DETAIL_TILT_LOW * detail,
        SHARPEN_DETAIL_TILT * pow(max(detail, 1e-6), SHARPEN_DETAIL_TILT_EXPONENT)
            * pow(min(r, SHARPEN_V2_TILT_AMOUNT_CAP), SHARPEN_DETAIL_TILT_AMOUNT) * tilt_radius,
        detail > 0.0,
    ) + select(0.0, SHARPEN_V2_TILT_FROM_AMOUNT * r_above * (1.0 - detail_up) * tilt_radius, detail >= 0.0);
    let tilt_active = abs(tilt) > 1e-5;
    let full_reach = sharpen_reach(radius, tilt_active, max(SHARPEN_RADIUS * radius_shape, 0.25));
    let sigma = select(
        sharpen_sigma(SHARPEN_RADIUS * radius_shape, detail_scale, full_reach),
        max(SHARPEN_RADIUS * detail_scale * radius_shape, 0.25),
        LEGACY_DETAIL_SCALE,
    );
    let wide_den = sharpen_wide_den(SHARPEN_RADIUS * radius_shape, sigma, detail_scale, full_reach);
    let narrow_fir = sharpen_fir(SHARPEN_RADIUS * radius_shape, full_reach, detail_scale);
    let wide_fir = sharpen_fir(2.0 * SHARPEN_RADIUS * radius_shape, full_reach, detail_scale);
    let scaled_reach = sharpen_reach(radius, tilt_active, sigma);
    let reach = select(max(scaled_reach, select(0, 3, narrow_fir.x > 0.5 || wide_fir.x > 0.5)), scaled_reach, LEGACY_DETAIL_SCALE);

    let dims_s = vec2<i32>(input_dims()) - vec2<i32>(1);
    // The spreads are summed around this pixel's own value, not around 0:
    // there the mean of squares less the squared mean cancels down to the
    // noise floor, and the rounding differences between the detail cache's
    // pipeline and a frame's became whole output codes (SH8C).
    let centre = sharpen_perc(load_input(clamp(coords_i, vec2<i32>(0), dims_s)).rgb, is_raw);
    var blur_sum = 0.0;
    var dev_sum = 0.0;
    var dev_sq = 0.0;
    var blur_w = 0.0;
    var blur_w2 = 0.0;
    var wide_sum = 0.0;
    var wide_w = 0.0;
    // Masking's neighbourhood: every pixel of the loop below, and beyond
    // it a sparse grid (see the masking step).
    let mask_sigma = max(SHARPEN_V4_MASK_SIGMA * detail_scale, 0.5);
    var m_sum = 0.0;
    var m_sq = 0.0;
    var m_w = 0.0;
    // The brightest pixel in the kernel.
    var brightest = centre;
    for (var sy = -reach; sy <= reach; sy = sy + 1) {
        for (var sx = -reach; sx <= reach; sx = sx + 1) {
            let w = select(
                sharpen_weight(narrow_fir, exp(-f32(sx * sx + sy * sy) / (2.0 * sigma * sigma)), sx, sy),
                exp(-f32(sx * sx + sy * sy) / (2.0 * sigma * sigma)),
                LEGACY_DETAIL_SCALE,
            );
            let c = clamp(coords_i + vec2<i32>(sx, sy), vec2<i32>(0), dims_s);
            let p = sharpen_perc(load_input(c).rgb, is_raw);
            blur_sum += p * w;
            dev_sum += (p - centre) * w;
            dev_sq += (p - centre) * (p - centre) * w;
            blur_w += w;
            blur_w2 += w * w;
            brightest = max(brightest, p);
            if (tilt_active) {
                let w2 = select(
                    sharpen_weight(wide_fir, exp(-f32(sx * sx + sy * sy) / wide_den), sx, sy),
                    exp(-f32(sx * sx + sy * sy) / (8.0 * sigma * sigma)),
                    LEGACY_DETAIL_SCALE,
                );
                wide_sum += p * w2;
                wide_w += w2;
            }
            if (masking > 0.0) {
                let wm = exp(-f32(sx * sx + sy * sy) / (2.0 * mask_sigma * mask_sigma));
                m_sum += (p - centre) * wm;
                m_sq += (p - centre) * (p - centre) * wm;
                m_w += wm;
            }
        }
    }
    let mean = blur_sum / blur_w;
    let dev_mean = dev_sum / blur_w;
    let kernel_var = max(dev_sq / blur_w - dev_mean * dev_mean, 0.0);
    var d = sharpen_detail(l, mean, is_raw);
    if (tilt_active) {
        let band = (mean - wide_sum / wide_w) * select(1.0, nr_fine_keep, nr_active);
        d -= tilt * band;
    }
    // Response 4: Radius 1's kernel high-pass share over this one's (1 at
    // and above Radius 1).
    var kernel_ratio = 1.0;
    if (radius < 1.0) {
        let sigma_1 = select(sharpen_sigma(SHARPEN_RADIUS, detail_scale, 2), max(SHARPEN_RADIUS * detail_scale, 0.25), LEGACY_DETAIL_SCALE);
        let fir_1 = sharpen_fir(SHARPEN_RADIUS, 2, detail_scale);
        var w_1 = 0.0;
        for (var ky = -2; ky <= 2; ky = ky + 1) {
            for (var kx = -2; kx <= 2; kx = kx + 1) {
                w_1 += exp(-f32(kx * kx + ky * ky) / (2.0 * sigma_1 * sigma_1));
            }
        }
        if (!LEGACY_DETAIL_SCALE && fir_1.x > 0.5) {
            w_1 = sharpen_fir_sum(fir_1);
        }
        kernel_ratio = max((1.0 - 1.0 / w_1) / max(1.0 - 1.0 / blur_w, 1e-3), 1.0);
    }
    let t_gate = max(threshold * SHARPEN_THRESHOLD_SCALE, 1e-4) / kernel_ratio;
    var gate = smoothstep(t_gate * 0.2, t_gate, abs(d));
    // Response 8: spread at the photo's noise level is noise, not detail.
    // The spread over the sharpening kernel less the noise's own share, as
    // it shows after the photo's tone curve (`sharpen_v7_tone_weight`, so
    // bright flat areas, whose noise the curve's shoulder compresses, are
    // not read as detail), over the noise's spread: q³ / (1 + q³), half at
    // SHARPEN_V8_GATE_HALF. Reduced renders keep the full-resolution level
    // (`luma_nr_sigma`): scaled by `detail_scale` as white noise, the gate
    // read correlated demosaiced noise as detail and reduced views showed up
    // to 1.6× (Radius 2.5) and 2.8× (Radius 2.5, Detail 100) the sharpening
    // of the export scaled down at ISO 6400–12800 (notes:
    // benchmark-results/tpx-thumb-parity-2026-11-12, TPX2).
    let noise = select(adjustments.global.noise_level, adjustments.global.noise_level * min(detail_scale, 1.0), LEGACY_DETAIL_SCALE);
    // What the mask view shows: the noise gate times Masking's.
    var view_gate = 1.0;
    if (noise > 0.0) {
        // The spread over the sharpening kernel (as `spread` below) against
        // the spread white noise of the photo's level has over it.
        let kernel_noise = noise * sqrt(max(1.0 - blur_w2 / (blur_w * blur_w), 1e-3));
        let above = sqrt(max(kernel_var - SHARPEN_V8_NOISE_FLOOR * kernel_noise * kernel_noise, 0.0));
        let qn = above * sharpen_v7_tone_weight(mean) / (SHARPEN_V8_GATE_HALF * kernel_noise);
        let qn3 = qn * qn * qn;
        gate *= qn3 / (1.0 + qn3);
        view_gate = qn3 / (1.0 + qn3);
    }
    let spread = sqrt(kernel_var);
    if (masking > 0.0) {
        // Outside the dense core, from σ 2 px on: every other point of the
        // even grid (alternating by row), each weighted for the 8 pixels it
        // stands for. The dense core keeps patterns at the grid's own
        // period (2 or 4 px) from vanishing in the samples.
        let step = select(1, 2, mask_sigma >= 2.0);
        let mask_reach = min(i32(ceil(2.0 * mask_sigma / f32(step))) * step, 6);
        let stride = select(1, 2 * step, step > 1);
        let area = f32(stride * step);
        for (var my = -mask_reach; my <= mask_reach; my = my + step) {
            let shift = select(0, step, step > 1 && ((my / step) & 1) != 0);
            for (var mx = -mask_reach + shift; mx <= mask_reach; mx = mx + stride) {
                if (max(abs(mx), abs(my)) <= reach) {
                    continue;
                }
                let w = area * exp(-f32(mx * mx + my * my) / (2.0 * mask_sigma * mask_sigma));
                let c = clamp(coords_i + vec2<i32>(mx, my), vec2<i32>(0), dims_s);
                let p = sharpen_perc(load_input(c).rgb, is_raw) - centre;
                m_sum += p * w;
                m_sq += p * p * w;
                m_w += w;
            }
        }
        // Summed around `centre`.
        let m_dev = m_sum / m_w;
        let m_mean = centre + m_dev;
        let mask_spread = sqrt(max(m_sq / m_w - m_dev * m_dev, 0.0));
        let t_mask = masking * pow(masking / 50.0, SHARPEN_V7_MASK_EXPONENT) * SHARPEN_MASK_SCALE * SHARPEN_V4_MASK_SCALE;
        // The photo's own noise leaves its spread out (`noise_level`, the
        // full-resolution noise in this square-root encoding; fewer pixels
        // per preview pixel average it down), and the rest is read as it
        // shows after the photo's tone curve.
        let texture = sqrt(max(mask_spread * mask_spread - SHARPEN_V7_NOISE_FLOOR * noise * noise, 0.0));
        let shown = texture * sharpen_v7_tone_weight(m_mean);
        // The floor keeps q³ finite for Masking near 0 (below about 0.1).
        let q = shown / max(SHARPEN_V7_MASK_HALF * t_mask, 1e-6);
        let q3 = q * q * q;
        gate *= q3 / (1.0 + q3);
        view_gate *= q3 / (1.0 + q3);
    }
    if (SHARPEN_VIEW && adjustments.global.show_clipping == SHARPEN_VIEW_MASK) {
        return sharpen_view_mark(view_gate);
    }
    if (detail > 0.0) {
        let excess = max(spread / SHARPEN_EDGE_SPREAD - 1.0, 0.0);
        gate /= 1.0 + SHARPEN_EDGE_DAMP * detail / 3.0 * pow(r, SHARPEN_V2_EDGE_AMOUNT) * excess;
    }
    let progression = select(
        SHARPEN_V2_GAIN_PROGRESSION + SHARPEN_V2_GAIN_PROGRESSION_LOW * detail,
        SHARPEN_V2_GAIN_PROGRESSION,
        detail > 0.0,
    );
    let detail_gain = select(
        exp2(SHARPEN_DETAIL_GAIN_LOW * detail),
        pow(1.0 + detail, SHARPEN_DETAIL_GAIN_HIGH * (1.0 - SHARPEN_V2_DETAIL_CONCAVE * (1.0 - detail_up))),
        detail > 0.0,
    );
    let scale = detail_gain * radius_gain * pow(1.0 + max(detail, 0.0), SHARPEN_DETAIL_FINE);
    var gain = SHARPEN_V2_GAIN_40 * pow(r, progression) * scale;
    // Below Radius 1 the gain rises to keep the fine band; the halo
    // ceiling does not.
    let ceiling = SHARPEN_V2_HALO_40 * pow(r, SHARPEN_V2_HALO_AMOUNT) * scale / max(radius_gain, 1.0)
        * exp2(select(0.0, SHARPEN_DETAIL_HALO_HIGH, detail > 0.0) * detail);
    gain *= pow(kernel_ratio, SHARPEN_V4_GAIN_KERNEL);
    let knee = 1.0 + (SHARPEN_DETAIL_KNEE - 1.0) * detail_up;
    let x = gain * d;
    let delta = x / pow(1.0 + pow(abs(x) / ceiling, knee), 1.0 / knee);
    var weighted = delta * gate;
    weighted *= smoothstep(SHARPEN_V3_SHADOW_LO, SHARPEN_V3_SHADOW_HI, l)
        * (1.0 + SHARPEN_V3_HIGHLIGHT_LIFT * smoothstep(SHARPEN_V3_HIGHLIGHT_LO, SHARPEN_V3_HIGHLIGHT_HI, l));
    if (weighted < 0.0) {
        // How much flatter the photo's tone curve renders the brightest
        // neighbour's overshoot than this pixel's undershoot.
        let shown = sharpen_v7_tone_weight(brightest) / max(sharpen_v7_tone_weight(mean), 1e-6);
        let hidden = 1.0 - smoothstep(SHARPEN_V9_HIDDEN_LO, SHARPEN_V9_HIDDEN_HI, shown);
        weighted *= 1.0 - SHARPEN_V9_CLIPPED_UNDERSHOOT * hidden;
    }
    let l_sharp = max(l + weighted, l * 0.4);
    let shadow_floor_lr = select(0.03, 0.10, is_raw == 1u);
    let protect = smoothstep(0.0, shadow_floor_lr, l) * (1.0 - smoothstep(0.92, 1.0, l));
    let l_out = max(mix(l, l_sharp, protect), 0.0);
    let ratio_lr = l_out / max(l, 1e-4);
    if (is_raw == 1u) {
        return color * (ratio_lr * ratio_lr);
    }
    return srgb_to_linear(max(color_enc * ratio_lr, vec3<f32>(0.0)));
}

// Response 6 (`sharpenVersion` 6, notes: reference/detail.md "Sharpening
// response 6"): response 5, and for JPEGs and other non-RAW sources above
// Amount 40 the change grows by (amount / 40)^0.15. On JPEGs both editors
// sharpen the same pixels; response 5 gave 9–31 % less fine detail than
// Camera Raw from Amount 80 to 150 (median of eight frames) with halos
// 1.5–4 below its. Scaling the change equals scaling the gain and the halo
// ceiling together (the limiter is homogeneous in them), so it is done on
// the sharpened result, in the sRGB-encoded space the non-RAW sharpening
// works in. RAW photos render as response 5.
const SHARPEN_V6_NON_RAW_REACH: f32 = 0.15;

fn sharpen_v6_reach(before: vec3<f32>, sharpened: vec3<f32>, amount: f32) -> vec3<f32> {
    let f = pow(amount / 0.8, SHARPEN_V6_NON_RAW_REACH);
    let base = linear_to_srgb_extended(before);
    let change = linear_to_srgb_extended(sharpened) - base;
    return srgb_to_linear(max(base + f * change, vec3<f32>(0.0)));
}

fn apply_centre_local_contrast(
    color_in: vec3<f32>,
    centre_amount: f32,
    coords_i: vec2<i32>,
    blurred_color_srgb: vec3<f32>,
    is_raw: u32
) -> vec3<f32> {
    if (centre_amount == 0.0) {
        return color_in;
    }
    let full_dims_f = vec2<f32>(input_dims());
    let coord_f = vec2<f32>(coords_i);
    let midpoint = 0.4;
    let feather = 0.375;
    let aspect = full_dims_f.y / full_dims_f.x;
    let uv_centered = (coord_f / full_dims_f - 0.5) * 2.0;
    let d = length(uv_centered * vec2<f32>(1.0, aspect)) * 0.5;
    let vignette_mask = smoothstep(midpoint - feather, midpoint + feather, d);
    let centre_mask = 1.0 - vignette_mask;

    const CLARITY_SCALE: f32 = 0.9;
    var processed_color = color_in;
    let clarity_strength = centre_amount * (2.0 * centre_mask - 1.0) * CLARITY_SCALE;

    if (abs(clarity_strength) > 0.001) {
        processed_color = apply_local_contrast(processed_color, blurred_color_srgb, clarity_strength, is_raw, 1u, 0.0);
    }

    return processed_color;
}

fn apply_centre_tonal_and_color(
    color_in: vec3<f32>,
    centre_amount: f32,
    coords_i: vec2<i32>
) -> vec3<f32> {
    if (centre_amount == 0.0) {
        return color_in;
    }
    let full_dims_f = vec2<f32>(input_dims());
    let coord_f = vec2<f32>(coords_i);
    let midpoint = 0.4;
    let feather = 0.375;
    let aspect = full_dims_f.y / full_dims_f.x;
    let uv_centered = (coord_f / full_dims_f - 0.5) * 2.0;
    let d = length(uv_centered * vec2<f32>(1.0, aspect)) * 0.5;
    let vignette_mask = smoothstep(midpoint - feather, midpoint + feather, d);
    let centre_mask = 1.0 - vignette_mask;

    const EXPOSURE_SCALE: f32 = 0.5;
    const VIBRANCE_SCALE: f32 = 0.4;
    const SATURATION_CENTER_SCALE: f32 = 0.3;
    const SATURATION_EDGE_SCALE: f32 = 0.8;

    var processed_color = color_in;

    let exposure_boost = centre_mask * centre_amount * EXPOSURE_SCALE;
    processed_color = apply_linear_exposure(processed_color, exposure_boost);

    let vibrance_center_boost = centre_mask * centre_amount * VIBRANCE_SCALE;
    let saturation_center_boost = centre_mask * centre_amount * SATURATION_CENTER_SCALE;
    let saturation_edge_effect = -(1.0 - centre_mask) * centre_amount * SATURATION_EDGE_SCALE;
    let total_saturation_effect = saturation_center_boost + saturation_edge_effect;
    processed_color = apply_creative_color(processed_color, total_saturation_effect, vibrance_center_boost);

    return processed_color;
}

// Dehaze, modelled on Capture One's and Lightroom's responses
// (notes: reference/tone-controls.md); the renderer receives slider / 750. Both
// darken shadows and midtones by an almost even amount in EV that fades out
// towards white, raise local contrast and chroma; lowering lifts the
// midtones while sparing the blacks. A linear veil subtraction would crush
// the deepest shadows instead. Regional haze (the dark channel of the large
// blur) strengthens the effect where there is haze.
const DEHAZE_SCALE: f32 = 7.5;
const DEHAZE_LOCAL_HAZE: f32 = 0.5;
const DEHAZE_DARKEN_EV: f32 = 1.25;
const DEHAZE_LIFT: f32 = 0.46;
const DEHAZE_LOCAL_CONTRAST: f32 = 0.75;
const DEHAZE_CHROMA: f32 = 0.75;

fn apply_dehaze(color: vec3<f32>, blurred_color_input_space: vec3<f32>, is_raw: u32, amount: f32) -> vec3<f32> {
    if (amount == 0.0) { return color; }

    var blurred_linear: vec3<f32>;
    if (is_raw == 1u) {
        blurred_linear = blurred_color_input_space;
    } else {
        blurred_linear = srgb_to_linear(blurred_color_input_space);
    }
    // The Camera Raw look's curve steepens the lower tones, so Dehaze is
    // scaled to Lightroom's response there.
    let look_gain = select(1.0, select(CR_DEHAZE_LOWER, CR_DEHAZE_RAISE, amount > 0.0), base_look_is_camera_raw());
    let a = clamp(amount * DEHAZE_SCALE * look_gain, -1.0, 1.0);
    let safe = gamut_floor(color);
    let luma = max(get_luma(safe), 0.0001);
    let blurred_luma = max(get_luma(max(blurred_linear, vec3<f32>(0.0))), 0.0001);
    let regional_dark = max(min(blurred_linear.r, min(blurred_linear.g, blurred_linear.b)), 0.0);
    let haze = clamp(regional_dark / 0.95, 0.0, 1.0);
    let w = a * (1.0 + DEHAZE_LOCAL_HAZE * haze);
    // Perceptual tone; scene values may exceed 1 before tone mapping.
    let t = pow(luma, 0.4545);
    let band = 2.0 * tanh(log2(luma / blurred_luma) * 0.5);

    var ev: f32;
    var contrast: f32;
    var chroma: f32;
    if (w > 0.0) {
        ev = -DEHAZE_DARKEN_EV * w * (1.0 - smoothstep(0.3, 1.4, t));
        contrast = w * DEHAZE_LOCAL_CONTRAST;
        chroma = 1.0 + w * DEHAZE_CHROMA * select(1.0, CR_DEHAZE_CHROMA, base_look_is_camera_raw());
    } else {
        // A monotone lift towards white in the perceptual domain (its slope
        // stays above 1 − DEHAZE_LIFT), so tones never swap order; blacks
        // are spared. An EV bump on the midtones inverted tones at -100.
        // Adding haze is uniform (no regional modulation) and its contrast
        // reduction is capped: pulling pixels further towards the large blur
        // smeared the image into blotches.
        let p = min(t, 1.0);
        let lifted = p + DEHAZE_LIFT * -a * smoothstep(0.0, 0.5, p) * (1.0 - p);
        ev = 2.2 * log2(max(lifted, 0.0001) / max(p, 0.0001));
        contrast = max(a * DEHAZE_LOCAL_CONTRAST * 0.8, -0.3);
        chroma = max(1.0 + a * 0.75, 0.0);
    }
    var result = safe * exp2(ev + band * contrast);
    let result_luma = get_luma(result);
    result = mix(vec3<f32>(result_luma), result, chroma);
    return gamut_floor(result);
}

// Lowered Dehaze of `dehazeVersion` 2 (image_processing.rs `DEHAZE_VERSION`),
// fitted to Camera Raw's negative Dehaze on half of the slider atlas's 48
// frames (notes: benchmark-results/atf1-dehaze-negative-2026-11-10): a veil.
// The tones rise towards white in the perceptual domain, the blacks with
// them (Camera Raw lifts black by 30 L* at −100; version 1 spared it), each
// pixel moves towards the large blur in log luminance (local contrast at
// −100 about half, where version 1 stopped at −50's loss), and chroma
// fades. `a` is the slider's share of its range, the same under every look
// (fitted under the Camera Raw look every RAW file gets). Laws in `a` are
// (linear, quadratic) or (offset, per a) pairs through the fits at −50 and
// −100.
//
// Share of the remaining headroom the tones rise by (linear, quadratic).
const DEHAZE2_LIFT: vec2<f32> = vec2<f32>(0.3666, 0.0844);
// Share of that lift black gets (offset, per a); the full lift from
// DEHAZE2_BLACK_END (perceptual) up.
const DEHAZE2_BLACK: vec2<f32> = vec2<f32>(0.2021, 0.0888);
const DEHAZE2_BLACK_END: f32 = 0.65;
// Share of a pixel's log2 distance to the large blur that goes (linear,
// quadratic), for pixels brighter than their surroundings (x, y) and darker
// ones (z, w): darker ones less, and levelling off sooner (below), so the
// dark side of a strong edge keeps a light rim no larger than Camera Raw's.
const DEHAZE2_PULL: vec4<f32> = vec4<f32>(0.5565, 0.139, 0.5012, -0.21);
// Distance (EV) at which the pull levels off (offset, per a), brighter
// (x, y) and darker pixels (z, w); never under DEHAZE2_REACH_MIN.
const DEHAZE2_REACH: vec4<f32> = vec4<f32>(-1.197, 4.7648, -0.7491, 3.4948);
const DEHAZE2_REACH_MIN: f32 = 0.3;
// Chroma lost (linear, quadratic).
const DEHAZE2_FADE: vec2<f32> = vec2<f32>(0.5852, 0.0244);
// The veil is mostly a gain on the colour (its largest share), which keeps
// the colours' proportions, and added near black: a gain would leave a
// clipped black pixel black beside its lifted neighbours. The luminance at
// which the gain has half its largest share.
const DEHAZE2_GAIN_SHARE: f32 = 0.94;
const DEHAZE2_ADD_LUMA: f32 = 0.002;

fn apply_dehaze_lower_v2(color: vec3<f32>, blurred_color_input_space: vec3<f32>, is_raw: u32, amount: f32) -> vec3<f32> {
    var blurred_linear: vec3<f32>;
    if (is_raw == 1u) {
        blurred_linear = blurred_color_input_space;
    } else {
        blurred_linear = srgb_to_linear(blurred_color_input_space);
    }
    let a = clamp(-amount * DEHAZE_SCALE, 0.0, 1.0);
    let safe = gamut_floor(color);
    let luma = max(get_luma(safe), 0.0001);
    let blurred_luma = max(get_luma(max(blurred_linear, vec3<f32>(0.0))), 0.0001);
    let offset = log2(luma / blurred_luma);
    let darker = offset < 0.0;
    let pull_law = select(DEHAZE2_PULL.xy, DEHAZE2_PULL.zw, darker);
    let reach_law = select(DEHAZE2_REACH.xy, DEHAZE2_REACH.zw, darker);
    let reach = max(reach_law.x + reach_law.y * a, DEHAZE2_REACH_MIN);
    let pull = exp2(-a * (pull_law.x + pull_law.y * a) * reach * tanh(offset / reach));
    let pulled = safe * pull;
    let pulled_luma = max(luma * pull, 0.0001);
    // A monotone lift in the perceptual domain (slope above 1 − lift), so
    // tones never swap order; scene values above 1 stay.
    let p = pow(pulled_luma, 0.4545);
    let pc = min(p, 1.0);
    let lift = a * (DEHAZE2_LIFT.x + DEHAZE2_LIFT.y * a);
    let black = DEHAZE2_BLACK.x + DEHAZE2_BLACK.y * a;
    let veil_luma = pow(p + lift * (1.0 - pc) * mix(black, 1.0, smoothstep(0.0, DEHAZE2_BLACK_END, pc)), 2.2);
    let gain_share = DEHAZE2_GAIN_SHARE * pulled_luma / (pulled_luma + DEHAZE2_ADD_LUMA);
    let veiled = mix(pulled + vec3<f32>(veil_luma - pulled_luma), pulled * (veil_luma / pulled_luma), gain_share);
    let keep = 1.0 - a * (DEHAZE2_FADE.x + DEHAZE2_FADE.y * a);
    return gamut_floor(mix(vec3<f32>(get_luma(veiled)), veiled, keep));
}

// Dehaze of `dehazeVersion` 3 (image_processing.rs `DEHAZE_VERSION`): the
// veil and raised Dehaze's darkening adapt to the photo's airlight, measured
// once on the decode (airlight.rs), so preview, export and every crop agree
// (notes: benchmark-results/dhz3-dehaze-airlight-2026-11-12). Camera Raw's
// lowered Dehaze mixes towards a level estimated from the photo, below white
// on frames without near-white areas, and darkens tones above it.
//
// The airlight level in the perceptual domain the veil works in: (offset,
// per unit of the airlight's perceptual level) at a = 0.5 (xy) and a = 1
// (zw), linear in a between and below; fitted on 64 frames against Camera
// Raw at −50 and −100, the rule's form chosen on 200 held-out halves.
const DEHAZE3_AIR: vec4<f32> = vec4<f32>(0.40, 0.76, 0.32, 0.72);
// The level's range (the fit's: below it was not tried, above it is white).
const DEHAZE3_AIR_RANGE: vec2<f32> = vec2<f32>(0.5, 1.0);
// The airlight assumed when the photo's was not measured (the 64 frames'
// median, linear).
const DEHAZE3_AIR_UNKNOWN: f32 = 0.44;
// Share of the distance to the airlight level the tones move by (linear,
// quadratic): 0.216 at −50, 0.6 at −100 (the 64 frames' median tone bands
// centred on Camera Raw's); tones above the level darken by it.
const DEHAZE3_LIFT: vec2<f32> = vec2<f32>(0.264, 0.336);

// The photo's airlight level (perceptual) for a slider share `a`: the
// measured airlight follows the photo's Exposure, as the pixels it was
// measured on do.
fn dehaze3_air_level(a: f32) -> f32 {
    let measured = adjustments.global.airlight;
    let linear = select(DEHAZE3_AIR_UNKNOWN, measured, measured > 0.0) * exp2(adjustments.global.exposure);
    let rule = mix(DEHAZE3_AIR.xy, DEHAZE3_AIR.zw, (a - 0.5) / 0.5);
    return clamp(rule.x + rule.y * pow(linear, 0.4545), DEHAZE3_AIR_RANGE.x, DEHAZE3_AIR_RANGE.y);
}

fn apply_dehaze_lower_v3(color: vec3<f32>, blurred_color_input_space: vec3<f32>, is_raw: u32, amount: f32) -> vec3<f32> {
    var blurred_linear: vec3<f32>;
    if (is_raw == 1u) {
        blurred_linear = blurred_color_input_space;
    } else {
        blurred_linear = srgb_to_linear(blurred_color_input_space);
    }
    let a = clamp(-amount * DEHAZE_SCALE, 0.0, 1.0);
    let safe = gamut_floor(color);
    let luma = max(get_luma(safe), 0.0001);
    let blurred_luma = max(get_luma(max(blurred_linear, vec3<f32>(0.0))), 0.0001);
    let offset = log2(luma / blurred_luma);
    let darker = offset < 0.0;
    let pull_law = select(DEHAZE2_PULL.xy, DEHAZE2_PULL.zw, darker);
    let reach_law = select(DEHAZE2_REACH.xy, DEHAZE2_REACH.zw, darker);
    let reach = max(reach_law.x + reach_law.y * a, DEHAZE2_REACH_MIN);
    let pull = exp2(-a * (pull_law.x + pull_law.y * a) * reach * tanh(offset / reach));
    let pulled = safe * pull;
    let pulled_luma = max(luma * pull, 0.0001);
    // Towards the airlight level in the perceptual domain, a monotone map
    // (slope above 1 − lift); blacks rise less, as version 2's.
    let p = pow(pulled_luma, 0.4545);
    let pc = min(p, 1.0);
    let air = dehaze3_air_level(a);
    let lift = a * (DEHAZE3_LIFT.x + DEHAZE3_LIFT.y * a);
    var d = lift * (air - pc);
    if (pc < air) {
        d *= mix(DEHAZE2_BLACK.x + DEHAZE2_BLACK.y * a, 1.0, smoothstep(0.0, DEHAZE2_BLACK_END, pc));
    }
    let veil_luma = pow(max(p + d, 0.0001), 2.2);
    let gain_share = DEHAZE2_GAIN_SHARE * pulled_luma / (pulled_luma + DEHAZE2_ADD_LUMA);
    let veiled = mix(pulled + vec3<f32>(veil_luma - pulled_luma), pulled * (veil_luma / pulled_luma), gain_share);
    let keep = 1.0 - a * (DEHAZE2_FADE.x + DEHAZE2_FADE.y * a);
    return gamut_floor(mix(vec3<f32>(get_luma(veiled)), veiled, keep));
}

// Raised Dehaze of `dehazeVersion` 3: `apply_dehaze`'s raising with the
// darkening's fade towards white measured relative to the photo's airlight
// level (at −50's rule), so frames without near-white areas keep their
// brightest tones as Camera Raw does.
fn apply_dehaze_raise_v3(color: vec3<f32>, blurred_color_input_space: vec3<f32>, is_raw: u32, amount: f32) -> vec3<f32> {
    var blurred_linear: vec3<f32>;
    if (is_raw == 1u) {
        blurred_linear = blurred_color_input_space;
    } else {
        blurred_linear = srgb_to_linear(blurred_color_input_space);
    }
    let look_gain = select(1.0, CR_DEHAZE_RAISE, base_look_is_camera_raw());
    let a = clamp(amount * DEHAZE_SCALE * look_gain, 0.0, 1.0);
    let safe = gamut_floor(color);
    let luma = max(get_luma(safe), 0.0001);
    let blurred_luma = max(get_luma(max(blurred_linear, vec3<f32>(0.0))), 0.0001);
    let regional_dark = max(min(blurred_linear.r, min(blurred_linear.g, blurred_linear.b)), 0.0);
    let haze = clamp(regional_dark / 0.95, 0.0, 1.0);
    let w = a * (1.0 + DEHAZE_LOCAL_HAZE * haze);
    let t = pow(luma, 0.4545) / dehaze3_air_level(0.5);
    let band = 2.0 * tanh(log2(luma / blurred_luma) * 0.5);
    let ev = -DEHAZE_DARKEN_EV * w * (1.0 - smoothstep(0.3, 1.4, t));
    let contrast = w * DEHAZE_LOCAL_CONTRAST;
    let chroma = 1.0 + w * DEHAZE_CHROMA * select(1.0, CR_DEHAZE_CHROMA, base_look_is_camera_raw());
    var result = safe * exp2(ev + band * contrast);
    let result_luma = get_luma(result);
    result = mix(vec3<f32>(result_luma), result, chroma);
    return gamut_floor(result);
}

// Raised Dehaze's colour boost of `dehazeVersion` 5. Versions 3 and 4 push
// each channel away from the luminance by the same factor, up to ×2.5 at
// +100 under the Camera Raw look: warm-lit near-neutral walls went mustard or
// olive (Canon 5DS cabinet at +100: Oklab chroma +0.038 and hue +6.4° in the
// cream areas, Camera Raw +0.021 and +1.7°). Version 5 gives colours of
// little chroma DEHAZE5_CHROMA_SHARE of that boost and saturated ones all of
// it (DEHAZE5_SATURATED: the pixel's Oklab chroma before the boost), where
// Camera Raw's gain matches version 4's. The boost stays a push away from
// the luminance, so a colour keeps its chromaticity line (an Oklab-chroma
// scale drew hue outlines on the artefact gate's saturated LED blue).
// Over 27 photos (9 warm-lit, 18 general) against Camera Raw 18 the chroma
// change of near-neutral and pastel areas is closest at 0.5–0.7 of the
// earlier boost (notes: benchmark-results/dhcast1-2026-11-30).
const DEHAZE5_CHROMA_SHARE: f32 = 0.6;
const DEHAZE5_SATURATED: vec2<f32> = vec2<f32>(0.10, 0.20);

fn dehaze5_chroma(color: vec3<f32>, chroma: f32, guard: f32) -> vec3<f32> {
    let c = length(linear_srgb_to_oklab(gamut_floor(color)).yz);
    let share = mix(mix(DEHAZE5_CHROMA_SHARE, 1.0, smoothstep(DEHAZE5_SATURATED.x, DEHAZE5_SATURATED.y, c)), 1.0, guard);
    return gamut_floor(mix(vec3<f32>(get_luma(color)), color, 1.0 + (chroma - 1.0) * share));
}

// Dehaze of `dehazeVersion` 4: version 3's responses with the local band
// and the regional haze measured against the level fields Clarity version 5
// reads (`apply_band_contrast_log_v5`; the large blur's alpha holds D, the
// surroundings' blurred offsets from the input pixel's level, each softly
// clipped and fading out across strong steps before it was blurred). Version
// 3 measured both against the plain large blur, which reaches across strong
// edges: beside clipped white the blur is bright, so raised Dehaze darkened
// a band along it (up to 16 L* at +100) and drew rims on narrow bars
// (notes: benchmark-results/dhh1-2026-11-29).
// The band is −D (the input's offset from its edge-aware surroundings), so
// it no longer carries the photo's Exposure as version 3's did (the
// processed pixel against the input's blur). The regional haze is the
// plain blur's dark channel per unit of its luminance (a smooth colour
// ratio) times the edge-aware surroundings' luminance: with the plain
// blur's dark channel the clipped-white halo stayed at 1.8 L* at +100
// (0.4 with this one). Lowering pulls each pixel towards its edge-aware
// surroundings instead of the plain blur.
// Measured cost: the band is now free of the edge overshoot that carried
// most of version 3's medium-scale contrast, so the same slider value
// raises it less (slider atlas, same value, G(4s) − G(16s) detail ratio:
// +50 0.98 / +100 0.96 against version 3's 1.11 / 1.17 and Camera Raw's
// 1.08 / 1.16; lowered −50 0.91 / −100 0.68 against 0.83 / 0.51 and
// 0.83 / 0.53); recorded as open (notes: parity-gaps/G06-presence.md).

fn dehaze4_offset(coords: vec2<i32>) -> f32 {
    return -textureLoad(structure_blur_texture, coords, 0).a;
}

fn dehaze4_haze(blurred_linear: vec3<f32>, input_luma: f32, coords: vec2<i32>) -> f32 {
    let regional_dark = max(min(blurred_linear.r, min(blurred_linear.g, blurred_linear.b)), 0.0);
    let blurred_luma = max(get_luma(max(blurred_linear, vec3<f32>(0.0))), 0.0001);
    let level = log2(max(input_luma, 0.0001) + 0.004);
    let surroundings = max(exp2(level - dehaze4_offset(coords)) - 0.004, 0.0);
    return clamp(min(regional_dark / blurred_luma, 1.0) * surroundings / 0.95, 0.0, 1.0);
}

// Raised Dehaze's darkening of `dehazeVersion` 5, refitted to Camera Raw's
// tone bands; a tone change only (the band and the haze stay version 4's, so
// no new rims). Version 4 darkened the light half
// 3.5–8 L* more than Camera Raw at +50 / +100 (median bands of the slider
// atlas), which squeezed the steps between tones: same-value medium-scale
// travel 0.98 / 0.96 (notes: benchmark-results/dhz2-2026-11-30). The fade
// towards white starts lower and has two stages, a first drop across the low
// midtones and a fade to nothing by the airlight level, each at least half a
// unit of `t` wide; fitted on the atlas's 24 tuning frames at +50 and +100
// (notes: benchmark-results/dhz3-2026-11-30). Darkening kept from `t` 0 to
// DEHAZE5_FADE.x; the share that goes over the first stage (z) between x and
// x + y; the rest (1 − z) between DEHAZE5_FADE_END.x and its .y.
const DEHAZE5_FADE: vec3<f32> = vec3<f32>(0.18, 0.5, 0.75);
const DEHAZE5_FADE_END: vec2<f32> = vec2<f32>(0.67, 1.32);

// The share of raised Dehaze's darkening a pixel at perceptual level `t`
// (relative to the airlight level) keeps in version 5 (version 4:
// 1 − smoothstep(0.3, 1.4, t)).
fn dehaze_raise_fade(t: f32) -> f32 {
    return 1.0 - DEHAZE5_FADE.z * smoothstep(DEHAZE5_FADE.x, DEHAZE5_FADE.x + DEHAZE5_FADE.y, t)
        - (1.0 - DEHAZE5_FADE.z) * smoothstep(DEHAZE5_FADE_END.x, DEHAZE5_FADE_END.y, t);
}

// Headroom guard of version 5: a colour whose brightest channel is near
// white keeps version 4's darkening and colour boost. A bright, clearly
// coloured highlight (a sunset, a lit red or orange surface) has a moderate
// luminance and a channel close to white. Version 4's darkening by the
// luminance kept that channel under white, and its full boost drove the
// weakest channel below zero, where the gamut floor drew the colour back;
// with version 5's lighter darkening and smaller near-neutral boost, Clarity
// pushed the channel over white where version 4 and Camera Raw keep it
// (photo gate, Clarity +50 and Dehaze +50: up to 3.4 pp more clipped pixels
// per photo; notes: benchmark-results/dhz3-2026-11-30). `m` is the brightest
// channel's level in `t`'s units; the guard rises over DEHAZE5_GUARD_LEVEL in
// `m` and over DEHAZE5_GUARD_COLOUR in the brightest channel's share above
// the luminance, so near-neutral midtones keep version 5's response; over
// DEHAZE5_GUARD_WHITE in `m` it rises for every colour, so a highlight just
// under white is not lifted over it either.
const DEHAZE5_GUARD_LEVEL: vec2<f32> = vec2<f32>(0.45, 0.7);
const DEHAZE5_GUARD_COLOUR: vec2<f32> = vec2<f32>(0.1, 0.3);
const DEHAZE5_GUARD_WHITE: vec2<f32> = vec2<f32>(0.8, 1.0);

fn dehaze5_guard(color: vec3<f32>, luma: f32, air: f32) -> f32 {
    let brightest = max(color.r, max(color.g, color.b));
    let m = pow(max(brightest, 0.0), 0.4545) / air;
    let colour = 1.0 - luma / max(brightest, 0.0001);
    let coloured = smoothstep(DEHAZE5_GUARD_LEVEL.x, DEHAZE5_GUARD_LEVEL.y, m)
        * smoothstep(DEHAZE5_GUARD_COLOUR.x, DEHAZE5_GUARD_COLOUR.y, colour);
    return max(coloured, smoothstep(DEHAZE5_GUARD_WHITE.x, DEHAZE5_GUARD_WHITE.y, m));
}

fn apply_dehaze_raise_v4(color: vec3<f32>, blurred_color_input_space: vec3<f32>, is_raw: u32, amount: f32, input_luma: f32, coords: vec2<i32>) -> vec3<f32> {
    var blurred_linear: vec3<f32>;
    if (is_raw == 1u) {
        blurred_linear = blurred_color_input_space;
    } else {
        blurred_linear = srgb_to_linear(blurred_color_input_space);
    }
    let look_gain = select(1.0, CR_DEHAZE_RAISE, base_look_is_camera_raw());
    let a = clamp(amount * DEHAZE_SCALE * look_gain, 0.0, 1.0);
    let safe = gamut_floor(color);
    let luma = max(get_luma(safe), 0.0001);
    let haze = dehaze4_haze(blurred_linear, input_luma, coords);
    let w = a * (1.0 + DEHAZE_LOCAL_HAZE * haze);
    let t = pow(luma, 0.4545) / dehaze3_air_level(0.5);
    let band = 2.0 * tanh(dehaze4_offset(coords) * 0.5);
    let ev = -DEHAZE_DARKEN_EV * w * (1.0 - smoothstep(0.3, 1.4, t));
    let contrast = w * DEHAZE_LOCAL_CONTRAST;
    let chroma = 1.0 + w * DEHAZE_CHROMA * select(1.0, CR_DEHAZE_CHROMA, base_look_is_camera_raw());
    var result = safe * exp2(ev + band * contrast);
    let result_luma = get_luma(result);
    result = mix(vec3<f32>(result_luma), result, chroma);
    return gamut_floor(result);
}

// Raised Dehaze of `dehazeVersion` 5: version 4's with `dehaze5_chroma`
// for the colour boost and `dehaze_raise_fade` for the darkening, both
// under `dehaze5_guard`. Its own function beside version 4's, which stays as
// it was so saved version-4 edits export as before.
fn apply_dehaze_raise_v5(color: vec3<f32>, blurred_color_input_space: vec3<f32>, is_raw: u32, amount: f32, input_luma: f32, coords: vec2<i32>) -> vec3<f32> {
    var blurred_linear: vec3<f32>;
    if (is_raw == 1u) {
        blurred_linear = blurred_color_input_space;
    } else {
        blurred_linear = srgb_to_linear(blurred_color_input_space);
    }
    let look_gain = select(1.0, CR_DEHAZE_RAISE, base_look_is_camera_raw());
    let a = clamp(amount * DEHAZE_SCALE * look_gain, 0.0, 1.0);
    let safe = gamut_floor(color);
    let luma = max(get_luma(safe), 0.0001);
    let haze = dehaze4_haze(blurred_linear, input_luma, coords);
    let w = a * (1.0 + DEHAZE_LOCAL_HAZE * haze);
    let air = dehaze3_air_level(0.5);
    let t = pow(luma, 0.4545) / air;
    let band = 2.0 * tanh(dehaze4_offset(coords) * 0.5);
    let guard = dehaze5_guard(safe, luma, air);
    let ev = -DEHAZE_DARKEN_EV * w * mix(dehaze_raise_fade(t), 1.0 - smoothstep(0.3, 1.4, t), guard);
    let contrast = w * DEHAZE_LOCAL_CONTRAST;
    let chroma = 1.0 + w * DEHAZE_CHROMA * select(1.0, CR_DEHAZE_CHROMA, base_look_is_camera_raw());
    return dehaze5_chroma(safe * exp2(ev + band * contrast), chroma, guard);
}

// Raised Clarity with raised Dehaze of `dehazeVersion` 6 (task CLDH3,
// notes: benchmark-results/cldh2-2026-12-06, cldh3-2026-12-06). Camera
// Raw's Clarity +50 with Dehaze +50 darkens L* 20–50 by about 2.7 L* more
// than the two alone (90 photos, sd 1.4 between photos); ours adds them.
// Where both are raised, a RAW under the Camera Raw look moves its output L*
// by a gain on its linear colour (hue kept), per pixel and without a blur,
// by a tone curve S(L) of that L* (`CLDH6_S`) times (Clarity / 50)·(Dehaze
// / 50), at most 1×. S is fitted on the photo gate's 45 tuning photos to
// Camera Raw's remaining tone error of version 5 at Clarity +50 / Dehaze
// +50, with L* 0–10 and L* 60 and up held at 0 (fitted there, it clipped
// near-black detail and made the gate's highlight windows worse). Its slope
// stays within ±0.45, so tones keep their order. CLDH2's rule also scaled our own Clarity change (by
// 1–2), which scaled Clarity's halos too (rims of 3–4.6 L* on the artefact
// gate's LED wall). Only +50 / +50 is measured: below it the product
// scaling is assumed, beyond it the shift is held, not extrapolated.
// Clarity or Dehaze at 0 or below, and Clarity alone or Dehaze alone,
// render as version 5.
const CLDH6_S = array<f32, 11>(0.0, 0.0, -4.32, -1.86, -2.81, -1.28, 0.0, 0.0, 0.0, 0.0, 0.0);

// Whether a pixel takes `apply_clarity_dehaze_v6`: both slider values
// (renderer value × 125 / × 750) raised, Clarity version 5, Dehaze 6, a RAW
// under the Camera Raw look (the only look the rule was measured on).
fn clarity_dehaze_v6_active(clarity: f32, dehaze: f32, is_raw: u32) -> bool {
    return DEHAZE_V3 && adjustments.global.dehaze_version >= 6u && adjustments.global.clarity_version >= 5u
        && is_raw == 1u && adjustments.global.tonemapper_mode >= 2u && clarity > 0.0 && dehaze > 0.0;
}

// `display`: the look's output; `clarity` and `dehaze` slider values (both
// above 0).
fn apply_clarity_dehaze_v6(display: vec3<f32>, clarity: f32, dehaze: f32) -> vec3<f32> {
    let rgb = decode_signed(display);
    let y = get_luma(rgb);
    let l = lstar_of_luma(y);
    if (l <= 0.0) {
        return display;
    }
    let x = min(l, 100.0) / 10.0;
    let i = min(u32(x), 9u);
    let shift = min((clarity / 50.0) * (dehaze / 50.0), 1.0) * mix(CLDH6_S[i], CLDH6_S[i + 1u], x - f32(i));
    // A gain on the linear colour: hue and chromaticity stay (a CIELAB move
    // with a* and b* kept turned saturated blues and reds by up to 9° Oklab
    // hue on the artefact gate's LED patches).
    return encode_signed(rgb * (luma_of_lstar(max(l + shift, 0.0)) / y));
}

fn apply_dehaze_lower_v4(color: vec3<f32>, amount: f32, coords: vec2<i32>) -> vec3<f32> {
    let a = clamp(-amount * DEHAZE_SCALE, 0.0, 1.0);
    let safe = gamut_floor(color);
    let luma = max(get_luma(safe), 0.0001);
    let offset = dehaze4_offset(coords);
    let darker = offset < 0.0;
    let pull_law = select(DEHAZE2_PULL.xy, DEHAZE2_PULL.zw, darker);
    let reach_law = select(DEHAZE2_REACH.xy, DEHAZE2_REACH.zw, darker);
    let reach = max(reach_law.x + reach_law.y * a, DEHAZE2_REACH_MIN);
    let pull = exp2(-a * (pull_law.x + pull_law.y * a) * reach * tanh(offset / reach));
    let pulled = safe * pull;
    let pulled_luma = max(luma * pull, 0.0001);
    let p = pow(pulled_luma, 0.4545);
    let pc = min(p, 1.0);
    let air = dehaze3_air_level(a);
    let lift = a * (DEHAZE3_LIFT.x + DEHAZE3_LIFT.y * a);
    var d = lift * (air - pc);
    if (pc < air) {
        d *= mix(DEHAZE2_BLACK.x + DEHAZE2_BLACK.y * a, 1.0, smoothstep(0.0, DEHAZE2_BLACK_END, pc));
    }
    let veil_luma = pow(max(p + d, 0.0001), 2.2);
    let gain_share = DEHAZE2_GAIN_SHARE * pulled_luma / (pulled_luma + DEHAZE2_ADD_LUMA);
    let veiled = mix(pulled + vec3<f32>(veil_luma - pulled_luma), pulled * (veil_luma / pulled_luma), gain_share);
    let keep = 1.0 - a * (DEHAZE2_FADE.x + DEHAZE2_FADE.y * a);
    return gamut_floor(mix(vec3<f32>(get_luma(veiled)), veiled, keep));
}

// Noise level assumed when the photo's own was not measured.
const LUMA_NR_DEFAULT_NOISE: f32 = 0.004;
const COLOR_NR_STRIDE_MIN: f32 = 3.0;
const COLOR_NR_STRIDE_MAX: f32 = 8.0;
const COLOR_NR_RESPONSE: f32 = 16.0;
const COLOR_NR_JITTER: f32 = 0.0;
const COLOR_NR_SPATIAL_SIGMA: f32 = 2.0;
const COLOR_NR_LUMA_TOL: f32 = 0.10;
const COLOR_NR_CHROMA_TOL_MIN: f32 = 0.05;
const COLOR_NR_CHROMA_TOL_MAX: f32 = 0.16;
const COLOR_NR_GATE_NOISE: f32 = 0.008;
const COLOR_NR_OWN_TOL: f32 = 5.0;
const COLOR_NR_SELF_WEIGHT: f32 = 0.2;

// Noise of white noise (unit spread) in the two bands of the blur
// kernels (blur.wgsl: radius 2 and 4 px, sigma half the radius).
const LUMA_NR_BAND_NOISE_0: f32 = 0.873;
const LUMA_NR_BAND_NOISE_1: f32 = 0.192;
// Relative thresholds of the bands.
const LUMA_NR_BAND_WEIGHT_0: f32 = 1.4;
const LUMA_NR_BAND_WEIGHT_1: f32 = 0.7;
// Spacing of the finest band's 5 x 5 energy grid (the other band's 3 x 3
// grid is spaced 4 px).
const LUMA_NR_FINE_SPACING: i32 = 2;
// Share of each band's grain that stays everywhere.
const LUMA_NR_RESIDUAL: vec2<f32> = vec2<f32>(0.15, 0.25);
// How much the coarser band's signal share (squared) also keeps the finest
// band.
const LUMA_NR_CROSS_SCALE: f32 = 1.0;
// Threshold in noise levels at the default amount (15 %).
const LUMA_NR_DEFAULT_THRESHOLD: f32 = 2.2;
// Lightroom's refinements (noise_detail, 0–1), fitted to Camera Raw's
// response relative to its defaults (notes: reference/detail.md):
// - Detail scales the luminance threshold by 2^((0.5 − d)·range).
// - Contrast keeps this much more of the coarser band (more of the finest
//   raised the grain in flat areas far beyond Camera Raw's).
// - Colour Detail below 50 widens the colour tolerances by
//   2^((0.5 − d)·lower); above 50 it narrows them by 2^(−(d − 0.5)·raise)
//   and returns this share of the finest colour detail (pixel minus its
//   1 px blur) times ((d − 0.5)·2)^exponent: Camera Raw's Detail 100 keeps
//   the fine colour of the pixel, its smoothing of blotches stays.
// - Smoothness scales the colour stride by 2^((s − 0.5)·lower) below 50
//   and 2^((s − 0.5)·raise) above.
const LUMA_NR_DETAIL_RANGE: f32 = 0.5;
const LUMA_NR_CONTRAST_RESIDUAL: vec2<f32> = vec2<f32>(0.0, 0.5);
const COLOR_NR_DETAIL_LOWER: f32 = 2.5;
const COLOR_NR_DETAIL_RAISE: f32 = 0.5;
const COLOR_NR_DETAIL_RETURN: f32 = 1.5;
const COLOR_NR_DETAIL_SHARE: f32 = 0.5;
const COLOR_NR_SMOOTHNESS_LOWER: f32 = 2.1;
const COLOR_NR_SMOOTHNESS_RAISE: f32 = 0.8;

// The luminance noise at square-root luminance `y` relative to the photo's
// (color_noise.rs `profile_at` over `luma_profile`); 1 without a profile.
fn luma_noise_at(y: f32) -> f32 {
    let p = adjustments.global.luma_noise_profile;
    if (!LUMA_PROFILE || p[0].x <= 0.0) { return 1.0; }
    let t = clamp(y * 8.0 - 0.5, 0.0, 7.0);
    let i = min(i32(t), 6);
    let f = t - f32(i);
    let a = p[i / 4][i % 4];
    let b = p[(i + 1) / 4][(i + 1) % 4];
    return a + f * (b - a);
}

// The uniform share of each band that stays. With the photo's luminance
// noise profile (recipes of the multi-scale colour noise reduction) the low
// end of the slider keeps more even grain: removing nearly all of it in flat
// areas while texture and edges kept theirs left smooth patches next to
// grainy ones (notes: reference/luma-noise-reference.md); from 50 up the
// share is the earlier one.
const LUMA_NR_EVEN_RESIDUAL: vec2<f32> = vec2<f32>(0.30, 0.36);

fn luma_nr_residual(a: f32) -> vec2<f32> {
    if (!LUMA_PROFILE || adjustments.global.luma_noise_profile[0].x <= 0.0) { return LUMA_NR_RESIDUAL; }
    let t = clamp((0.5 - a) / 0.35, 0.0, 1.0);
    return mix(LUMA_NR_RESIDUAL, LUMA_NR_EVEN_RESIDUAL, t);
}

// The noise level the luminance noise reduction is set by: the photo's
// full-resolution level (`measured`), also in reduced renders (previews,
// thumbnails; `detail` = render pixels per photo pixel < 1). The export's
// filter, seen at the reduced size, removed what it removed at full
// resolution, and a reduced render must show the same. The level scaled by
// `detail` (white noise averaged over 1/detail² pixels), as before, left
// reduced views up to 2.9× the export's noise power per band at ISO
// 6400–12800: demosaiced noise is correlated (measured on reduced frames
// 0.5–0.86× the full level at 0.21–0.35 scale), and a reduced band holds
// coarser scene detail that the filter's local energy test keeps (notes:
// benchmark-results/tpx-thumb-parity-2026-11-12, TPX2). Exports are unchanged.
// The photo's noise level the luminance noise reduction is set by:
// luma_nr_noise where set (lumaNoiseVersion 3: the flattest blocks' level),
// else the measured noise_level, else the default.
fn luma_nr_measured() -> f32 {
    let g = adjustments.global;
    let level = select(LUMA_NR_DEFAULT_NOISE, g.noise_level, g.noise_level > 0.0);
    return select(level, g.luma_nr_noise, g.luma_nr_noise > 0.0);
}

fn luma_nr_sigma(measured: f32) -> f32 {
    return max(measured, 1e-4);
}

// The share of the coarse band (1 − 2 px blur) a reduced render keeps: from
// half size down that band holds photo frequencies below the coarsest the
// export's filter touches (its 1 − 2 px band at full resolution), so it stays
// as the export leaves it; between full and half size it fades towards that.
fn luma_nr_reduced_coarse_keep(keep: f32, detail: f32) -> f32 {
    return mix(keep, 1.0, clamp(-log2(max(detail, 1e-3)), 0.0, 1.0));
}

fn luma_nr_threshold(a: f32) -> f32 {
    return LUMA_NR_DEFAULT_THRESHOLD * sqrt(a / 0.15);
}

// Where the finest band is kept (edges, texture, the surroundings of
// bright objects) its grain stayed in full and the sharpening lifted it:
// at high ISO the dark side of a bright edge and busy areas showed dark and
// coloured speckles next to smooth flats. There the kept band comes from an
// edge-preserving average instead: 5 x 5 pixels weighted by distance and by
// their difference from a robust centre (median of the pixel and its four
// neighbours, so a single noisy pixel cannot keep itself), in square-root
// units of the centre's brightness, within LUMA_NR_EDGE_RANGE thresholds.
// Steps larger than that (edges, real texture) stay, and the pass fades out
// where the nearest pixels differ by more than noise (LUMA_NR_EDGE_FLAT);
// the uniform residual of the grain stays too. It fades in with the photo's measured noise
// (LUMA_NR_EDGE_NOISE): below it photos render as before.
const LUMA_NR_EDGE_RANGE: f32 = 0.9;
const LUMA_NR_EDGE_SPATIAL: f32 = 1.5;
const LUMA_NR_EDGE_NOISE: vec2<f32> = vec2<f32>(0.005, 0.008);
// Texture is kept: the pass fades out where the eight nearest pixels' mean
// range weight falls from y to x (pure noise ~0.7 at ISO 6400-12800,
// textured stone and foliage at base ISO ~0.3).
const LUMA_NR_EDGE_FLAT: vec2<f32> = vec2<f32>(0.3, 0.6);

fn median3(a: f32, b: f32, c: f32) -> f32 {
    return max(min(a, b), min(max(a, b), c));
}

/// Median of five values.
fn median5(a: f32, b: f32, c: f32, d: f32, e: f32) -> f32 {
    return median3(e, max(min(a, b), min(c, d)), min(max(a, b), max(c, d)));
}

/// Edge-preserving average of the input luminance around `coords_i`
/// (linear; x) and the mean range weight of the eight nearest pixels (y:
/// near 1 where they differ from the centre by noise only, low in texture
/// that stands out of it); `range` is in square-root units.
fn luma_nr_edge_smooth(coords_i: vec2<i32>, max_idx: vec2<i32>, is_raw: u32, range: f32, floor: f32) -> vec2<f32> {
    var l: array<f32, 25>;
    for (var dy: i32 = -2; dy <= 2; dy = dy + 1) {
        for (var dx: i32 = -2; dx <= 2; dx = dx + 1) {
            var c = load_input(clamp(coords_i + vec2<i32>(dx, dy), vec2<i32>(0), max_idx)).rgb;
            if (is_raw == 0u) {
                c = srgb_to_linear(c);
            }
            l[(dy + 2) * 5 + dx + 2] = get_luma(c);
        }
    }
    let guide = median5(l[7], l[11], l[13], l[17], l[12]);
    let unit = 2.0 * sqrt(max(guide, floor));
    let range_n = -0.5 / (range * range * unit * unit);
    let spatial_n = -0.5 / (LUMA_NR_EDGE_SPATIAL * LUMA_NR_EDGE_SPATIAL);
    var sum = 0.0;
    var weight = 0.0;
    var near = 0.0;
    for (var dy: i32 = -2; dy <= 2; dy = dy + 1) {
        for (var dx: i32 = -2; dx <= 2; dx = dx + 1) {
            let v = l[(dy + 2) * 5 + dx + 2];
            let d = v - guide;
            let similar = exp(d * d * range_n);
            let w = exp(f32(dx * dx + dy * dy) * spatial_n) * similar;
            sum += v * w;
            weight += w;
            if (max(abs(dx), abs(dy)) == 1) {
                near += similar;
            }
        }
    }
    return vec2<f32>(sum / max(weight, 1e-12), near / 8.0);
}

// Isolated luminance specks (`lumaNoiseVersion` 2; notes:
// reference/luma-noise-reference.md "Isolated luminance specks"). Single
// pixels darker or brighter than all their neighbours (noise and X-Trans
// demosaicing leave them; the finest band's residual and the sharpening
// lifted them into dark dots on saturated colours) are kept within their
// eight neighbours' range plus LUMA_SPECK_MARGIN of the pixel's noise, at
// the same chromaticity, and the sharpening leaves such an extreme alone
// (`nr_speck_sharpen`, fading in over the first half noise level beyond the
// range). A pixel further than LUMA_SPECK_FAR noise levels out of its
// neighbours' range is a point of the scene (a light, a star): it stays.
// Fades in with the luminance amount up to its default and with the
// photo's measured noise (LUMA_SPECK_NOISE); at or below its start (most
// base-ISO photos) the step is skipped and photos render exactly as
// version 1.
const LUMA_SPECK_MARGIN: f32 = 0.5;
const LUMA_SPECK_FAR: vec2<f32> = vec2<f32>(4.0, 6.0);
const LUMA_SPECK_NOISE: vec2<f32> = vec2<f32>(0.002, 0.004);

/// The luminance `l_c` of the pixel at `coords_i` kept within its eight
/// neighbours' range; `sig` is its single-pixel noise (linear). Sets
/// `nr_speck_sharpen`.
fn luma_speck(coords_i: vec2<i32>, max_idx: vec2<i32>, is_raw: u32, l_c: f32, sig: f32, luma_a: f32, measured: f32) -> f32 {
    var lo = 1e9;
    var hi = -1e9;
    for (var dy: i32 = -1; dy <= 1; dy = dy + 1) {
        for (var dx: i32 = -1; dx <= 1; dx = dx + 1) {
            if (dx == 0 && dy == 0) { continue; }
            var c = load_input(clamp(coords_i + vec2<i32>(dx, dy), vec2<i32>(0), max_idx)).rgb;
            if (is_raw == 0u) { c = srgb_to_linear(c); }
            let l = get_luma(c);
            lo = min(lo, l);
            hi = max(hi, l);
        }
    }
    let margin = LUMA_SPECK_MARGIN * sig;
    let bounded = clamp(l_c, lo - margin, hi + margin);
    let strength = clamp(luma_a / 0.15, 0.0, 1.0) * smoothstep(LUMA_SPECK_NOISE.x, LUMA_SPECK_NOISE.y, measured);
    // How far the pixel stands out of its neighbours' range, in noise levels.
    let e = max(l_c - hi, lo - l_c) / max(sig, 1e-9);
    let keep_far = 1.0 - smoothstep(LUMA_SPECK_FAR.x, LUMA_SPECK_FAR.y, e);
    nr_speck_sharpen = strength * smoothstep(0.0, 0.5, e) * keep_far;
    return mix(l_c, max(bounded, 0.0), strength * keep_far);
}

// --- Lone dots after the luminance noise reduction ---
// The filter leaves single pixels standing out of a calm surrounding: at
// ISO 6400 to 12800 a median of 80 bright dots per megapixel at the default
// amount against 4 in Camera Raw, 477 on an X-Trans frame (notes:
// benchmark-results/nrdot1-2026-12-12). They stand five to six noise levels
// out before the filter already, which leaves 80 % of them and 41 to 48 %
// of the noise around them. What tells such a dot from a point of the
// scene is not its height but its shape: the lens and the demosaicing
// spread a star, a specular light or a hair over the nearest pixels, a
// noise dot stands alone. Measured on the results, scene points stand out
// of the mean of their 5 x 5 border at most 1.4 times as far as their
// highest nearest pixel does (90th percentile; stars, clean frames'
// peaks), noise dots 2 to 3.7 times (median). Bounding every pixel that
// leaves its surroundings' range by less than a few noise levels, as the
// 3 x 3 step before the filter does, removed more dots but dimmed the
// scene's own peaks by 6 to 12 % and lost 7 % of the stars.
//
// So a pixel's result is pulled into the range of the 16 pixels of its
// 5 x 5 border, widened by LUMA_DOT_MARGIN of the noise left there, where
// it stands out of the border's mean more than LUMA_DOT_LONE times as far
// as the second highest (for a dark dot: lowest) of its eight nearest
// pixels: with one high neighbour it is still a dot, with two it is a line
// or a point of the scene. The border's results are estimated with this
// pixel's band keeps without its own share of the local energies (what the
// filter does around it), the nearest pixels' with its own keeps: a
// neighbour that shares the rise is kept as the pixel is (estimated with
// the keeps around it, four times as many peaks of the clean frames were
// taken for dots). Three bounds keep the scene's own points:
// - A lone pixel further than LUMA_DOT_FAR noise levels out of the range
//   is a light and stays; without that the clean frames' peaks lost 3 %.
//   The noise level is the photo's profile or, where higher, what the
//   pixel's surroundings hold (`luma_dot_noise`): on X-Trans frames at
//   ISO 6400 the profile lay so far below the pixels' noise that nearly
//   every dot passed as a light.
// - Where the filter keeps the surroundings' finest band as detail
//   (texture, edges, print), the pixel belongs to it and stays by that
//   share; without that a frame of embers at ISO 1600 lost 1.6 % of its
//   peaks.
// - The sharpening loses the same share at that pixel
//   (`nr_speck_sharpen`).
// Fades in with the amount up to its default, and out towards half-size
// renders, whose pixels average several of the photo's.
const LUMA_DOT_LONE: vec2<f32> = vec2<f32>(1.5, 2.5);
const LUMA_DOT_MARGIN: f32 = 1.0;
const LUMA_DOT_FAR: vec2<f32> = vec2<f32>(6.0, 8.0);
// White noise of unit spread left in the 2 px blur, below both bands.
const LUMA_NR_BASE_NOISE: f32 = 0.141;
// The quietest of the four quadrants reads white noise of unit spread as
// 0.742 on average (4e5 draws; notes: scripts/reference/nrdot1/quad_bias.py):
// its inverse.
const LUMA_DOT_QUIET: f32 = 1.35;

/// The noise (in brightness units) the surroundings of a pixel hold:
/// `quadrants` are the finest band's energy sums over the four 3 x 3
/// quadrants of the 5 x 5 grid (each holds the centre, `own`). The
/// quietest one decides, so an edge or a texture on one side does not
/// count as noise.
fn luma_dot_noise(quadrants: vec4<f32>, own: f32) -> f32 {
    let quiet = min(min(quadrants.x, quadrants.y), min(quadrants.z, quadrants.w)) - own;
    return LUMA_DOT_QUIET * sqrt(max(quiet, 0.0) / 8.0) / LUMA_NR_BAND_NOISE_0;
}

/// The band keeps without the pixel's own share of the local energies:
/// `e0` are the sums over the 25 and 9 grid samples, `own` the centre's.
fn luma_nr_keep_around(e0: vec2<f32>, own: vec2<f32>, noise2: vec2<f32>) -> vec2<f32> {
    let energy = max(e0 - own, vec2<f32>(0.0)) / vec2<f32>(24.0, 8.0);
    let signal = max(energy - noise2, vec2<f32>(0.0));
    let keep_own = signal / (signal + noise2 + vec2<f32>(1e-12));
    return vec2<f32>(max(keep_own.x, keep_own.y * keep_own.y * LUMA_NR_CROSS_SCALE), keep_own.y);
}

/// `out`, the pixel's luminance after noise reduction, without a lone dot;
/// `keep` are the band keeps around it, `own_keep` its own, `sig` its noise
/// before (linear). Raises `nr_speck_sharpen`.
fn luma_dot(coords_i: vec2<i32>, max_idx: vec2<i32>, is_raw: u32, out: f32, keep: vec2<f32>, own_keep: vec2<f32>, sig: f32, strength: f32) -> f32 {
    let tile_origin = vec2<i32>(i32(adjustments.tile_offset_x), i32(adjustments.tile_offset_y));
    let blur_max = vec2<i32>(textureDimensions(nr_blur_texture)) - vec2<i32>(1);
    var lo = 1e9;
    var hi = -1e9;
    var sum = 0.0;
    // The two highest and the two lowest of the eight nearest pixels.
    var top = vec2<f32>(-1e9);
    var bottom = vec2<f32>(1e9);
    for (var dy: i32 = -2; dy <= 2; dy = dy + 1) {
        for (var dx: i32 = -2; dx <= 2; dx = dx + 1) {
            if (dx == 0 && dy == 0) { continue; }
            let p = coords_i + vec2<i32>(dx, dy);
            let q = vec2<u32>(clamp(p - tile_origin, vec2<i32>(0), blur_max));
            var v = load_input(clamp(p, vec2<i32>(0), max_idx)).rgb;
            var g1 = textureLoad(nr_blur_texture, q, 0).rgb;
            var g2 = textureLoad(tonal_blur_texture, q, 0).rgb;
            if (is_raw == 0u) {
                v = srgb_to_linear(v);
                g1 = srgb_to_linear(g1);
                g2 = srgb_to_linear(g2);
            }
            let l1 = get_luma(g1);
            let l2 = get_luma(g2);
            let bands = vec2<f32>(get_luma(v) - l1, l1 - l2);
            if (max(abs(dx), abs(dy)) == 2) {
                let est = l2 + dot(bands, keep);
                lo = min(lo, est);
                hi = max(hi, est);
                sum += est;
            } else {
                let est = l2 + dot(bands, own_keep);
                if (est > top.x) { top = vec2<f32>(est, top.x); } else if (est > top.y) { top.y = est; }
                if (est < bottom.x) { bottom = vec2<f32>(est, bottom.x); } else if (est < bottom.y) { bottom.y = est; }
            }
        }
    }
    // The extra coarse contrast lifts isolated peaks even before sharpening.
    // Tighten the noise allowance in proportion to that extra share, relative
    // to the standard coarse residual. At zero contrast the ratio is one.
    let extra = adjustments.global.noise_detail.y * LUMA_NR_CONTRAST_RESIDUAL.y;
    let allowance = LUMA_NR_RESIDUAL.y / (LUMA_NR_RESIDUAL.y + extra);
    let margin = allowance * LUMA_DOT_MARGIN * sig * sqrt(keep.x * keep.x * LUMA_NR_BAND_NOISE_0 * LUMA_NR_BAND_NOISE_0
        + keep.y * keep.y * LUMA_NR_BAND_NOISE_1 * LUMA_NR_BAND_NOISE_1
        + LUMA_NR_BASE_NOISE * LUMA_NR_BASE_NOISE);
    let beyond = max(out - hi, lo - out);
    if (beyond <= margin) { return out; }
    let base = sum / 16.0;
    // How far the pixel and the second of its nearest stand out of the
    // border's mean, on the pixel's side.
    let bright = out > hi;
    let rise = select(base - out, out - base, bright);
    let second = select(base - bottom.y, top.y - base, bright);
    let lone = smoothstep(LUMA_DOT_LONE.x, LUMA_DOT_LONE.y, rise / max(second, 1e-9 * rise));
    let keep_far = 1.0 - smoothstep(LUMA_DOT_FAR.x, LUMA_DOT_FAR.y, beyond / max(sig, 1e-9));
    let share = strength * lone * keep_far;
    nr_speck_sharpen = max(nr_speck_sharpen, share * smoothstep(0.0, 1.0, beyond / margin - 1.0));
    return mix(out, clamp(out, lo - margin, hi + margin), share);
}

/// What the lone-dot step adds to the pixel's luminance after noise
/// reduction (nothing, or a step towards its surroundings). `own_out` is
/// the pixel's result as its neighbours' are estimated, from the input's
/// luminance (the centre passed to the filter is taken within the gamut,
/// which differs for colours beyond it); `keep` its band keeps, `own` its
/// two bands in brightness units of `unit`, `e0` and `e_quadrants` the
/// energy sums, `noise` the profile's noise there.
fn luma_dot_shift(
    coords_i: vec2<i32>, max_idx: vec2<i32>, is_raw: u32, own_out: f32, keep: vec2<f32>, own: vec2<f32>,
    e0: vec2<f32>, e_quadrants: vec4<f32>, noise2: vec2<f32>, residual: vec2<f32>, noise: f32, unit: f32,
    detail: f32, strength: f32
) -> f32 {
    var around_edges = luma_nr_keep_around(e0, own * own, noise2);
    if (!LEGACY_DETAIL_SCALE && detail < 1.0) {
        around_edges.y = luma_nr_reduced_coarse_keep(around_edges.y, detail);
    }
    let around = residual + (vec2<f32>(1.0) - residual) * around_edges;
    let sig = max(noise, luma_dot_noise(e_quadrants, own.x * own.x)) * unit;
    let calm = 1.0 - around_edges.x;
    return luma_dot(coords_i, max_idx, is_raw, own_out, around, keep, sig, strength * calm) - own_out;
}

// --- Multi-scale colour noise reduction (rawtonic_engine::color_noise) ---
// The coarse levels of the chroma pyramid are thresholded on the CPU by the
// colour noise measured in the source; here the finest level is, per pixel:
// chroma = expand(rebuilt level 1) + gain · (chroma − expand(level 1)).

// Level 1 (xy) and its reconstruction (zw) expanded to full-resolution
// position `p`: 1/8, 3/4, 1/8 around even positions, 1/2, 1/2 at odd ones
// (color_noise.rs `expand_at`).
fn ms_expand(p: vec2<i32>) -> vec4<f32> {
    // Photo coordinates; the texture may hold a window of level 1.
    let n = vec2<i32>(adjustments.global.color_noise_window.zw) - vec2<i32>(1);
    let origin = vec2<i32>(adjustments.global.color_noise_window.xy);
    let last = vec2<i32>(textureDimensions(chroma_pyramid_texture)) - vec2<i32>(1);
    let k = p / 2;
    var xs = vec3<i32>(k.x - 1, k.x, k.x + 1);
    var wx = vec3<f32>(0.125, 0.75, 0.125);
    if (p.x % 2 == 1) {
        xs = vec3<i32>(k.x, k.x + 1, k.x + 1);
        wx = vec3<f32>(0.5, 0.5, 0.0);
    }
    var ys = vec3<i32>(k.y - 1, k.y, k.y + 1);
    var wy = vec3<f32>(0.125, 0.75, 0.125);
    if (p.y % 2 == 1) {
        ys = vec3<i32>(k.y, k.y + 1, k.y + 1);
        wy = vec3<f32>(0.5, 0.5, 0.0);
    }
    xs = clamp(xs, vec3<i32>(0), vec3<i32>(n.x));
    ys = clamp(ys, vec3<i32>(0), vec3<i32>(n.y));
    var out = vec4<f32>(0.0);
    for (var j: i32 = 0; j < 3; j = j + 1) {
        if (wy[j] == 0.0) { continue; }
        var row = vec4<f32>(0.0);
        for (var i: i32 = 0; i < 3; i = i + 1) {
            if (wx[i] == 0.0) { continue; }
            let q = clamp(vec2<i32>(xs[i], ys[j]) - origin, vec2<i32>(0), last);
            row += wx[i] * textureLoad(chroma_pyramid_texture, q, 0);
        }
        out += wy[j] * row;
    }
    return out;
}

// The plain expansion of the last ms_expand_aware call (version 10's range,
// `Tuning::range_plain`).
var<private> ms_plain: vec4<f32> = vec4<f32>(0.0);

// Mirror color_noise.rs::noise_transition. Blend over ±5% to keep
// small rounding differences from switching the entire correction.
fn ms_transition(value: f32, limit: f32) -> f32 {
    if (limit <= 0.0) { return select(0.0, 1.0, value > limit); }
    return smoothstep(0.95 * limit, 1.05 * limit, value);
}

// ms_expand with level 1 (xy) plain and its reconstruction (zw) aware: each
// level-1 sample's weight also scaled by exp(-d^2 / aware2), d the distance
// of its rebuilt chroma from `guide` (the pixel's chroma), so the
// reconstruction keeps to the pixel's side of a colour edge (color_noise.rs
// `expand_aware`). With `both_aware` (version 6) level 1 takes the same
// weights.
fn ms_expand_aware(p: vec2<i32>, guide: vec2<f32>, aware2: f32, both_aware: bool) -> vec4<f32> {
    let n = vec2<i32>(adjustments.global.color_noise_window.zw) - vec2<i32>(1);
    let origin = vec2<i32>(adjustments.global.color_noise_window.xy);
    let last = vec2<i32>(textureDimensions(chroma_pyramid_texture)) - vec2<i32>(1);
    let k = p / 2;
    var xs = vec3<i32>(k.x - 1, k.x, k.x + 1);
    var wx = vec3<f32>(0.125, 0.75, 0.125);
    if (p.x % 2 == 1) {
        xs = vec3<i32>(k.x, k.x + 1, k.x + 1);
        wx = vec3<f32>(0.5, 0.5, 0.0);
    }
    var ys = vec3<i32>(k.y - 1, k.y, k.y + 1);
    var wy = vec3<f32>(0.125, 0.75, 0.125);
    if (p.y % 2 == 1) {
        ys = vec3<i32>(k.y, k.y + 1, k.y + 1);
        wy = vec3<f32>(0.5, 0.5, 0.0);
    }
    xs = clamp(xs, vec3<i32>(0), vec3<i32>(n.x));
    ys = clamp(ys, vec3<i32>(0), vec3<i32>(n.y));
    let inv2 = 1.0 / aware2;
    // Distances relative to the nearest sample's, so the weights cannot all
    // vanish.
    var nearest = 3.0e38;
    var farthest = 0.0;
    // The plain expansion (ms_expand) from the same samples.
    var plain = vec4<f32>(0.0);
    for (var j: i32 = 0; j < 3; j = j + 1) {
        for (var i: i32 = 0; i < 3; i = i + 1) {
            let ws = wx[i] * wy[j];
            if (ws == 0.0) { continue; }
            let t = textureLoad(chroma_pyramid_texture, clamp(vec2<i32>(xs[i], ys[j]) - origin, vec2<i32>(0), last), 0);
            plain += ws * t;
            let d = t.zw - guide;
            let dd = dot(d, d);
            nearest = min(nearest, dd);
            farthest = max(farthest, dd);
        }
    }
    ms_plain = plain;
    // A pixel far from every sample is taken for noise (color_noise.rs
    // `Tuning::aware_far`); where the weights would be within 0.1 % of each
    // other (`AWARE_FLAT`) the plain expansion is the same.
    let fade = ms_transition(nearest * inv2, adjustments.global.color_noise_aware_far);
    if (fade >= 1.0 || (farthest - nearest) * inv2 < 1e-3) { return plain; }
    var out = vec4<f32>(0.0);
    var sw = 0.0;
    for (var j: i32 = 0; j < 3; j = j + 1) {
        for (var i: i32 = 0; i < 3; i = i + 1) {
            let ws = wx[i] * wy[j];
            if (ws == 0.0) { continue; }
            let t = textureLoad(chroma_pyramid_texture, clamp(vec2<i32>(xs[i], ys[j]) - origin, vec2<i32>(0), last), 0);
            let d = t.zw - guide;
            let w = ws * exp(-(dot(d, d) - nearest) * inv2);
            out += w * t;
            sw += w;
        }
    }
    let blended = mix(out / sw, plain, fade);
    if (both_aware) {
        return blended;
    }
    // Level 1 (xy) plainly, its reconstruction (zw) aware.
    return vec4<f32>(plain.xy, blended.zw);
}

// The squared chroma gradient of the rebuilt level 1 (zw; central
// differences, clamped) at its sample nearest to full-resolution position
// `p` (color_noise.rs `level1_gradient2`).
fn ms_level1_gradient2(p: vec2<i32>) -> f32 {
    let n = vec2<i32>(adjustments.global.color_noise_window.zw) - vec2<i32>(1);
    let origin = vec2<i32>(adjustments.global.color_noise_window.xy);
    let last = vec2<i32>(textureDimensions(chroma_pyramid_texture)) - vec2<i32>(1);
    let k = min(p / 2, n);
    let xs = clamp(vec2<i32>(k.x - 1, k.x + 1), vec2<i32>(0), vec2<i32>(n.x));
    let ys = clamp(vec2<i32>(k.y - 1, k.y + 1), vec2<i32>(0), vec2<i32>(n.y));
    let l4 = textureLoad(chroma_pyramid_texture, clamp(vec2<i32>(xs.x, k.y) - origin, vec2<i32>(0), last), 0);
    let r4 = textureLoad(chroma_pyramid_texture, clamp(vec2<i32>(xs.y, k.y) - origin, vec2<i32>(0), last), 0);
    let u4 = textureLoad(chroma_pyramid_texture, clamp(vec2<i32>(k.x, ys.x) - origin, vec2<i32>(0), last), 0);
    let d4 = textureLoad(chroma_pyramid_texture, clamp(vec2<i32>(k.x, ys.y) - origin, vec2<i32>(0), last), 0);
    let gx = 0.5 * (r4.zw - l4.zw);
    let gy = 0.5 * (d4.zw - u4.zw);
    return dot(gx, gx) + dot(gy, gy);
}

// Share of detail kept: x^s / (1 + x^s), x = size² / threshold².
fn ms_gain(size2: f32, threshold2: f32, steepness: f32) -> f32 {
    if (threshold2 <= 0.0) { return 1.0; }
    if (size2 <= 0.0) { return 0.0; }
    return 1.0 / (1.0 + pow(threshold2 / size2, steepness));
}

// Median of nine values per component (color_noise.rs `median9`: the same
// 19 exchanges, so CPU and GPU agree exactly).
fn ms_median9(q0: vec2<f32>, q1: vec2<f32>, q2: vec2<f32>, q3: vec2<f32>, q4: vec2<f32>,
              q5: vec2<f32>, q6: vec2<f32>, q7: vec2<f32>, q8: vec2<f32>) -> vec2<f32> {
    var p0 = q0; var p1 = q1; var p2 = q2; var p3 = q3; var p4 = q4;
    var p5 = q5; var p6 = q6; var p7 = q7; var p8 = q8;
    var t: vec2<f32>;
    t = min(p1, p2); p2 = max(p1, p2); p1 = t;
    t = min(p4, p5); p5 = max(p4, p5); p4 = t;
    t = min(p7, p8); p8 = max(p7, p8); p7 = t;
    t = min(p0, p1); p1 = max(p0, p1); p0 = t;
    t = min(p3, p4); p4 = max(p3, p4); p3 = t;
    t = min(p6, p7); p7 = max(p6, p7); p6 = t;
    t = min(p1, p2); p2 = max(p1, p2); p1 = t;
    t = min(p4, p5); p5 = max(p4, p5); p4 = t;
    t = min(p7, p8); p8 = max(p7, p8); p7 = t;
    t = min(p0, p3); p3 = max(p0, p3); p0 = t;
    t = min(p5, p8); p8 = max(p5, p8); p5 = t;
    t = min(p4, p7); p7 = max(p4, p7); p4 = t;
    t = min(p3, p6); p6 = max(p3, p6); p3 = t;
    t = min(p1, p4); p4 = max(p1, p4); p1 = t;
    t = min(p2, p5); p5 = max(p2, p5); p2 = t;
    t = min(p4, p7); p7 = max(p4, p7); p4 = t;
    t = min(p4, p2); p2 = max(p4, p2); p4 = t;
    t = min(p6, p4); p4 = max(p6, p4); p6 = t;
    t = min(p4, p2); p2 = max(p4, p2); p4 = t;
    return p4;
}

// The square-root chroma of the input at photo pixel `p` (clamped).
fn ms_input_chroma(p: vec2<i32>, max_idx: vec2<i32>, is_raw: u32) -> vec2<f32> {
    var q = load_input(clamp(p, vec2<i32>(0), max_idx)).rgb;
    if (is_raw == 0u) { q = srgb_to_linear(q); }
    let e = nr_encode(q);
    return vec2<f32>(e.r - e.g, e.b - e.g);
}

// The guide of the finest aware expansion (color_noise.rs `guide_of`) for
// mode 1 (mean), 2 (median) or 3 (switch) around the pixel of chroma `c0`.
fn ms_guide(coords_i: vec2<i32>, c0: vec2<f32>, mode: f32, is_raw: u32) -> vec2<f32> {
    let max_idx = vec2<i32>(input_dims()) - vec2<i32>(1);
    let n0 = ms_input_chroma(coords_i + vec2<i32>(-1, -1), max_idx, is_raw);
    let n1 = ms_input_chroma(coords_i + vec2<i32>(0, -1), max_idx, is_raw);
    let n2 = ms_input_chroma(coords_i + vec2<i32>(1, -1), max_idx, is_raw);
    let n3 = ms_input_chroma(coords_i + vec2<i32>(-1, 0), max_idx, is_raw);
    let n5 = ms_input_chroma(coords_i + vec2<i32>(1, 0), max_idx, is_raw);
    let n6 = ms_input_chroma(coords_i + vec2<i32>(-1, 1), max_idx, is_raw);
    let n7 = ms_input_chroma(coords_i + vec2<i32>(0, 1), max_idx, is_raw);
    let n8 = ms_input_chroma(coords_i + vec2<i32>(1, 1), max_idx, is_raw);
    if (mode < 1.5) {
        return (n0 + 2.0 * n1 + n2 + 2.0 * n3 + 4.0 * c0 + 2.0 * n5 + n6 + 2.0 * n7 + n8) / 16.0;
    }
    let median = ms_median9(n0, n1, n2, n3, c0, n5, n6, n7, n8);
    if (mode < 2.5) {
        return median;
    }
    let d = c0 - median;
    let limit = adjustments.global.color_noise_guide_k2 * adjustments.global.color_noise_aware2;
    return mix(c0, median, ms_transition(dot(d, d), limit));
}

// Version 9's range (color_noise.rs `rebuilt_range`): per component the
// lowest (xy) and highest (zw) plain expansion of the rebuilt level 1 at the
// 3 x 3 pixels around photo pixel `p` (clamped to the photo).
fn ms_rebuilt_range(p: vec2<i32>) -> vec4<f32> {
    let max_idx = vec2<i32>(input_dims()) - vec2<i32>(1);
    var lo = vec2<f32>(3.0e38);
    var hi = vec2<f32>(-3.0e38);
    for (var dy: i32 = -1; dy <= 1; dy = dy + 1) {
        for (var dx: i32 = -1; dx <= 1; dx = dx + 1) {
            let e = ms_expand(clamp(p + vec2<i32>(dx, dy), vec2<i32>(0), max_idx)).zw;
            lo = min(lo, e);
            hi = max(hi, e);
        }
    }
    return vec4<f32>(lo, hi);
}

// Version 7's detail chroma (color_noise.rs `speck_plane`): the 3 x 3
// median chroma when the pixel's chroma `c0` lies more than `limit` from it
// while its square-root luminance `lp0` lies within `luma_limit` (one noise
// σ, `SPECK_LUMA`) of the luminance median, faded out over ± σ/2 around it
// (an isolated off-colour pixel, not a coloured point brighter or darker than
// its surroundings), else `c0`.
fn ms_speck_chroma(coords_i: vec2<i32>, c0: vec2<f32>, lp0: f32, limit: f32, luma_limit: f32, strength: f32, is_raw: u32) -> vec2<f32> {
    let max_idx = vec2<i32>(input_dims()) - vec2<i32>(1);
    var c: array<vec2<f32>, 9>;
    var l: array<vec2<f32>, 9>;
    var i = 0;
    for (var dy: i32 = -1; dy <= 1; dy = dy + 1) {
        for (var dx: i32 = -1; dx <= 1; dx = dx + 1) {
            var q = load_input(clamp(coords_i + vec2<i32>(dx, dy), vec2<i32>(0), max_idx)).rgb;
            if (is_raw == 0u) { q = srgb_to_linear(q); }
            let e = nr_encode(q);
            c[i] = vec2<f32>(e.r - e.g, e.b - e.g);
            l[i] = vec2<f32>(get_luma(e));
            i = i + 1;
        }
    }
    c[4] = c0;
    l[4] = vec2<f32>(lp0);
    let mc = ms_median9(c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7], c[8]);
    let ml = ms_median9(l[0], l[1], l[2], l[3], l[4], l[5], l[6], l[7], l[8]);
    let dc = length(c0 - mc);
    let swap = strength * clamp(1.5 - abs(lp0 - ml.x) / luma_limit, 0.0, 1.0);
    if (swap > 0.0) {
        return mix(c0, mc, swap * ms_transition(dc, limit));
    }
    return c0;
}

// The square-root-encoded luminance b whose colour b + d (d: chroma with
// zero encoded luminance) decodes to linear luminance `luma` (colour noise
// version 12). The decoded luminance rises monotonically with b and is
// quadratic between the channels' zero crossings b = -d_i: find the piece
// holding `luma`, then its root. Exact for colours beyond sRGB, whose
// channels go negative.
fn nr_base_for_luma(d: vec3<f32>, luma: f32) -> f32 {
    let t = -d;
    var lo = -3.0e38;
    for (var i: i32 = 0; i < 3; i = i + 1) {
        if (get_luma(nr_decode(vec3<f32>(t[i]) + d)) <= luma) {
            lo = max(lo, t[i]);
        }
    }
    let s = select(vec3<f32>(-1.0), vec3<f32>(1.0), t <= vec3<f32>(lo));
    // On that piece the luminance is a b^2 + 2 bq b + c + luma (|a| >= 0.42
    // for any signs); the root with a b + bq >= 0 (rising), in the form
    // without cancellation.
    let w = LUMA_COEFF * s;
    let a = w.r + w.g + w.b;
    let bq = dot(w, d);
    let c = dot(w, d * d) - luma;
    let root = sqrt(max(bq * bq - a * c, 0.0));
    if (bq < 0.0) {
        return (root - bq) / a;
    }
    if (bq + root > 0.0) {
        return -c / (bq + root);
    }
    return -bq / a;
}

fn apply_color_noise_multiscale(
    center_linear: vec3<f32>,
    coords_i: vec2<i32>,
    new_luma: f32,
    luma_a: f32,
    color_a: f32,
    is_raw: u32
) -> vec3<f32> {
    let p = nr_encode(center_linear);
    let lp = get_luma(p);
    let c0 = vec2<f32>(p.r - p.g, p.b - p.g);
    // Versions 2-5 expand only the reconstruction aware: the detail stays
    // the pixel against the plain expansion of level 1, which overshoots
    // next to colour edges; version 6 expands level 1 alike.
    let aware2 = adjustments.global.color_noise_aware2;
    // Version 5 decides the side by a guide from the 3 x 3 chroma
    // (color_noise.rs `Tuning::guide`).
    let guide_code = u32(round(adjustments.global.color_noise_guide));
    let edge2 = adjustments.global.color_noise.w;
    // Version 7 (code bit 64): an isolated off-colour pixel's detail is its
    // 3 x 3 median chroma, K = ((code >> 7) & 15) / 4 noise
    // (color_noise.rs `Tuning::speck_swap`).
    var cd = c0;
    let speck = adjustments.global.color_noise_speck;
    if ((guide_code & 64u) != 0u && aware2 > 0.0 && speck > 0.0) {
        let sigma = sqrt(aware2);
        // Version 8 (code bit 2048): the luminance gate reads the pixel's
        // luminance after the luminance noise reduction, in the same
        // encoding (color_noise.rs `Tuning::speck_luma_after_nr`): a pixel
        // off only by noise the luminance noise reduction removes is a
        // speck, a point it keeps standing out keeps its colour.
        // `new_luma` starts from the input's luminance in the working gamut
        // (`gamut_floor`, as in the caller), so a pixel the luminance noise
        // reduction leaves alone keeps exactly its own gate.
        var lp_gate = lp;
        if ((guide_code & 2048u) != 0u && luma_a > 0.001) {
            let l_in = get_luma(gamut_floor(center_linear));
            if (l_in > 1e-10) {
                lp_gate = lp * sqrt(max(new_luma, 0.0) / l_in);
            }
        }
        cd = ms_speck_chroma(coords_i, c0, lp_gate, f32((guide_code >> 7u) & 15u) * 0.25 * sigma, sigma, speck, is_raw);
    }
    var guide = c0;
    var center_e: vec4<f32>;
    if (aware2 > 0.0) {
        if ((guide_code & 3u) != 0u) {
            guide = ms_guide(coords_i, c0, f32(guide_code & 3u), is_raw);
            if ((guide_code & 8u) != 0u && edge2 > 0.0) {
                // On confident colour edges the pixel's own chroma.
                let k = ms_gain(ms_level1_gradient2(coords_i), edge2, adjustments.global.color_noise.z);
                guide = guide * (1.0 - k) + c0 * k;
            }
        }
        center_e = ms_expand_aware(coords_i, guide, aware2, (guide_code & 32u) != 0u);
    } else {
        center_e = ms_expand(coords_i);
    }
    // The detail's size is its local energy (3 x 3, weights 1-2-1, computed
    // once per source): single noisy pixels go, the tails of colour edges
    // stay.
    let energy = textureLoad(chroma_energy_texture, coords_i - vec2<i32>(adjustments.source_window.xy), 0).r;
    let t0 = adjustments.global.color_noise.y;
    var g0 = ms_gain(energy, t0 * t0, adjustments.global.color_noise.z);
    // Next to colour edges that survived the coarse levels the finest
    // detail stays.
    var ab: vec2<f32>;
    if ((guide_code & 16u) != 0u && aware2 > 0.0) {
        // The detail is the guide's (with the switch: isolated off-colour
        // pixels take their neighbourhood's median).
        if (edge2 > 0.0) {
            g0 = max(g0, ms_gain(ms_level1_gradient2(coords_i), edge2, adjustments.global.color_noise.z));
        }
        ab = center_e.zw + g0 * (guide - center_e.xy);
    } else if ((guide_code & 4u) != 0u && aware2 > 0.0) {
        // The detail kept only by the edge guard is the guide's.
        var edge = 0.0;
        if (edge2 > 0.0) {
            edge = max(ms_gain(ms_level1_gradient2(coords_i), edge2, adjustments.global.color_noise.z) - g0, 0.0);
        }
        ab = center_e.zw + g0 * (c0 - center_e.xy) + edge * (guide - center_e.xy);
    } else {
        if (edge2 > 0.0) {
            g0 = max(g0, ms_gain(ms_level1_gradient2(coords_i), edge2, adjustments.global.color_noise.z));
        }
        ab = center_e.zw + g0 * (cd - center_e.xy);
    }
    // Version 9 (code bits 12-15): the filtered chroma stays within the
    // range of the neighbourhood's plain reconstruction and the pixel's own,
    // widened by T = ((code >> 12) & 15) / 4 noise σ (color_noise.rs
    // `Tuning::range_clamp`, `keep_in_range`), fading with the filter like
    // the speck swap and for chroma 4-8 σ beyond the range
    // (`RANGE_CLAMP_FAR`: a coloured point that far keeps its colour).
    // Version 10 (code bit 65536, `Tuning::range_plain`): the pixel's own
    // plain reconstruction instead (one of the 3 x 3 already).
    // Chroma within the margin of the pixel's own reconstruction lies in the
    // widened range already: unchanged, without reading the range.
    let range_steps = (guide_code >> 12u) & 15u;
    let sigma = sqrt(max(aware2, 0.0));
    let margin = vec2<f32>(f32(range_steps) * 0.25 * sigma);
    var own = center_e.zw;
    if ((guide_code & 65536u) != 0u && aware2 > 0.0) {
        own = ms_plain.zw;
    }
    let off = abs(ab - own);
    if (range_steps != 0u && aware2 > 0.0 && speck > 0.0 && max(off.x, off.y) > margin.x) {
        let span = ms_rebuilt_range(coords_i);
        let lo = min(span.xy, own);
        let hi = max(span.zw, own);
        let beyond = max(max(lo - ab, ab - hi), vec2<f32>(0.0));
        let share = speck * (1.0 - smoothstep(4.0, 8.0, max(beyond.x, beyond.y) / sigma));
        ab = mix(ab, clamp(ab, lo - margin, hi + margin), share);
    }
    // A layer with less colour noise reduction than the photo's returns
    // part of the pixel's own colour.
    let global_a = clamp(adjustments.global.color_noise_reduction, 0.0, 1.0);
    ab = mix(c0, ab, clamp(color_a / max(global_a, 1e-6), 0.0, 1.0));
    // Built on the (noise-reduced) luminance of the result, as the
    // cross-bilateral filter does.
    var base_pl = lp;
    if (luma_a > 0.001) {
        let tile_origin = vec2<i32>(i32(adjustments.tile_offset_x), i32(adjustments.tile_offset_y));
        let blur_max = vec2<i32>(textureDimensions(sharpness_blur_texture)) - vec2<i32>(1);
        var guide_rgb = textureLoad(sharpness_blur_texture, vec2<u32>(clamp(coords_i - tile_origin, vec2<i32>(0), blur_max)), 0).rgb;
        if (is_raw == 0u) { guide_rgb = srgb_to_linear(guide_rgb); }
        let guide_pl = get_luma(nr_encode(guide_rgb));
        let guide_ratio = clamp(guide_pl / sqrt(max(get_luma(max(guide_rgb, vec3<f32>(0.0))), 1e-10)), 0.3, 1.0);
        base_pl = sqrt(max(new_luma, 0.0)) * guide_ratio;
    }
    // Chroma with zero luminance from the two differences.
    let pg = -(LUMA_COEFF.r * ab.x + LUMA_COEFF.b * ab.y);
    var rgb_new = nr_decode(vec3<f32>(base_pl + pg + ab.x, base_pl + pg, base_pl + pg + ab.y));
    // Keep the linear luminance exactly.
    let l_new = get_luma(rgb_new);
    if (l_new > 1e-6) {
        rgb_new *= new_luma / l_new;
    }
    // Version 12 (code bit 131072, color_noise.rs `Tuning::exact_luma_base`):
    // built on the (noise-reduced) luminance exactly, in place of the above
    // (left as it was, after it, so older versions compile as they did).
    if (COLOR_NR_V12 && (guide_code & 131072u) != 0u) {
        let chroma = vec3<f32>(ab.x, 0.0, ab.y) - vec3<f32>(LUMA_COEFF.r * ab.x + LUMA_COEFF.b * ab.y);
        return nr_decode(vec3<f32>(nr_base_for_luma(chroma, new_luma)) + chroma);
    }
    return rgb_new;
}

fn apply_noise_reduction_default(
    center_linear: vec3<f32>,
    coords_i: vec2<i32>,
    luma_amount: f32,
    color_amount: f32,
    scale: f32,
    is_raw: u32
) -> vec3<f32> {
    let luma_a  = clamp(luma_amount,  0.0, 1.0);
    let color_a = clamp(color_amount, 0.0, 1.0);
    if (luma_a < 0.001 && color_a < 0.001) {
        return center_linear;
    }

    let dims = vec2<i32>(input_dims());
    let max_idx = dims - vec2<i32>(1);
    let center_safe   = gamut_floor(center_linear);
    let center_luma   = get_luma(center_safe);
    let center_chroma = center_linear - vec3<f32>(center_luma);

    let res_factor = clamp(sqrt(scale), 0.5, 2.0);

    var new_luma   = center_luma;
    var new_chroma = center_chroma;

    // --- LUMA NOISE REDUCTION ---
    // A local Wiener filter on two bands of the luminance: input minus its
    // 1 px blur, and 1 px minus 2 px blur. Shot noise grows with the square
    // root of the brightness, so the bands are measured in units of
    // 2 sqrt(local brightness), the square-root encoding linearised around
    // the smooth 2 px level (encoding single noisy pixels turned those near
    // black into dark specks). Each band keeps the share of its local energy
    // (5 x 5 grid spaced 2 px, 3 x 3 spaced 4 px) that exceeds the noise expected in it
    // from the photo's measured noise level (noise_level.rs, scaled to the
    // preview size), plus a uniform residual: texture and edges stay where
    // they stand out of the noise, flat areas lose most of their grain.
    // Denser grids decided too locally and left smooth patches next to
    // grainy ones. A third band (2 - 4 px) added 0.45 s of blurring to a
    // 100 MP export for little gain. Measured against Capture One's and
    // Camera Raw's defaults: notes: benchmark-results/noise-reduction-2026-10-07.json.
    if (luma_a > 0.001) {
        let detail = select(1.0, adjustments.global.detail_scale, adjustments.global.detail_scale > 0.0);
        let measured = luma_nr_measured();
        let sigma_n = select(luma_nr_sigma(measured), max(measured * clamp(detail, 0.05, 1.0), 1e-4), LEGACY_DETAIL_SCALE);
        let k = luma_nr_threshold(luma_a) * sigma_n;
        let noise = vec2<f32>(
            k * LUMA_NR_BAND_NOISE_0 * LUMA_NR_BAND_WEIGHT_0,
            k * LUMA_NR_BAND_NOISE_1 * LUMA_NR_BAND_WEIGHT_1,
        );
        // Below this level read noise, not shot noise, dominates.
        let floor = 4.0 * sigma_n * sigma_n;
        let tile_origin = vec2<i32>(i32(adjustments.tile_offset_x), i32(adjustments.tile_offset_y));
        let blur_max = vec2<i32>(textureDimensions(nr_blur_texture)) - vec2<i32>(1);
        let qc = vec2<u32>(clamp(coords_i - tile_origin, vec2<i32>(0), blur_max));
        var v_c = load_input(clamp(coords_i, vec2<i32>(0), max_idx)).rgb;
        var g1_c = textureLoad(nr_blur_texture, qc, 0).rgb;
        var g2_c = textureLoad(tonal_blur_texture, qc, 0).rgb;
        if (is_raw == 0u) {
            v_c = srgb_to_linear(v_c);
            g1_c = srgb_to_linear(g1_c);
            g2_c = srgb_to_linear(g2_c);
        }
        let l1_c = get_luma(g1_c);
        let l2_c = get_luma(g2_c);
        // The photo's luminance noise at this brightness (shadows carry
        // read noise beyond the shot-noise model the units assume).
        let prof = luma_noise_at(get_luma(nr_encode(g2_c)));
        var speck_shift = 0.0;
        if (adjustments.global.luma_speck > 0.0 && measured > LUMA_SPECK_NOISE.x) {
            let l_old = get_luma(v_c);
            let l_new = luma_speck(coords_i, max_idx, is_raw, l_old, sigma_n * prof * 2.0 * sqrt(max(l2_c, floor)), luma_a, measured);
            if (l_old > 1e-10) { v_c = v_c * (l_new / l_old); }
            speck_shift = l_new - l_old;
        }
        let c_bands = vec2<f32>(get_luma(v_c) - l1_c, l1_c - l2_c);
        // One brightness unit for the whole neighbourhood.
        let unit = 2.0 * sqrt(max(l2_c, floor));
        var e0 = vec2<f32>(0.0);
        // The finest band's energy in the grid's four quadrants (luma_dot_noise).
        var e_quadrants = vec4<f32>(0.0);
        for (var dy: i32 = -2; dy <= 2; dy = dy + 1) {
            for (var dx: i32 = -2; dx <= 2; dx = dx + 1) {
                let p = coords_i + vec2<i32>(dx, dy) * LUMA_NR_FINE_SPACING;
                let q = vec2<u32>(clamp(p - tile_origin, vec2<i32>(0), blur_max));
                var fine = load_input(clamp(p, vec2<i32>(0), max_idx)).rgb;
                var coarse = textureLoad(nr_blur_texture, q, 0).rgb;
                if (is_raw == 0u) {
                    fine = srgb_to_linear(fine);
                    coarse = srgb_to_linear(coarse);
                }
                let d = (get_luma(fine) - get_luma(coarse)) / unit;
                e0.x += d * d;
                e_quadrants += d * d * vec4<f32>(
                    f32(dx <= 0 && dy <= 0), f32(dx >= 0 && dy <= 0), f32(dx <= 0 && dy >= 0), f32(dx >= 0 && dy >= 0));
            }
        }
        for (var dy: i32 = -1; dy <= 1; dy = dy + 1) {
            for (var dx: i32 = -1; dx <= 1; dx = dx + 1) {
                let q = vec2<u32>(clamp(coords_i + vec2<i32>(dx, dy) * 4 - tile_origin, vec2<i32>(0), blur_max));
                var fine = textureLoad(nr_blur_texture, q, 0).rgb;
                var coarse = textureLoad(tonal_blur_texture, q, 0).rgb;
                if (is_raw == 0u) {
                    fine = srgb_to_linear(fine);
                    coarse = srgb_to_linear(coarse);
                }
                let d = (get_luma(fine) - get_luma(coarse)) / unit;
                e0.y += d * d;
            }
        }
        let energy = e0 / vec2<f32>(25.0, 9.0);
        var noise2 = noise * noise;
        if (prof != 1.0) { noise2 = noise2 * (prof * prof); }
        let signal = max(energy - noise2, vec2<f32>(0.0));
        let keep_own = signal / (signal + noise2 + vec2<f32>(1e-12));
        // Edges carry energy at every scale, noise mostly at the finest:
        // the finest band also stays where the coarser one stood out.
        var keep_edges = vec2<f32>(max(keep_own.x, keep_own.y * keep_own.y * LUMA_NR_CROSS_SCALE), keep_own.y);
        if (!LEGACY_DETAIL_SCALE && detail < 1.0) {
            keep_edges.y = luma_nr_reduced_coarse_keep(keep_own.y, detail);
        }
        // A uniform share of every band stays: switching between kept and
        // removed grain left smooth patches next to grainy ones.
        let residual = luma_nr_residual(luma_a);
        let keep = residual + (vec2<f32>(1.0) - residual) * keep_edges;
        // The bands describe the input; the centre passed in may already
        // differ (no earlier stage changes it today).
        let edge_share = (1.0 - residual.x) * keep_edges.x
            * smoothstep(LUMA_NR_EDGE_NOISE.x, LUMA_NR_EDGE_NOISE.y, measured);
        var edge_removed = 0.0;
        if (EDGE_NR && edge_share > 0.0) {
            let smoothed = luma_nr_edge_smooth(coords_i, max_idx, is_raw, select(k, k * prof, prof != 1.0) * LUMA_NR_EDGE_RANGE, floor);
            edge_removed = edge_share * smoothstep(LUMA_NR_EDGE_FLAT.x, LUMA_NR_EDGE_FLAT.y, smoothed.y)
                * (get_luma(v_c) - smoothed.x);
        }
        let removed = dot(c_bands, vec2<f32>(1.0) - keep);
        new_luma = max(center_luma + speck_shift - removed - edge_removed, 0.0);
        nr_active = true;
        nr_input = v_c;
        nr_edge_removed = edge_removed;
        // Sharpening follows the detail decision, not the residual grain.
        nr_fine_keep = keep_edges.x;
        let dot_strength = clamp(luma_a / 0.15, 0.0, 1.0) * smoothstep(0.5, 1.0, detail);
        if (dot_strength > 0.0) {
            // The energies were summed over the input before the 3 x 3 step.
            let own = vec2<f32>(get_luma(v_c) - speck_shift - l1_c, l1_c - l2_c) / unit;
            let own_out = l2_c + dot(c_bands, keep) - edge_removed;
            new_luma = max(new_luma + luma_dot_shift(coords_i, max_idx, is_raw, own_out, keep, own, e0, e_quadrants,
                noise2, residual, sigma_n * prof, unit, detail, dot_strength), 0.0);
        }
    }

    if (color_a > 0.001) {
        if (adjustments.global.color_noise.x > 0.5) {
            return apply_color_noise_multiscale(center_linear, coords_i, new_luma, luma_a, color_a, is_raw);
        }
        // Chroma is smoothed in a perceptual (square-root) encoding, where
        // colour noise in the shadows is as large as it looks, over a sparse
        // 5x5 grid reaching up to ~12 px (colour noise forms blotches of
        // several pixels at high ISO). Samples are weighted by luminance and
        // chroma similarity so colour edges stay; luminance is untouched.
        let c_curve = sqrt(color_a);
        let stride_f = mix(COLOR_NR_STRIDE_MIN, COLOR_NR_STRIDE_MAX, c_curve) * res_factor;
        let c_spat_n = -1.0 / (2.0 * COLOR_NR_SPATIAL_SIGMA * COLOR_NR_SPATIAL_SIGMA);
        let luma_n = -1.0 / (2.0 * COLOR_NR_LUMA_TOL * COLOR_NR_LUMA_TOL);
        let c_measured = select(LUMA_NR_DEFAULT_NOISE, adjustments.global.noise_level, adjustments.global.noise_level > 0.0);
        let c_detail = select(1.0, adjustments.global.detail_scale, adjustments.global.detail_scale > 0.0);
        let chroma_tol = mix(COLOR_NR_CHROMA_TOL_MIN, COLOR_NR_CHROMA_TOL_MAX, c_curve);
        // At high ISO colour noise is far above any colour texture: the
        // gate opens and the pixel's own (noisy) colour loses its weight.
        let c_sigma = max(c_measured * clamp(c_detail, 0.05, 1.0), 1e-4);
        let gate_open = 1.0 + (c_sigma / COLOR_NR_GATE_NOISE) * (c_sigma / COLOR_NR_GATE_NOISE);
        let own_c_tol = c_sigma * COLOR_NR_OWN_TOL * gate_open;
        let own_c_n = -1.0 / (2.0 * own_c_tol * own_c_tol);
        let chroma_n = -1.0 / (2.0 * chroma_tol * chroma_tol);

        let center_p = nr_encode(center_safe);
        let center_pl = get_luma(center_p);
        let center_pc = center_p - vec3<f32>(center_pl);

        let jh1 = hash(vec2<f32>(coords_i) + vec2<f32>(43.7, 91.1));
        let jh2 = hash(vec2<f32>(coords_i) + vec2<f32>(73.3, 17.9));
        let jx = (jh1 - 0.5) * stride_f * COLOR_NR_JITTER;
        let jy = (jh2 - 0.5) * stride_f * COLOR_NR_JITTER;

        let tile_origin = vec2<i32>(i32(adjustments.tile_offset_x), i32(adjustments.tile_offset_y));
        let blur_max = vec2<i32>(textureDimensions(sharpness_blur_texture)) - vec2<i32>(1);
        // Samples are compared with the pre-blurred centre: a noisy centre
        // pixel would otherwise push its neighbours' weights down and keep
        // its own colour noise.
        var guide_rgb = textureLoad(sharpness_blur_texture, vec2<u32>(clamp(coords_i - tile_origin, vec2<i32>(0), blur_max)), 0).rgb;
        if (is_raw == 0u) { guide_rgb = srgb_to_linear(guide_rgb); }
        let guide_p = nr_encode(guide_rgb);
        let guide_pl = get_luma(guide_p);
        let guide_pc = guide_p - vec3<f32>(guide_pl);

        // The pixel's own colour starts the average; samples whose colour
        // differs from it by more than a few noise levels (real colour
        // texture) do not count.
        let self_c = COLOR_NR_SELF_WEIGHT / gate_open;
        var sum_c = center_pc * self_c;
        var w_sum: f32 = self_c;
        let d_gc = guide_pc - center_pc;
        let w_gc = exp(dot(d_gc, d_gc) * own_c_n);
        sum_c += guide_pc * w_gc;
        w_sum += w_gc;
        for (var dy: i32 = -2; dy <= 2; dy = dy + 1) {
            for (var dx: i32 = -2; dx <= 2; dx = dx + 1) {
                if (dx == 0 && dy == 0) { continue; }
                let off_f = vec2<f32>(f32(dx) * stride_f + jx, f32(dy) * stride_f + jy);
                let off = vec2<i32>(i32(round(off_f.x)), i32(round(off_f.y)));
                // Samples come from the 1 px blur: single noisy pixels would
                // leave a sampling floor (~0.4 of the noise at ISO 12800).
                // Blur textures are addressed in tile coordinates.
                let coord = clamp(coords_i + off - tile_origin, vec2<i32>(0), blur_max);
                // Colour comes from the 3.5 px blur (colour needs little
                // resolution; single 1 px samples left their own noise), the
                // luminance guard from the 1 px blur.
                var s = textureLoad(tonal_blur_texture, vec2<u32>(coord), 0).rgb;
                var s_fine = textureLoad(sharpness_blur_texture, vec2<u32>(coord), 0).rgb;
                if (is_raw == 0u) { s = srgb_to_linear(s); s_fine = srgb_to_linear(s_fine); }
                let sp = nr_encode(s);
                let spl = get_luma(nr_encode(s_fine));
                let spc = sp - vec3<f32>(get_luma(sp));
                let w_s = exp(f32(dx * dx + dy * dy) * c_spat_n);
                let dl = spl - guide_pl;
                let dc = spc - guide_pc;
                let d_own = spc - center_pc;
                let w = w_s * exp(dl * dl * luma_n) * exp(dot(dc, dc) * chroma_n) * exp(dot(d_own, d_own) * own_c_n);
                sum_c += spc * w;
                w_sum += w;
            }
        }
        // Lightroom's Color slider reaches nearly its full effect by 25.
        let strength = 1.0 - pow(1.0 - color_a, COLOR_NR_RESPONSE);
        let filtered_pc = mix(center_pc, sum_c / max(w_sum, 1e-6), strength);
        // The filtered colour is built on the (noise-reduced) luminance of
        // the result: on the noisy one, pixels near black turned into
        // saturated specks (the colour difference outweighed their level).
        // In square-root encoding a colour's luminance is below the square
        // root of its linear luminance; the smoothed neighbourhood gives
        // that ratio without the pixel's noise (sqrt alone desaturated).
        let guide_ratio = clamp(guide_pl / sqrt(max(get_luma(max(guide_rgb, vec3<f32>(0.0))), 1e-10)), 0.3, 1.0);
        let base_pl = select(center_pl, sqrt(max(new_luma, 0.0)) * guide_ratio, luma_a > 0.001);
        var rgb_new = nr_decode(vec3<f32>(base_pl) + filtered_pc);
        // Keep the linear luminance exactly.
        let l_new = get_luma(rgb_new);
        if (l_new > 1e-6) {
            rgb_new *= new_luma / l_new;
        }
        return rgb_new;
    }

    // Luminance only: the colour difference follows a darkening (added
    // unscaled to a darkened noisy pixel it pushed channels below zero).
    let luma_ratio = select(1.0, clamp(new_luma / center_luma, 0.0, 1.0), center_luma > 1e-5);
    return vec3<f32>(new_luma) + new_chroma * luma_ratio;
}

fn apply_noise_reduction_refined(
    center_linear: vec3<f32>,
    coords_i: vec2<i32>,
    luma_amount: f32,
    color_amount: f32,
    scale: f32,
    is_raw: u32
) -> vec3<f32> {
    let luma_a  = clamp(luma_amount,  0.0, 1.0);
    let color_a = clamp(color_amount, 0.0, 1.0);
    if (luma_a < 0.001 && color_a < 0.001) {
        return center_linear;
    }

    let dims = vec2<i32>(input_dims());
    let max_idx = dims - vec2<i32>(1);
    let center_safe   = gamut_floor(center_linear);
    let center_luma   = get_luma(center_safe);
    let center_chroma = center_linear - vec3<f32>(center_luma);

    let res_factor = clamp(sqrt(scale), 0.5, 2.0);

    var new_luma   = center_luma;
    var new_chroma = center_chroma;

    // --- LUMA NOISE REDUCTION ---
    // A local Wiener filter on two bands of the luminance: input minus its
    // 1 px blur, and 1 px minus 2 px blur. Shot noise grows with the square
    // root of the brightness, so the bands are measured in units of
    // 2 sqrt(local brightness), the square-root encoding linearised around
    // the smooth 2 px level (encoding single noisy pixels turned those near
    // black into dark specks). Each band keeps the share of its local energy
    // (5 x 5 grid spaced 2 px, 3 x 3 spaced 4 px) that exceeds the noise expected in it
    // from the photo's measured noise level (noise_level.rs, scaled to the
    // preview size), plus a uniform residual: texture and edges stay where
    // they stand out of the noise, flat areas lose most of their grain.
    // Denser grids decided too locally and left smooth patches next to
    // grainy ones. A third band (2 - 4 px) added 0.45 s of blurring to a
    // 100 MP export for little gain. Measured against Capture One's and
    // Camera Raw's defaults: notes: benchmark-results/noise-reduction-2026-10-07.json.
    if (luma_a > 0.001) {
        let detail = select(1.0, adjustments.global.detail_scale, adjustments.global.detail_scale > 0.0);
        let measured = luma_nr_measured();
        let sigma_n = select(luma_nr_sigma(measured), max(measured * clamp(detail, 0.05, 1.0), 1e-4), LEGACY_DETAIL_SCALE);
        let refine = adjustments.global.noise_detail;
        // Factors only away from the defaults: exp2(0) is not exactly 1 on
        // every GPU, and default edits must render as before.
        var k = luma_nr_threshold(luma_a) * sigma_n;
        if (refine.x != 0.5) {
            k *= exp2((0.5 - refine.x) * LUMA_NR_DETAIL_RANGE);
        }
        let noise = vec2<f32>(
            k * LUMA_NR_BAND_NOISE_0 * LUMA_NR_BAND_WEIGHT_0,
            k * LUMA_NR_BAND_NOISE_1 * LUMA_NR_BAND_WEIGHT_1,
        );
        // Below this level read noise, not shot noise, dominates.
        let floor = 4.0 * sigma_n * sigma_n;
        let tile_origin = vec2<i32>(i32(adjustments.tile_offset_x), i32(adjustments.tile_offset_y));
        let blur_max = vec2<i32>(textureDimensions(nr_blur_texture)) - vec2<i32>(1);
        let qc = vec2<u32>(clamp(coords_i - tile_origin, vec2<i32>(0), blur_max));
        var v_c = load_input(clamp(coords_i, vec2<i32>(0), max_idx)).rgb;
        var g1_c = textureLoad(nr_blur_texture, qc, 0).rgb;
        var g2_c = textureLoad(tonal_blur_texture, qc, 0).rgb;
        if (is_raw == 0u) {
            v_c = srgb_to_linear(v_c);
            g1_c = srgb_to_linear(g1_c);
            g2_c = srgb_to_linear(g2_c);
        }
        let l1_c = get_luma(g1_c);
        let l2_c = get_luma(g2_c);
        // The photo's luminance noise at this brightness (as the default
        // path).
        let prof = luma_noise_at(get_luma(nr_encode(g2_c)));
        var speck_shift = 0.0;
        if (adjustments.global.luma_speck > 0.0 && measured > LUMA_SPECK_NOISE.x) {
            let l_old = get_luma(v_c);
            let l_new = luma_speck(coords_i, max_idx, is_raw, l_old, sigma_n * prof * 2.0 * sqrt(max(l2_c, floor)), luma_a, measured);
            if (l_old > 1e-10) { v_c = v_c * (l_new / l_old); }
            speck_shift = l_new - l_old;
        }
        let c_bands = vec2<f32>(get_luma(v_c) - l1_c, l1_c - l2_c);
        // One brightness unit for the whole neighbourhood.
        let unit = 2.0 * sqrt(max(l2_c, floor));
        var e0 = vec2<f32>(0.0);
        // The finest band's energy in the grid's four quadrants (luma_dot_noise).
        var e_quadrants = vec4<f32>(0.0);
        for (var dy: i32 = -2; dy <= 2; dy = dy + 1) {
            for (var dx: i32 = -2; dx <= 2; dx = dx + 1) {
                let p = coords_i + vec2<i32>(dx, dy) * LUMA_NR_FINE_SPACING;
                let q = vec2<u32>(clamp(p - tile_origin, vec2<i32>(0), blur_max));
                var fine = load_input(clamp(p, vec2<i32>(0), max_idx)).rgb;
                var coarse = textureLoad(nr_blur_texture, q, 0).rgb;
                if (is_raw == 0u) {
                    fine = srgb_to_linear(fine);
                    coarse = srgb_to_linear(coarse);
                }
                let d = (get_luma(fine) - get_luma(coarse)) / unit;
                e0.x += d * d;
                e_quadrants += d * d * vec4<f32>(
                    f32(dx <= 0 && dy <= 0), f32(dx >= 0 && dy <= 0), f32(dx <= 0 && dy >= 0), f32(dx >= 0 && dy >= 0));
            }
        }
        for (var dy: i32 = -1; dy <= 1; dy = dy + 1) {
            for (var dx: i32 = -1; dx <= 1; dx = dx + 1) {
                let q = vec2<u32>(clamp(coords_i + vec2<i32>(dx, dy) * 4 - tile_origin, vec2<i32>(0), blur_max));
                var fine = textureLoad(nr_blur_texture, q, 0).rgb;
                var coarse = textureLoad(tonal_blur_texture, q, 0).rgb;
                if (is_raw == 0u) {
                    fine = srgb_to_linear(fine);
                    coarse = srgb_to_linear(coarse);
                }
                let d = (get_luma(fine) - get_luma(coarse)) / unit;
                e0.y += d * d;
            }
        }
        let energy = e0 / vec2<f32>(25.0, 9.0);
        var noise2 = noise * noise;
        if (prof != 1.0) { noise2 = noise2 * (prof * prof); }
        let signal = max(energy - noise2, vec2<f32>(0.0));
        let keep_own = signal / (signal + noise2 + vec2<f32>(1e-12));
        // Edges carry energy at every scale, noise mostly at the finest:
        // the finest band also stays where the coarser one stood out.
        var keep_edges = vec2<f32>(max(keep_own.x, keep_own.y * keep_own.y * LUMA_NR_CROSS_SCALE), keep_own.y);
        if (!LEGACY_DETAIL_SCALE && detail < 1.0) {
            keep_edges.y = luma_nr_reduced_coarse_keep(keep_own.y, detail);
        }
        // A uniform share of every band stays: switching between kept and
        // removed grain left smooth patches next to grainy ones.
        // Estimate the outer ring before adding contrast. Otherwise the
        // same contrast that raises a dot also widens its allowed range.
        // The centre and its nearest neighbours still share the full keep.
        let ring_residual = luma_nr_residual(luma_a);
        var residual = ring_residual;
        if (refine.y > 0.0) {
            residual += refine.y * LUMA_NR_CONTRAST_RESIDUAL;
        }
        let keep = residual + (vec2<f32>(1.0) - residual) * keep_edges;
        // The bands describe the input; the centre passed in may already
        // differ (no earlier stage changes it today).
        let edge_share = (1.0 - residual.x) * keep_edges.x
            * smoothstep(LUMA_NR_EDGE_NOISE.x, LUMA_NR_EDGE_NOISE.y, measured);
        var edge_removed = 0.0;
        if (EDGE_NR && edge_share > 0.0) {
            let smoothed = luma_nr_edge_smooth(coords_i, max_idx, is_raw, select(k, k * prof, prof != 1.0) * LUMA_NR_EDGE_RANGE, floor);
            edge_removed = edge_share * smoothstep(LUMA_NR_EDGE_FLAT.x, LUMA_NR_EDGE_FLAT.y, smoothed.y)
                * (get_luma(v_c) - smoothed.x);
        }
        let removed = dot(c_bands, vec2<f32>(1.0) - keep);
        new_luma = max(center_luma + speck_shift - removed - edge_removed, 0.0);
        nr_active = true;
        nr_input = v_c;
        nr_edge_removed = edge_removed;
        // Sharpening follows the detail decision, not the residual grain.
        nr_fine_keep = keep_edges.x;
        let dot_strength = clamp(luma_a / 0.15, 0.0, 1.0) * smoothstep(0.5, 1.0, detail);
        if (dot_strength > 0.0) {
            // The energies were summed over the input before the 3 x 3 step.
            let own = vec2<f32>(get_luma(v_c) - speck_shift - l1_c, l1_c - l2_c) / unit;
            let own_out = l2_c + dot(c_bands, keep) - edge_removed;
            new_luma = max(new_luma + luma_dot_shift(coords_i, max_idx, is_raw, own_out, keep, own, e0, e_quadrants,
                noise2, ring_residual, sigma_n * prof, unit, detail, dot_strength), 0.0);
        }
    }

    if (color_a > 0.001) {
        if (adjustments.global.color_noise.x > 0.5) {
            return apply_color_noise_multiscale(center_linear, coords_i, new_luma, luma_a, color_a, is_raw);
        }
        // Chroma is smoothed in a perceptual (square-root) encoding, where
        // colour noise in the shadows is as large as it looks, over a sparse
        // 5x5 grid reaching up to ~12 px (colour noise forms blotches of
        // several pixels at high ISO). Samples are weighted by luminance and
        // chroma similarity so colour edges stay; luminance is untouched.
        let c_curve = sqrt(color_a);
        let c_refine = adjustments.global.noise_detail;
        var stride_f = mix(COLOR_NR_STRIDE_MIN, COLOR_NR_STRIDE_MAX, c_curve) * res_factor;
        if (c_refine.w != 0.5) {
            stride_f *= exp2((c_refine.w - 0.5) * select(COLOR_NR_SMOOTHNESS_LOWER, COLOR_NR_SMOOTHNESS_RAISE, c_refine.w > 0.5));
        }
        var c_tol_scale = 1.0;
        if (c_refine.z != 0.5) {
            c_tol_scale = select(
                exp2((0.5 - c_refine.z) * COLOR_NR_DETAIL_LOWER),
                exp2(-(c_refine.z - 0.5) * COLOR_NR_DETAIL_RAISE),
                c_refine.z > 0.5,
            );
        }
        let c_spat_n = -1.0 / (2.0 * COLOR_NR_SPATIAL_SIGMA * COLOR_NR_SPATIAL_SIGMA);
        let luma_n = -1.0 / (2.0 * COLOR_NR_LUMA_TOL * COLOR_NR_LUMA_TOL);
        let c_measured = select(LUMA_NR_DEFAULT_NOISE, adjustments.global.noise_level, adjustments.global.noise_level > 0.0);
        let c_detail = select(1.0, adjustments.global.detail_scale, adjustments.global.detail_scale > 0.0);
        let chroma_tol = mix(COLOR_NR_CHROMA_TOL_MIN, COLOR_NR_CHROMA_TOL_MAX, c_curve) * c_tol_scale;
        // At high ISO colour noise is far above any colour texture: the
        // gate opens and the pixel's own (noisy) colour loses its weight.
        let c_sigma = max(c_measured * clamp(c_detail, 0.05, 1.0), 1e-4);
        let gate_open = 1.0 + (c_sigma / COLOR_NR_GATE_NOISE) * (c_sigma / COLOR_NR_GATE_NOISE);
        let own_c_tol = c_sigma * COLOR_NR_OWN_TOL * gate_open * c_tol_scale;
        let own_c_n = -1.0 / (2.0 * own_c_tol * own_c_tol);
        let chroma_n = -1.0 / (2.0 * chroma_tol * chroma_tol);

        let center_p = nr_encode(center_safe);
        let center_pl = get_luma(center_p);
        let center_pc = center_p - vec3<f32>(center_pl);

        let jh1 = hash(vec2<f32>(coords_i) + vec2<f32>(43.7, 91.1));
        let jh2 = hash(vec2<f32>(coords_i) + vec2<f32>(73.3, 17.9));
        let jx = (jh1 - 0.5) * stride_f * COLOR_NR_JITTER;
        let jy = (jh2 - 0.5) * stride_f * COLOR_NR_JITTER;

        let tile_origin = vec2<i32>(i32(adjustments.tile_offset_x), i32(adjustments.tile_offset_y));
        let blur_max = vec2<i32>(textureDimensions(sharpness_blur_texture)) - vec2<i32>(1);
        // Samples are compared with the pre-blurred centre: a noisy centre
        // pixel would otherwise push its neighbours' weights down and keep
        // its own colour noise.
        var guide_rgb = textureLoad(sharpness_blur_texture, vec2<u32>(clamp(coords_i - tile_origin, vec2<i32>(0), blur_max)), 0).rgb;
        if (is_raw == 0u) { guide_rgb = srgb_to_linear(guide_rgb); }
        let guide_p = nr_encode(guide_rgb);
        let guide_pl = get_luma(guide_p);
        let guide_pc = guide_p - vec3<f32>(guide_pl);

        // The pixel's own colour starts the average; samples whose colour
        // differs from it by more than a few noise levels (real colour
        // texture) do not count.
        let self_c = COLOR_NR_SELF_WEIGHT / gate_open;
        var sum_c = center_pc * self_c;
        var w_sum: f32 = self_c;
        let d_gc = guide_pc - center_pc;
        let w_gc = exp(dot(d_gc, d_gc) * own_c_n);
        sum_c += guide_pc * w_gc;
        w_sum += w_gc;
        for (var dy: i32 = -2; dy <= 2; dy = dy + 1) {
            for (var dx: i32 = -2; dx <= 2; dx = dx + 1) {
                if (dx == 0 && dy == 0) { continue; }
                let off_f = vec2<f32>(f32(dx) * stride_f + jx, f32(dy) * stride_f + jy);
                let off = vec2<i32>(i32(round(off_f.x)), i32(round(off_f.y)));
                // Samples come from the 1 px blur: single noisy pixels would
                // leave a sampling floor (~0.4 of the noise at ISO 12800).
                // Blur textures are addressed in tile coordinates.
                let coord = clamp(coords_i + off - tile_origin, vec2<i32>(0), blur_max);
                // Colour comes from the 3.5 px blur (colour needs little
                // resolution; single 1 px samples left their own noise), the
                // luminance guard from the 1 px blur.
                var s = textureLoad(tonal_blur_texture, vec2<u32>(coord), 0).rgb;
                var s_fine = textureLoad(sharpness_blur_texture, vec2<u32>(coord), 0).rgb;
                if (is_raw == 0u) { s = srgb_to_linear(s); s_fine = srgb_to_linear(s_fine); }
                let sp = nr_encode(s);
                let spl = get_luma(nr_encode(s_fine));
                let spc = sp - vec3<f32>(get_luma(sp));
                let w_s = exp(f32(dx * dx + dy * dy) * c_spat_n);
                let dl = spl - guide_pl;
                let dc = spc - guide_pc;
                let d_own = spc - center_pc;
                let w = w_s * exp(dl * dl * luma_n) * exp(dot(dc, dc) * chroma_n) * exp(dot(d_own, d_own) * own_c_n);
                sum_c += spc * w;
                w_sum += w;
            }
        }
        // Lightroom's Color slider reaches nearly its full effect by 25.
        let strength = 1.0 - pow(1.0 - color_a, COLOR_NR_RESPONSE);
        var filtered_pc = mix(center_pc, sum_c / max(w_sum, 1e-6), strength);
        if (c_refine.z > 0.5) {
            let fine_return = COLOR_NR_DETAIL_SHARE * pow((c_refine.z - 0.5) * 2.0, COLOR_NR_DETAIL_RETURN);
            filtered_pc += (center_pc - guide_pc) * fine_return * strength;
        }
        // The filtered colour is built on the (noise-reduced) luminance of
        // the result: on the noisy one, pixels near black turned into
        // saturated specks (the colour difference outweighed their level).
        // In square-root encoding a colour's luminance is below the square
        // root of its linear luminance; the smoothed neighbourhood gives
        // that ratio without the pixel's noise (sqrt alone desaturated).
        let guide_ratio = clamp(guide_pl / sqrt(max(get_luma(max(guide_rgb, vec3<f32>(0.0))), 1e-10)), 0.3, 1.0);
        let base_pl = select(center_pl, sqrt(max(new_luma, 0.0)) * guide_ratio, luma_a > 0.001);
        var rgb_new = nr_decode(vec3<f32>(base_pl) + filtered_pc);
        // Keep the linear luminance exactly.
        let l_new = get_luma(rgb_new);
        if (l_new > 1e-6) {
            rgb_new *= new_luma / l_new;
        }
        return rgb_new;
    }

    // Luminance only: the colour difference follows a darkening (added
    // unscaled to a darkened noisy pixel it pushed channels below zero).
    let luma_ratio = select(1.0, clamp(new_luma / center_luma, 0.0, 1.0), center_luma > 1e-5);
    return vec3<f32>(new_luma) + new_chroma * luma_ratio;
}

// Default refinements take the unchanged filter (default edits render
// exactly as before); others the refined copy.
fn apply_noise_reduction(
    center_linear: vec3<f32>,
    coords_i: vec2<i32>,
    luma_amount: f32,
    color_amount: f32,
    scale: f32,
    is_raw: u32
) -> vec3<f32> {
    let r = adjustments.global.noise_detail;
    if (!NR_REFINED || (r.x == 0.5 && r.y == 0.0 && r.z == 0.5 && r.w == 0.5)) {
        return apply_noise_reduction_default(center_linear, coords_i, luma_amount, color_amount, scale, is_raw);
    }
    return apply_noise_reduction_refined(center_linear, coords_i, luma_amount, color_amount, scale, is_raw);
}

/// The input bilinearly at a photo position, its taps clamped to the photo
/// (manual CA of `manualCaVersion` 2; the export tile margin covers the
/// extra tap, `gpu_processing` `aberration`).
fn ca_bilinear(pos: vec2<f32>, max_coords: vec2<i32>) -> vec3<f32> {
    let p0 = floor(pos);
    let f = pos - p0;
    let i0 = vec2<i32>(p0);
    let a = load_input(clamp(i0, vec2<i32>(0), max_coords)).rgb;
    let b = load_input(clamp(i0 + vec2<i32>(1, 0), vec2<i32>(0), max_coords)).rgb;
    let c = load_input(clamp(i0 + vec2<i32>(0, 1), vec2<i32>(0), max_coords)).rgb;
    let d = load_input(clamp(i0 + vec2<i32>(1, 1), vec2<i32>(0), max_coords)).rgb;
    return mix(mix(a, b, f.x), mix(c, d, f.x), f.y);
}

fn apply_ca_correction(coords: vec2<u32>, ca_rc: f32, ca_by: f32) -> vec3<f32> {
    let dims = vec2<f32>(input_dims());
    let center = dims / 2.0;
    let current_pos = vec2<f32>(coords);

    let to_center = current_pos - center;
    let dist = length(to_center);

    if (dist == 0.0) {
        return load_input(vec2<i32>(coords)).rgb;
    }

    let dir = to_center / dist;

    let red_shift = dir * dist * ca_rc;
    let blue_shift = dir * dist * ca_by;

    let green_coords = vec2<i32>(current_pos);

    let max_coords = vec2<i32>(dims - 1.0);

    if (CA_SUBPIXEL && adjustments.global.ca_subpixel != 0u) {
        let r = ca_bilinear(current_pos - red_shift, max_coords).r;
        let g = load_input(clamp(green_coords, vec2<i32>(0), max_coords)).g;
        let b = ca_bilinear(current_pos - blue_shift, max_coords).b;
        return vec3<f32>(r, g, b);
    }

    let red_coords = vec2<i32>(round(current_pos - red_shift));
    let blue_coords = vec2<i32>(round(current_pos - blue_shift));

    let r = load_input(clamp(red_coords, vec2<i32>(0), max_coords)).r;
    let g = load_input(clamp(green_coords, vec2<i32>(0), max_coords)).g;
    let b = load_input(clamp(blue_coords, vec2<i32>(0), max_coords)).b;

    return vec3<f32>(r, g, b);
}

const AGX_EPSILON: f32 = 1.0e-6;
const AGX_MIN_EV: f32 = -15.2;
const AGX_MAX_EV: f32 = 5.0;
const AGX_RANGE_EV: f32 = AGX_MAX_EV - AGX_MIN_EV;
const AGX_GAMMA: f32 = 2.4;
const AGX_SLOPE: f32 = 2.3843;
const AGX_TOE_POWER: f32 = 1.5;
const AGX_SHOULDER_POWER: f32 = 1.5;
const AGX_TOE_TRANSITION_X: f32 = 0.6060606;
const AGX_TOE_TRANSITION_Y: f32 = 0.43446;
const AGX_SHOULDER_TRANSITION_X: f32 = 0.6060606;
const AGX_SHOULDER_TRANSITION_Y: f32 = 0.43446;
const AGX_INTERCEPT: f32 = -1.0112;
const AGX_TOE_SCALE: f32 = -1.0359;
const AGX_SHOULDER_SCALE: f32 = 1.3475;
const AGX_TARGET_BLACK_PRE_GAMMA: f32 = 0.0;
const AGX_TARGET_WHITE_PRE_GAMMA: f32 = 1.0;

fn agx_sigmoid(x: f32, power: f32) -> f32 {
    return x / pow(1.0 + pow(x, power), 1.0 / power);
}

fn agx_scaled_sigmoid(x: f32, scale: f32, slope: f32, power: f32, transition_x: f32, transition_y: f32) -> f32 {
    return scale * agx_sigmoid(slope * (x - transition_x) / scale, power) + transition_y;
}

fn agx_apply_curve_channel(x: f32) -> f32 {
    var result: f32 = 0.0;
    if (x < AGX_TOE_TRANSITION_X) {
        result = agx_scaled_sigmoid(x, AGX_TOE_SCALE, AGX_SLOPE, AGX_TOE_POWER, AGX_TOE_TRANSITION_X, AGX_TOE_TRANSITION_Y);
    } else if (x <= AGX_SHOULDER_TRANSITION_X) {
        result = AGX_SLOPE * x + AGX_INTERCEPT;
    } else {
        result = agx_scaled_sigmoid(x, AGX_SHOULDER_SCALE, AGX_SLOPE, AGX_SHOULDER_POWER, AGX_SHOULDER_TRANSITION_X, AGX_SHOULDER_TRANSITION_Y);
    }
    return clamp(result, AGX_TARGET_BLACK_PRE_GAMMA, AGX_TARGET_WHITE_PRE_GAMMA);
}

fn agx_compress_gamut(c: vec3<f32>) -> vec3<f32> {
    // Colours keep the ProPhoto gamut (the inherited version lifted
    // negative channels with grey).
    return gamut_floor(c);
}

// Curve choices on top of the base look (RAW only), as a change of display
// luminance (EV) and chroma by display level: 1 High contrast (darker
// shadows, brighter upper midtones around mid grey), 2 Extra shadow (shadows
// lifted up to 0.8 EV), 3 Linear response (the scene's own luminance: the
// default tone curve undone). Rawtonic's own shapes (notes: reference/
// own-base-look.md); `with_base_curve` in auto_adjust.rs mirrors them.
const CURVE_CHOICE_CONTRAST: f32 = 0.15;
const CURVE_CHOICE_PIVOT_EV: f32 = -2.5;
const CURVE_CHOICE_CONTRAST_CHROMA: f32 = 0.06;
const CURVE_CHOICE_SHADOW_LIFT: f32 = 0.8;
const CURVE_CHOICE_SHADOW_CHROMA: f32 = 0.05;

// Scene EV that the default tone curve maps to display EV `level`.
fn default_tone_curve_inverse(level: f32) -> f32 {
    if (level >= 0.0) {
        return 0.0;
    }
    if (level <= DEFAULT_TONE_CURVE[0]) {
        return level - DEFAULT_TONE_CURVE[0] + DEFAULT_TONE_CURVE_START_EV;
    }
    var i = 0u;
    for (var k = 0u; k < 48u; k = k + 1u) {
        if (DEFAULT_TONE_CURVE[k + 1u] <= level) {
            i = k + 1u;
        }
    }
    i = min(i, 47u);
    let a = DEFAULT_TONE_CURVE[i];
    let b = DEFAULT_TONE_CURVE[i + 1u];
    let t = clamp((level - a) / max(b - a, 1e-6), 0.0, 1.0);
    return DEFAULT_TONE_CURVE_START_EV + (f32(i) + t) * 0.25;
}

fn base_curve_lookup(curve: u32, level: f32) -> vec2<f32> {
    if (curve == 1u) {
        let w = smoothstep(-10.0, -6.0, level) * (1.0 - smoothstep(-1.5, 0.0, level));
        return vec2<f32>(CURVE_CHOICE_CONTRAST * (level - CURVE_CHOICE_PIVOT_EV) * w, 1.0 + CURVE_CHOICE_CONTRAST_CHROMA * w);
    }
    if (curve == 2u) {
        let s = 1.0 - smoothstep(-6.5, -1.5, level);
        return vec2<f32>(CURVE_CHOICE_SHADOW_LIFT * s, 1.0 - CURVE_CHOICE_SHADOW_CHROMA * s);
    }
    if (curve == 3u) {
        return vec2<f32>(default_tone_curve_inverse(level) - level, 1.0);
    }
    return vec2<f32>(0.0, 1.0);
}

/// Applies the chosen base curve to display-encoded (sRGB) values.
fn apply_base_curve(display: vec3<f32>, curve: u32) -> vec3<f32> {
    if (curve == 0u) {
        return display;
    }
    let linear = display_to_linear(display);
    let luma = get_luma(linear);
    if (luma <= 1e-6) {
        return display;
    }
    let change = base_curve_lookup(curve, log2(luma));
    let new_luma = min(luma * exp2(change.x), 1.0);
    let scaled = linear * (new_luma / luma);
    let toned = vec3<f32>(new_luma) + (scaled - vec3<f32>(new_luma)) * change.y;
    return linear_to_display(toned);
}

// Neutral base look (notes: reference/own-base-look.md): linear ProPhoto
// RGB, the default exposure-ramp black (0.5 % with a quadratic toe), then
// Rawtonic's own tone curve applied with a hue-preserving RGB method. The
// curve is a monotone cubic (PCHIP) through six points in log-log, scene EV
// -8, -6.5, -5, -3, -1.5, -0.5 to display EV
// -8.758, -7.378, -5.325, -2.438, -0.827, -0.198, with white at 0 EV and slope 1 below (a seventh
// point 6 EV under the first), sampled every 0.25 EV from -12 EV
// (`DEFAULT_TONE_CURVE` in auto_adjust.rs; a test rebuilds both from the
// points). The points were fitted to the lightness of Camera Raw's default
// renders of public raw.pixls.us files (281 camera models), then corrected
// by the measured difference per tone level on Rawtonic's own exports.
const DEFAULT_TONE_CURVE_START_EV: f32 = -12.0;
const DEFAULT_TONE_CURVE = array<f32, 49>(-12.6791, -12.4256, -12.1734, -11.9225, -11.6728, -11.4243, -11.1769, -10.9307, -10.6855, -10.4413, -10.1982, -9.9560, -9.7147, -9.4743, -9.2347, -8.9960, -8.7580, -8.5290, -8.3113, -8.0961, -7.8747, -7.6383, -7.3780, -7.0836, -6.7571, -6.4083, -6.0468, -5.6825, -5.3250, -4.9658, -4.5939, -4.2154, -3.8364, -3.4631, -3.1015, -2.7578, -2.4380, -2.1334, -1.8352, -1.5494, -1.2821, -1.0392, -0.8270, -0.6413, -0.4743, -0.3264, -0.1980, -0.0893, 0.0000);
const CAMERA_RAW_BLACK: f32 = 0.005;
// Neutral-colour Camera Raw look (flag 2): black ramp scaled with Exposure.
// A lighter 0.25 % matched Lightroom on the test set before the per-camera
// exposure tables; with them the deep shadows were 0.2-0.5 EV lighter than
// Camera Raw at display -6..-8 EV, and 0.5 % (Adobe's Shadows 5) left them
// 0.19 / 0.18 / 0.12 EV lighter at -8 / -7 / -6 EV over 900 camera models
// once their levels matched Adobe's; 0.6 % fits that profile
// (notes: reference/tone-controls.md, 2026-10-05).
const CAMERA_RAW_BLACK_NEUTRAL: f32 = 0.006;
// renderVersion 10 (profile_curve[15].x = 1): Camera Raw renders a RAW from
// baseline + Exposure only, and its deepest tones follow either change
// with the slope of its whole tone curve: the black point does not scale
// with Exposure. Measured against Camera Raw's renders at Exposure -1..+2
// on 21 base-ISO RAWs of 9 makes and on extended-ISO twins (the same data
// with the ISO metadata at base): a black that follows a quarter of
// baseline + Exposure (from the 0.6 % at a baseline of 0.4 EV) under a toe
// whose power keeps the ramp's log slope from 3.5 x the black down to zero
// (no hard zero below it, so channel differences near black are not
// magnified tenfold) left the deepest bands within 0.2-0.5 EV at every
// Exposure (the scaled ramp: up to 8.5 EV darker at +2) and the twins
// within 0.17 EV (notes: benchmark-results/br-black-ramp-2026-11-01).
const CR_SCENE_BLACK_FOLLOW: f32 = 0.25;
const CR_SCENE_BLACK_REFERENCE_EV: f32 = 0.4;
const CR_SCENE_TOE_SPAN: f32 = 3.5;
const CAMERA_RAW_SATURATION: f32 = 1.15;
const CAMERA_RAW_BLUE_HUE: f32 = 265.0;
const CAMERA_RAW_BLUE_REACH: f32 = 45.0;
const CAMERA_RAW_BLUE_TURN: f32 = -7.0;

fn srgb_to_prophoto(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        dot(vec3<f32>(0.5293458, 0.3300728, 0.1405812), c),
        dot(vec3<f32>(0.0983744, 0.8734611, 0.0281647), c),
        dot(vec3<f32>(0.0168832, 0.1176725, 0.8654443), c),
    );
}

fn prophoto_to_srgb(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        dot(vec3<f32>(2.0340763, -0.7273343, -0.3067417), c),
        dot(vec3<f32>(-0.2288135, 1.2317302, -0.0029169), c),
        dot(vec3<f32>(-0.0085698, -0.1532866, 1.1618565), c),
    );
}

fn profile_curve_value(index: u32) -> f32 {
    return adjustments.global.profile_curve[index / 4u][index % 4u];
}

fn camera_raw_curve(x: f32) -> f32 {
    if (x >= 1.0) {
        return 1.0;
    }
    if (x <= 0.0) {
        return 0.0;
    }
    let ev = log2(x);
    let position = (ev - DEFAULT_TONE_CURVE_START_EV) * 4.0;
    // A curve embedded in the file (e.g. Apple ProRAW, flag 1), an own
    // curve with neutral colour (flag 3) or a camera profile's curve
    // (flag 4) replaces the default tone curve.
    let flag = adjustments.global.profile_curve[15].w;
    if ((flag > 0.5 && flag < 1.5) || (flag > 2.5 && flag < 4.5)) {
        if (position <= 0.0) {
            return exp2(ev + profile_curve_value(0u) - DEFAULT_TONE_CURVE_START_EV);
        }
        let index = min(u32(position), 47u);
        let t = position - f32(index);
        return exp2(mix(profile_curve_value(index), profile_curve_value(index + 1u), t));
    }
    if (position <= 0.0) {
        return exp2(ev + DEFAULT_TONE_CURVE[0] - DEFAULT_TONE_CURVE_START_EV);
    }
    let index = min(u32(position), 47u);
    let t = position - f32(index);
    return exp2(mix(DEFAULT_TONE_CURVE[index], DEFAULT_TONE_CURVE[index + 1u], t));
}

// renderVersion 10's scene-referred black and soft toe (looks with flags 2-4).
fn camera_raw_scene_black() -> bool {
    return adjustments.global.profile_curve[15].x > 0.5 && adjustments.global.profile_curve[15].w > 1.5;
}

// The neutral look's black point scales with Exposure, so Exposure acts
// 1:1 in the deepest tones. From renderVersion 10 this is the black only
// the tone sliders place their tables and order guards by (they were
// fitted to it at Exposure 0); the base tone ramps from
// `camera_raw_scene_black_level`, which follows a quarter of Exposure, and
// so does this one for raised Exposure. Following it 1:1 kept the sliders'
// tones where they were before Exposure: at +2 EV a midtone of the result
// read as a deep shadow, so Contrast −50 lifted it by 7 L* (Camera Raw:
// −0.5) and Blacks +50 the midtones by 8 L* (Camera Raw: 4). Lowered
// Exposure keeps the 1:1 black: there Contrast and Blacks were within
// about 1 L* of Camera Raw, a quarter made Contrast −100 0.4 L* worse and
// turned Shadows −100's tones over at the base's soft toe (GPU test
// `camera_raw_tone_sliders_keep_tones_in_order`; notes: benchmark-results/
// slide1-2026-12-15, tonepost1-2026-12-16).
fn camera_raw_black() -> f32 {
    var ev = adjustments.global.exposure;
    if (camera_raw_scene_black() && ev > 0.0 && tone_sliders_read_exposed_tones()) {
        ev *= mix(CR_SCENE_BLACK_FOLLOW, 1.0, raised_shadows_black);
    }
    return camera_raw_black_at(ev);
}

// Set by the tone stages of version 6 on around Shadows and Blacks' gain
// (`raised_shadows_black_weight` of the pixel's Shadows, 0 elsewhere): a
// raised Shadows' gain keeps the 1:1 black. Camera Raw's raised Shadows
// lifts more after raised Exposure, as the 1:1 black already gives (fitted
// on 20 cameras at Exposure +1); with the quarter Shadows +100 at +2 EV
// lifted a portrait's face by 4.1 L* less than before (the photo gate's
// SHC1 check: 70.6 against 74.7, Camera Raw 80.9) and the 21 SLIDE1 photos'
// bright midtones by 2 L* less (mean error 3.5 → 6.3 L*).
var<private> raised_shadows_black: f32 = 0.0;

// Faded in over Shadows 0 … +SH_V6_FADE as the shared gain's level is:
// switched at once, nudging Shadows above 0 moved Blacks +50's midtones by
// about 4 L* at +2 EV.
fn raised_shadows_black_weight(sh: f32) -> f32 {
    let ramp = clamp(sh / SH_V6_FADE, 0.0, 1.0);
    return ramp * ramp;
}

// From tone version 9 (lowered Blacks at the display black point,
// `blacks_v9_active`) the tone sliders read the tones after Exposure:
// the black above and the key of lowered Shadows (`cr_key_offset_at`).
// Versions 4, 5 and 7, whose lowered Blacks is a scene gain, then turned
// tones over with every slider at −100 and Exposure +2 by up to 1.2× the
// limit (`tone_sliders_keep_tones_in_order_at_every_step`), so they keep
// reading the tones before it.
fn tone_sliders_read_exposed_tones() -> bool {
    return adjustments.global.tone_version > 8.5;
}

// `camera_raw_black` following Exposure 1:1 at every Exposure: Highlights'
// anchors (`anchor_v23_level` slots 3 and 4) and Whites keep it. With the
// quarter they moved too: Highlights −100 at +2 EV ringed 15 % more at the
// artefact gate's blue LED wall (rim 14.0 against 12.2), and with Whites
// −50 crossed the rim limit at the sign letters.
fn camera_raw_black_one_to_one() -> f32 {
    return camera_raw_black_at(adjustments.global.exposure);
}

fn camera_raw_black_at(exposure: f32) -> f32 {
    // DNG DefaultBlackRender = None: no black subtraction.
    if (adjustments.global.profile_curve[15].z > 0.5) {
        return 0.0;
    }
    if (adjustments.global.profile_curve[15].w > 1.5) {
        return min(CAMERA_RAW_BLACK_NEUTRAL * exp2(exposure), 0.05);
    }
    return CAMERA_RAW_BLACK;
}

fn camera_raw_black_ramp(x: f32, black: f32) -> f32 {
    let slope = 1.0 / (1.0 - black);
    let radius = min(0.5 * black, 0.0625 / slope);
    if (x <= black - radius) {
        return 0.0;
    }
    if (x >= black + radius) {
        return (x - black) * slope;
    }
    let y = x - (black - radius);
    return slope / (4.0 * radius) * y * y;
}

// renderVersion 10's black point of the base tone: it follows a quarter of
// baseline + Exposure (`CR_SCENE_BLACK_FOLLOW`); 0 without a black.
fn camera_raw_scene_black_level(exposure: f32) -> f32 {
    if (adjustments.global.profile_curve[15].z > 0.5) {
        return 0.0;
    }
    let ev = exposure + adjustments.global.baseline_exposure - CR_SCENE_BLACK_REFERENCE_EV;
    return min(CAMERA_RAW_BLACK_NEUTRAL * exp2(CR_SCENE_BLACK_FOLLOW * ev), 0.05);
}

// renderVersion 10's black ramp: below `CR_SCENE_TOE_SPAN` x black a power
// of the input that meets the straight ramp with its value and slope.
fn camera_raw_scene_black_ramp(x: f32, black: f32) -> f32 {
    if (black <= 0.0) {
        return x;
    }
    let slope = 1.0 / (1.0 - black);
    let top = CR_SCENE_TOE_SPAN * black;
    if (x >= top) {
        return (x - black) * slope;
    }
    if (x <= 0.0) {
        return 0.0;
    }
    return slope * (top - black) * pow(x / top, top / (top - black));
}

// Rawtonic's colour rendition for the neutral look (all RAWs except files
// rendered with their own embedded profile): smooth functions of Oklab hue h
// instead of tables. Log chroma scale and hue turn (degrees) are Fourier
// series up to 3h, the lightness offset (Oklab L / 100) up to 2h; chroma
// also follows lightness a little, and colours near white lose chroma
// towards white. 22 numbers in all, fitted to the colour of Camera Raw's
// default renders of 135 public raw.pixls.us files and checked on the other
// 135 (notes: reference/own-base-look.md, 2026-10-10). Near-neutral
// colours keep their place.
const OWN_LOOK_CHROMA = array<f32, 7>(-0.0567, 0.0364, 0.0765, -0.0374, -0.0460, -0.0043, 0.0442);
const OWN_LOOK_TURN = array<f32, 7>(0.1394, -2.1784, 0.7715, 3.7421, 0.8807, 2.1434, -0.9362);
const OWN_LOOK_LIGHT = array<f32, 5>(0.2358, -0.6643, -0.7239, 0.0696, 0.5470);
const OWN_LOOK_CHROMA_BY_LIGHTNESS: f32 = 0.0449;
const OWN_LOOK_HIGHLIGHT_START: f32 = 0.8971;
const OWN_LOOK_HIGHLIGHT_LOSS: f32 = 0.3966;

fn own_look_series(c: ptr<function, array<f32, 7>>, h: f32, harmonics: u32) -> f32 {
    var v = (*c)[0];
    for (var k = 1u; k <= harmonics; k = k + 1u) {
        let a = f32(k) * h;
        v += (*c)[2u * k - 1u] * cos(a) + (*c)[2u * k] * sin(a);
    }
    return v;
}

fn own_colour_look(lab: vec3<f32>, chroma: f32) -> vec3<f32> {
    let h = atan2(lab.z, lab.y);
    var chroma_terms = OWN_LOOK_CHROMA;
    var turn_terms = OWN_LOOK_TURN;
    var light_terms = array<f32, 7>(OWN_LOOK_LIGHT[0], OWN_LOOK_LIGHT[1], OWN_LOOK_LIGHT[2], OWN_LOOK_LIGHT[3], OWN_LOOK_LIGHT[4], 0.0, 0.0);
    let amount = smoothstep(0.0, 0.04, chroma);
    let log_scale = own_look_series(&chroma_terms, h, 3u) + OWN_LOOK_CHROMA_BY_LIGHTNESS * (lab.x - 0.6);
    let scale = exp(amount * log_scale) * (1.0 - OWN_LOOK_HIGHLIGHT_LOSS * smoothstep(OWN_LOOK_HIGHLIGHT_START, 1.0, lab.x));
    let angle = h + radians(amount * own_look_series(&turn_terms, h, 3u));
    let light = amount * own_look_series(&light_terms, h, 2u) * 0.01;
    let c = chroma * scale;
    return vec3<f32>(lab.x + light, c * cos(angle), c * sin(angle));
}

// Camera profiles (camera_profile.rs): HSV of linear ProPhoto and the
// DNG SDK's HueSatMap / LookTable lookup. Tables follow the mask layers'
// curve tables in `curve_luts`, HueSatMap first; `dims` = (hue, saturation, value
// divisions, sRGB-encoded value), `base` = entry offset of the table.
const DCP_TABLE_BASE: u32 = 1025u * 33u;

fn dcp_rgb_to_hsv(c: vec3<f32>) -> vec3<f32> {
    let v = max(c.r, max(c.g, c.b));
    let gap = v - min(c.r, min(c.g, c.b));
    if (gap <= 0.0 || v <= 0.0) {
        return vec3<f32>(0.0, 0.0, v);
    }
    var h: f32;
    if (c.r == v) {
        h = (c.g - c.b) / gap;
        if (h < 0.0) { h += 6.0; }
    } else if (c.g == v) {
        h = 2.0 + (c.b - c.r) / gap;
    } else {
        h = 4.0 + (c.r - c.g) / gap;
    }
    return vec3<f32>(h, gap / v, v);
}

fn dcp_hsv_to_rgb(hsv: vec3<f32>) -> vec3<f32> {
    let s = hsv.y;
    let v = hsv.z;
    if (s <= 0.0) {
        return vec3<f32>(v);
    }
    let h = hsv.x - 6.0 * floor(hsv.x / 6.0);
    let i = min(u32(h), 5u);
    let f = h - f32(i);
    let p = v * (1.0 - s);
    let q = v * (1.0 - s * f);
    let t = v * (1.0 - s * (1.0 - f));
    switch (i) {
        case 0u: { return vec3<f32>(v, t, p); }
        case 1u: { return vec3<f32>(q, v, p); }
        case 2u: { return vec3<f32>(p, v, t); }
        case 3u: { return vec3<f32>(p, q, v); }
        case 4u: { return vec3<f32>(t, p, v); }
        default: { return vec3<f32>(v, p, q); }
    }
}

fn dcp_entry(base: u32, dims: vec4<u32>, v: u32, h: u32, s: u32) -> vec3<f32> {
    return curve_luts[DCP_TABLE_BASE + base + (v * dims.x + h) * dims.y + s].xyz;
}

fn dcp_srgb_encode(v: f32) -> f32 {
    if (v <= 0.0031308) { return v * 12.92; }
    return 1.055 * pow(v, 1.0 / 2.4) - 0.055;
}

fn dcp_srgb_decode(v: f32) -> f32 {
    if (v <= 0.04045) { return v / 12.92; }
    return pow((v + 0.055) / 1.055, 2.4);
}

// Mirrors HsvTable::apply.
fn dcp_table(prophoto: vec3<f32>, dims: vec4<u32>, base: u32) -> vec3<f32> {
    let hsv = dcp_rgb_to_hsv(max(prophoto, vec3<f32>(0.0)));
    var h_scaled = 0.0;
    if (dims.x > 1u) {
        h_scaled = hsv.x * f32(dims.x) / 6.0;
    }
    let s_scaled = hsv.y * f32(dims.y - 1u);
    var h0 = u32(h_scaled);
    let s0 = min(u32(s_scaled), dims.y - 2u);
    let h_fract = h_scaled - f32(h0);
    let s_fract = s_scaled - f32(s0);
    var h1 = h0 + 1u;
    if (h0 >= dims.x - 1u) {
        h0 = dims.x - 1u;
        h1 = 0u;
    }
    let srgb_value = dims.w != 0u;
    var v_encoded = min(hsv.z, 1.0);
    if (srgb_value) {
        v_encoded = dcp_srgb_encode(v_encoded);
    }
    var v0 = 0u;
    var v1 = 0u;
    var v_fract = 0.0;
    if (dims.z > 1u) {
        let v_scaled = v_encoded * f32(dims.z - 1u);
        v0 = min(u32(v_scaled), dims.z - 2u);
        v1 = v0 + 1u;
        v_fract = v_scaled - f32(v0);
    }
    let lower = mix(
        mix(dcp_entry(base, dims, v0, h0, s0), dcp_entry(base, dims, v0, h1, s0), h_fract),
        mix(dcp_entry(base, dims, v0, h0, s0 + 1u), dcp_entry(base, dims, v0, h1, s0 + 1u), h_fract),
        s_fract);
    var shift = lower;
    if (dims.z > 1u) {
        let upper = mix(
            mix(dcp_entry(base, dims, v1, h0, s0), dcp_entry(base, dims, v1, h1, s0), h_fract),
            mix(dcp_entry(base, dims, v1, h0, s0 + 1u), dcp_entry(base, dims, v1, h1, s0 + 1u), h_fract),
            s_fract);
        shift = mix(lower, upper, v_fract);
    }
    let h = hsv.x + shift.x * (6.0 / 360.0);
    let s = min(hsv.y * shift.y, 1.0);
    var v = hsv.z * shift.z;
    if (srgb_value && hsv.z <= 1.0) {
        v = dcp_srgb_decode(clamp(v_encoded * shift.z, 0.0, 1.0));
    }
    return dcp_hsv_to_rgb(vec3<f32>(h, s, v));
}

// Camera profile before exposure: its matrix (from the decode's linear
// sRGB), then its HueSatMap on linear ProPhoto.
fn apply_camera_profile(c: vec3<f32>) -> vec3<f32> {
    var rgb = adjustments.global.camera_profile_matrix * c;
    if (adjustments.global.camera_profile.y != 0u && adjustments.global.camera_profile_hue_sat.x != 0u) {
        let pro = dcp_table(srgb_to_prophoto(rgb), adjustments.global.camera_profile_hue_sat, 0u);
        rgb = prophoto_to_srgb(pro);
    }
    return rgb;
}

// renderVersion 25's path to white (engine path_to_white.rs): in the
// neutral look a bright saturated warm colour's middle channel (green, with
// red the largest) moves up to PTW_STRENGTH of the way to the largest as
// the largest nears white, so orange light runs orange → yellow → white
// instead of fading to white at its hue (salmon). It fades in with green's
// position between the smallest and largest channel (PTW_POSITION), so
// pure reds keep their hue; blue is never raised, so reds never turn
// towards magenta; the scene colour's saturation fades it in, so greys
// stay.
const PTW_STRENGTH: f32 = 0.5;
const PTW_FROM: f32 = 0.7;
const PTW_POSITION: vec2<f32> = vec2<f32>(0.15, 0.35);
const PTW_SATURATION: vec2<f32> = vec2<f32>(0.175, 0.7);

fn path_to_white_active() -> bool {
    let flags = adjustments.global.profile_curve[15];
    return flags.y > 1.5 && abs(flags.w - 2.0) < 0.5;
}

fn path_to_white(ramped: vec3<f32>, toned: vec3<f32>, hi: f32, lo: f32, hi_t: f32, lo_t: f32) -> vec3<f32> {
    if (hi <= lo || ramped.r < ramped.g || ramped.g < ramped.b) {
        return toned;
    }
    let position = (ramped.g - lo) / (hi - lo);
    let saturation = (hi - lo) / hi;
    let k = PTW_STRENGTH * smoothstep(PTW_FROM, 1.0, hi_t)
        * smoothstep(PTW_POSITION.x, PTW_POSITION.y, position)
        * smoothstep(PTW_SATURATION.x, PTW_SATURATION.y, saturation);
    let raised = position + (1.0 - position) * k;
    return vec3<f32>(toned.r, lo_t + raised * (hi_t - lo_t), toned.b);
}

fn camera_raw_tonemap(scene: vec3<f32>) -> vec3<f32> {
    return camera_raw_tonemap_at(scene, camera_raw_black(), adjustments.global.exposure);
}

// `camera_raw_tonemap` with the black ramp's black `ramp_black` and the
// base tone's black following Exposure `exposure`: the photo's default
// rendering (`whites_blacks_default`) takes both at Exposure 0.
fn camera_raw_tonemap_at(scene: vec3<f32>, ramp_black: f32, exposure: f32) -> vec3<f32> {
    let p = max(srgb_to_prophoto(scene), vec3<f32>(0.0));
    var ramped = vec3<f32>(camera_raw_black_ramp(p.r, ramp_black), camera_raw_black_ramp(p.g, ramp_black), camera_raw_black_ramp(p.b, ramp_black));
    if (camera_raw_scene_black()) {
        let black = camera_raw_scene_black_level(exposure);
        ramped = vec3<f32>(camera_raw_scene_black_ramp(p.r, black), camera_raw_scene_black_ramp(p.g, black), camera_raw_scene_black_ramp(p.b, black));
    }
    // A camera profile's LookTable acts after exposure, before the curve.
    if (adjustments.global.camera_profile.y != 0u && adjustments.global.camera_profile_look.x != 0u) {
        ramped = dcp_table(ramped, adjustments.global.camera_profile_look, adjustments.global.camera_profile.z);
    }
    // RGB tone: the curve sets the largest and smallest channel; the middle
    // one keeps its relative position, which preserves hue. In the neutral
    // look the largest channel first rolls off above the knee towards a
    // limit just above white instead of clipping at it (Lightroom keeps
    // detail in over-exposed frames that clipped here), and the smallest
    // keeps the ratio Camera Raw's curve gives the two, which clips at
    // white: near-white colours converge on white as Camera Raw's do, and
    // bright saturated ones keep its saturation. Scaling every channel by
    // the roll-off of the largest kept near-white colours tinted (an α7R IV
    // dusk sky turned lavender).
    let hi = max(ramped.r, max(ramped.g, ramped.b));
    let lo = min(ramped.r, min(ramped.g, ramped.b));
    let roll = adjustments.global.profile_curve[15].w > 1.5 && hi > CR_ROLLOFF_KNEE;
    let hi_t = camera_raw_curve(select(hi, cr_rolloff(hi), roll));
    var lo_t = camera_raw_curve(lo);
    if (roll) {
        let scaled = camera_raw_curve(lo * cr_rolloff(hi) / hi);
        let converged = hi_t * lo_t / max(camera_raw_curve(hi), 1e-6);
        lo_t = mix(scaled, converged, CR_ROLLOFF_CONVERGE);
        // toneVersion 11: above the level where version 10 clipped, the
        // smallest channel follows the largest towards white as the tail
        // closes in on it, so bright near-neutral colours keep their
        // gradation instead of holding a fixed tint (which rendered the
        // RAW's top EVs as one flat tone).
        let white_level = cr_rolloff_white_level();
        if (cr_white_tail() && hi > white_level) {
            let room = 1.0 - cr_rolloff(white_level);
            let closed = clamp(1.0 - (1.0 - cr_rolloff(hi)) / room, 0.0, 1.0);
            lo_t = mix(lo_t, hi_t, closed);
        }
    }
    var toned = vec3<f32>(hi_t);
    if (hi > lo) {
        toned = lo_t + (ramped - vec3<f32>(lo)) * ((hi_t - lo_t) / (hi - lo));
    }
    if (PATH_TO_WHITE && path_to_white_active()) {
        toned = path_to_white(ramped, toned, hi, lo, hi_t, lo_t);
    }
    var rgb = prophoto_to_srgb(toned);
    // The saturation lift and blue turn stood in for Adobe Standard's
    // tables on DJI files (flag 0; base_look no longer selects it). A file's own embedded curve (ProRAW,
    // flag 1) renders at its own saturation; neutral colour (flag 2, all
    // other RAWs) skips both.
    let flag = adjustments.global.profile_curve[15].w;
    let saturation = select(CAMERA_RAW_SATURATION, 1.0, flag > 0.5);
    rgb = mix(vec3<f32>(get_luma(rgb)), rgb, saturation);
    rgb = gamut_unit(rgb);
    var lab = linear_srgb_to_oklab(rgb);
    let chroma = length(lab.yz);
    // The neutral look's own colour rendition; a chosen camera profile
    // (flags 4, 5) brings its own.
    if (chroma > 1e-4 && flag > 1.5 && flag < 3.5) {
        lab = own_colour_look(lab, chroma);
        rgb = gamut_unit(oklab_to_linear_srgb(lab));
    }
    if (chroma > 1e-4 && flag < 1.5) {
        let hue = degrees(atan2(lab.z, lab.y));
        let distance = abs(((hue - CAMERA_RAW_BLUE_HUE) % 360.0 + 540.0) % 360.0 - 180.0);
        let weight = (1.0 - smoothstep(0.0, CAMERA_RAW_BLUE_REACH, distance)) * smoothstep(0.0, 0.03, chroma);
        let turn = radians(CAMERA_RAW_BLUE_TURN * weight);
        let c = cos(turn);
        let s = sin(turn);
        lab = vec3<f32>(lab.x, lab.y * c - lab.z * s, lab.y * s + lab.z * c);
        rgb = gamut_unit(oklab_to_linear_srgb(lab));
    }
    return linear_to_display(rgb);
}

fn agx_tonemap(c: vec3<f32>) -> vec3<f32> {
    let x_relative = max(c / 0.18, vec3<f32>(AGX_EPSILON));
    let log_encoded = (log2(x_relative) - AGX_MIN_EV) / AGX_RANGE_EV;
    let mapped = clamp(log_encoded, vec3<f32>(0.0), vec3<f32>(1.0));

    var curved: vec3<f32>;
    curved.r = agx_apply_curve_channel(mapped.r);
    curved.g = agx_apply_curve_channel(mapped.g);
    curved.b = agx_apply_curve_channel(mapped.b);

    let final_color = pow(max(curved, vec3<f32>(0.0)), vec3<f32>(AGX_GAMMA));

    return final_color;
}

fn agx_full_transform(color_in: vec3<f32>) -> vec3<f32> {
    let compressed_color = agx_compress_gamut(color_in);
    let color_in_agx_space = adjustments.global.agx_pipe_to_rendering_matrix * compressed_color;
    let tonemapped_agx = agx_tonemap(color_in_agx_space);
    let final_color = adjustments.global.agx_rendering_to_pipe_matrix * tonemapped_agx;
    return final_color;
}

fn legacy_tonemap(c: vec3<f32>) -> vec3<f32> {
    const a: f32 = 2.51;
    const b: f32 = 0.03;
    const c_const: f32 = 2.43;
    const d: f32 = 0.59;
    const e: f32 = 0.14;

    let x = max(c, vec3<f32>(0.0));

    let numerator = x * (a * x + b);
    let denominator = x * (c_const * x + d) + e;

    let tonemapped = select(vec3<f32>(0.0), numerator / denominator, denominator > vec3<f32>(0.00001));

    return clamp(tonemapped, vec3<f32>(0.0), vec3<f32>(1.0));
}

fn no_tonemap(c: vec3<f32>) -> vec3<f32> {
    return c;
}

fn is_default_curve(points: array<Point, 16>, count: u32) -> bool {
    if (count < 2u) {
        return false;
    }

    var is_identity = true;
    for (var i = 0u; i < count; i = i + 1u) {
        if (abs(points[i].x - points[i].y) > 0.5) {
            is_identity = false;
            break;
        }
    }

    let p0 = points[0];
    let p_last = points[count - 1u];
    let p0_is_origin = abs(p0.x - 0.0) < 0.1 && abs(p0.y - 0.0) < 0.1;
    let p_last_is_end = abs(p_last.x - 255.0) < 0.1 && abs(p_last.y - 255.0) < 0.1;

    return is_identity && p0_is_origin && p_last_is_end;
}

fn apply_all_curves(
    color: vec3<f32>,
    luma_curve: array<Point, 16>, luma_curve_count: u32,
    red_curve: array<Point, 16>, red_curve_count: u32,
    green_curve: array<Point, 16>, green_curve_count: u32,
    blue_curve: array<Point, 16>, blue_curve_count: u32
) -> vec3<f32> {
    var r = apply_curve(color.r, luma_curve, luma_curve_count);
    var g = apply_curve(color.g, luma_curve, luma_curve_count);
    var b = apply_curve(color.b, luma_curve, luma_curve_count);

    if (!is_default_curve(red_curve, red_curve_count)) {
        r = apply_curve(r, red_curve, red_curve_count);
    }
    if (!is_default_curve(green_curve, green_curve_count)) {
        g = apply_curve(g, green_curve, green_curve_count);
    }
    if (!is_default_curve(blue_curve, blue_curve_count)) {
        b = apply_curve(b, blue_curve, blue_curve_count);
    }

    return clamp(vec3<f32>(r, g, b), vec3<f32>(0.0), vec3<f32>(1.0));
}

// The Luminance curve (`curves.luminance`) of layer `layer` (0: the photo),
// after the other curves: the colour's luminance through the curve on its
// sRGB encoding (the axis of the other channels, so grey moves as under the
// RGB curve), the linear colour scaled by the ratio, so its chromaticity —
// saturation and hue — stays, as Capture One's Luma curve keeps them
// (notes: reference/point-curve.md). Display values in and out; the points
// are read from storage, not copied per pixel.
fn luminance_point(layer: u32, index: u32) -> Point {
    if (layer == 0u) {
        return adjustments.global.luminance_curve[index];
    }
    return adjustments.mask_adjustments[layer - 1u].luminance_curve[index];
}

fn luminance_curve_value(val: f32, layer: u32, count: u32) -> f32 {
    let x = val * 255.0;
    let first = luminance_point(layer, 0u);
    let last = luminance_point(layer, count - 1u);
    if (x <= first.x) { return first.y / 255.0; }
    if (x >= last.x) { return last.y / 255.0; }
    for (var i = 0u; i < 15u; i = i + 1u) {
        if (i >= count - 1u) { break; }
        let p1 = luminance_point(layer, i);
        let p2 = luminance_point(layer, i + 1u);
        if (x <= p2.x) {
            let p0 = luminance_point(layer, max(1u, i) - 1u);
            let p3 = luminance_point(layer, min(count - 1u, i + 2u));
            let delta_before = (p1.y - p0.y) / max(0.001, p1.x - p0.x);
            let delta_current = (p2.y - p1.y) / max(0.001, p2.x - p1.x);
            let delta_after = (p3.y - p2.y) / max(0.001, p3.x - p2.x);
            var tangent_at_p1: f32;
            var tangent_at_p2: f32;
            if (i == 0u) { tangent_at_p1 = delta_current; } else {
                if (delta_before * delta_current <= 0.0) { tangent_at_p1 = 0.0; } else { tangent_at_p1 = (delta_before + delta_current) / 2.0; }
            }
            if (i + 1u == count - 1u) { tangent_at_p2 = delta_current; } else {
                if (delta_current * delta_after <= 0.0) { tangent_at_p2 = 0.0; } else { tangent_at_p2 = (delta_current + delta_after) / 2.0; }
            }
            if (delta_current != 0.0) {
                let alpha = tangent_at_p1 / delta_current;
                let beta = tangent_at_p2 / delta_current;
                if (alpha * alpha + beta * beta > 9.0) {
                    let tau = 3.0 / sqrt(alpha * alpha + beta * beta);
                    tangent_at_p1 = tangent_at_p1 * tau;
                    tangent_at_p2 = tangent_at_p2 * tau;
                }
            }
            let result_y = interpolate_cubic_hermite(x, p1, p2, tangent_at_p1, tangent_at_p2);
            return clamp(result_y / 255.0, 0.0, 1.0);
        }
    }
    return last.y / 255.0;
}

// The layer's sampled Luminance curve (display frames, flag 1024): the
// target luminance at 1,025 steps of the square root of the luminance (so
// no sRGB powers per pixel), four per word, after the camera tables
// (preview_layers `luminance_lut`, within a quarter 8-bit level).
const LUMINANCE_TABLE_BASE: u32 = DCP_TABLE_BASE + 65536u;
// The base colour table (engine base_colour.rs), after the layers'
// Luminance tables: (Δa*, Δb*) per node of L* 0–100 step 10 and a*, b*
// −96…96 step 8 (gpu_processing.rs `BASE_COLOUR_TABLE_OFFSET`).
const BASE_COLOUR_TABLE_BASE: u32 = LUMINANCE_TABLE_BASE + 257u * 33u;

// The table is on (renderVersion 22) for the neutral RAW look: the Camera
// Raw tone mapper with the built-in curve and neutral colour (flag 2), no
// camera profile.
fn base_colour_active(is_raw: u32) -> bool {
    let flags = adjustments.global.profile_curve[15];
    return is_raw == 1u && adjustments.global.tonemapper_mode >= 2u && flags.y > 0.5 && abs(flags.w - 2.0) < 0.5;
}

fn base_colour_lab_f(t: f32) -> f32 {
    if (t > 0.008856452) {
        return pow(t, 1.0 / 3.0);
    }
    return t * 7.787037 + 16.0 / 116.0;
}

fn base_colour_lab_f_inv(f: f32) -> f32 {
    if (f > 0.20689656) {
        return f * f * f;
    }
    return (f - 16.0 / 116.0) / 7.787037;
}

// Display (signed sRGB) → CIELAB D65, the table's (Δa*, Δb*) with the
// correction faded out below chroma 2 (`FADE_CHROMA`), and back. Colours
// beyond sRGB keep their negative channels.
fn apply_base_colour(display: vec3<f32>) -> vec3<f32> {
    let c = decode_signed(display);
    let x = (0.4124564 * c.r + 0.3575761 * c.g + 0.1804375 * c.b) / 0.95047;
    let y = 0.2126729 * c.r + 0.7151522 * c.g + 0.0721750 * c.b;
    let z = (0.0193339 * c.r + 0.1191920 * c.g + 0.9503041 * c.b) / 1.08883;
    let fx = base_colour_lab_f(x);
    let fy = base_colour_lab_f(y);
    let fz = base_colour_lab_f(z);
    let lab = vec3<f32>(116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz));
    let u = clamp(lab.x / 10.0, 0.0, 10.0 - 1e-4);
    let v = clamp((lab.y + 96.0) / 8.0, 0.0, 24.0 - 1e-4);
    let w = clamp((lab.z + 96.0) / 8.0, 0.0, 24.0 - 1e-4);
    let i = u32(u);
    let j = u32(v);
    let k = u32(w);
    let f = vec3<f32>(u - f32(i), v - f32(j), w - f32(k));
    var d = vec2<f32>(0.0);
    for (var n = 0u; n < 8u; n++) {
        let di = n >> 2u;
        let dj = (n >> 1u) & 1u;
        let dk = n & 1u;
        let weight = select(1.0 - f.x, f.x, di == 1u) * select(1.0 - f.y, f.y, dj == 1u) * select(1.0 - f.z, f.z, dk == 1u);
        d += curve_luts[BASE_COLOUR_TABLE_BASE + ((i + di) * 25u + j + dj) * 25u + k + dk].xy * weight;
    }
    let t = clamp(length(lab.yz) / 2.0, 0.0, 1.0);
    let ab = lab.yz + d * (t * t * (3.0 - 2.0 * t));
    let gy = fy;
    let gx = gy + ab.x / 500.0;
    let gz = gy - ab.y / 200.0;
    let x2 = base_colour_lab_f_inv(gx) * 0.95047;
    let y2 = y;
    let z2 = base_colour_lab_f_inv(gz) * 1.08883;
    let out = vec3<f32>(
        3.2404542 * x2 - 1.5371385 * y2 - 0.4985314 * z2,
        -0.9692660 * x2 + 1.8760108 * y2 + 0.0415560 * z2,
        0.0556434 * x2 - 0.2040259 * y2 + 1.0572252 * z2,
    );
    return encode_signed(out);
}
fn luminance_table_value(value: f32, layer: u32) -> f32 {
    let position = clamp(value, 0.0, 1.0) * 1024.0;
    let index = min(u32(position), 1023u);
    let t = position - f32(index);
    let base = LUMINANCE_TABLE_BASE + layer * 257u;
    let a = curve_luts[base + index / 4u][index % 4u];
    let b = curve_luts[base + (index + 1u) / 4u][(index + 1u) % 4u];
    return mix(a, b, t);
}

fn apply_luminance_curve(display: vec3<f32>, layer: u32, count: u32) -> vec3<f32> {
    let linear = decode_signed(display);
    let y = max(get_luma(linear), 0.0);
    var target_y: f32;
    if (PREPARED_LAYERS && (prepared_layers[layer].flags.x & 1024u) != 0u) {
        // Display frames: the sampled table (flag 1024).
        target_y = luminance_table_value(sqrt(min(y, 1.0)), layer);
    } else {
        // The sRGB curve on the luminance alone (scalar: two powers per
        // pixel). Display frames read the curve's prepared segments (flag
        // 512: the same polynomial, only its rounding differs) where the
        // table fails its check; exports the direct Hermite.
        let encoded = select(1.055 * pow(min(y, 1.0), 1.0 / 2.4) - 0.055, y * 12.92, y <= 0.0031308);
        var curved: f32;
        if (PREPARED_LAYERS && (prepared_layers[layer].flags.x & 512u) != 0u) {
            curved = apply_curve_prepared(encoded, layer, 4u);
        } else {
            curved = luminance_curve_value(encoded, layer, count);
        }
        target_y = select(pow((curved + 0.055) / 1.055, 2.4), curved / 12.92, curved <= 0.04045);
    }
    // The colour scaled by the luminance ratio, at most 4× (as
    // carry_beyond_srgb); the rest of the change is grey, so a lifted black
    // end lifts black, which scaling cannot, and the darks beside it alike.
    let ratio = min(target_y / max(y, 1e-9), 4.0);
    return display_unit(encode_signed(linear * ratio + vec3<f32>(target_y - y * ratio)));
}

// Layer zero is global; the following layers are mask indices plus one. Read
// individual points so curve evaluation does not copy four 16-point arrays (or
// a complete MaskAdjustments value) into each pixel invocation's local memory.
fn curve_point(layer: u32, channel: u32, index: u32) -> Point {
    if (layer == 0u) {
        switch channel {
            case 0u: { return adjustments.global.luma_curve[index]; }
            case 1u: { return adjustments.global.red_curve[index]; }
            case 2u: { return adjustments.global.green_curve[index]; }
            default: { return adjustments.global.blue_curve[index]; }
        }
    }
    switch channel {
        case 0u: { return adjustments.mask_adjustments[layer - 1u].luma_curve[index]; }
        case 1u: { return adjustments.mask_adjustments[layer - 1u].red_curve[index]; }
        case 2u: { return adjustments.mask_adjustments[layer - 1u].green_curve[index]; }
        default: { return adjustments.mask_adjustments[layer - 1u].blue_curve[index]; }
    }
}

fn curve_count(layer: u32, channel: u32) -> u32 {
    if (layer == 0u) {
        switch channel {
            case 0u: { return adjustments.global.luma_curve_count; }
            case 1u: { return adjustments.global.red_curve_count; }
            case 2u: { return adjustments.global.green_curve_count; }
            default: { return adjustments.global.blue_curve_count; }
        }
    }
    switch channel {
        case 0u: { return adjustments.mask_adjustments[layer - 1u].luma_curve_count; }
        case 1u: { return adjustments.mask_adjustments[layer - 1u].red_curve_count; }
        case 2u: { return adjustments.mask_adjustments[layer - 1u].green_curve_count; }
        default: { return adjustments.mask_adjustments[layer - 1u].blue_curve_count; }
    }
}

fn apply_curve_direct(val: f32, layer: u32, channel: u32, count: u32) -> f32 {
    if (count < 2u) { return val; }
    let x = val * 255.0;
    let first = curve_point(layer, channel, 0u);
    let last = curve_point(layer, channel, count - 1u);
    if (x <= first.x) { return first.y / 255.0; }
    if (x >= last.x) { return last.y / 255.0; }
    for (var i = 0u; i < 15u; i = i + 1u) {
        if (i >= count - 1u) { break; }
        let p1 = curve_point(layer, channel, i);
        let p2 = curve_point(layer, channel, i + 1u);
        if (x <= p2.x) {
            let p0 = curve_point(layer, channel, max(1u, i) - 1u);
            let p3 = curve_point(layer, channel, min(count - 1u, i + 2u));
            let delta_before = (p1.y - p0.y) / max(0.001, p1.x - p0.x);
            let delta_current = (p2.y - p1.y) / max(0.001, p2.x - p1.x);
            let delta_after = (p3.y - p2.y) / max(0.001, p3.x - p2.x);
            var tangent_at_p1: f32;
            var tangent_at_p2: f32;
            if (i == 0u) { tangent_at_p1 = delta_current; } else {
                if (delta_before * delta_current <= 0.0) { tangent_at_p1 = 0.0; } else { tangent_at_p1 = (delta_before + delta_current) / 2.0; }
            }
            if (i + 1u == count - 1u) { tangent_at_p2 = delta_current; } else {
                if (delta_current * delta_after <= 0.0) { tangent_at_p2 = 0.0; } else { tangent_at_p2 = (delta_current + delta_after) / 2.0; }
            }
            if (delta_current != 0.0) {
                let alpha = tangent_at_p1 / delta_current;
                let beta = tangent_at_p2 / delta_current;
                if (alpha * alpha + beta * beta > 9.0) {
                    let tau = 3.0 / sqrt(alpha * alpha + beta * beta);
                    tangent_at_p1 = tangent_at_p1 * tau;
                    tangent_at_p2 = tangent_at_p2 * tau;
                }
            }
            let result_y = interpolate_cubic_hermite(x, p1, p2, tangent_at_p1, tangent_at_p2);
            return clamp(result_y / 255.0, 0.0, 1.0);
        }
    }
    return last.y / 255.0;
}

fn is_default_curve_direct(layer: u32, channel: u32, count: u32) -> bool {
    if (count < 2u) {
        return false;
    }
    var is_identity = true;
    for (var i = 0u; i < count; i = i + 1u) {
        let point = curve_point(layer, channel, i);
        if (abs(point.x - point.y) > 0.5) {
            is_identity = false;
            break;
        }
    }
    let p0 = curve_point(layer, channel, 0u);
    let p_last = curve_point(layer, channel, count - 1u);
    let p0_is_origin = abs(p0.x - 0.0) < 0.1 && abs(p0.y - 0.0) < 0.1;
    let p_last_is_end = abs(p_last.x - 255.0) < 0.1 && abs(p_last.y - 255.0) < 0.1;
    return is_identity && p0_is_origin && p_last_is_end;
}

fn apply_all_curves_direct(color: vec3<f32>, layer: u32) -> vec3<f32> {
    let luma_count = curve_count(layer, 0u);
    let red_count = curve_count(layer, 1u);
    let green_count = curve_count(layer, 2u);
    let blue_count = curve_count(layer, 3u);
    var r = apply_curve_direct(color.r, layer, 0u, luma_count);
    var g = apply_curve_direct(color.g, layer, 0u, luma_count);
    var b = apply_curve_direct(color.b, layer, 0u, luma_count);
    if (!is_default_curve_direct(layer, 1u, red_count)) {
        r = apply_curve_direct(r, layer, 1u, red_count);
    }
    if (!is_default_curve_direct(layer, 2u, green_count)) {
        g = apply_curve_direct(g, layer, 2u, green_count);
    }
    if (!is_default_curve_direct(layer, 3u, blue_count)) {
        b = apply_curve_direct(b, layer, 3u, blue_count);
    }
    return clamp(vec3<f32>(r, g, b), vec3<f32>(0.0), vec3<f32>(1.0));
}

// Endpoint and tangent work is invariant across pixels. Preserve the exact
// Hermite polynomial, including duplicate/unsorted knots and endpoint rules.
fn apply_curve_prepared(value: f32, layer: u32, channel: u32) -> f32 {
    let bypass = prepared_layers[layer].curves[channel].bypass;
    if (bypass == 1u) { return value; }
    if (bypass == 2u) { return clamp(value, 0.0, 1.0); }
    let count = prepared_layers[layer].curves[channel].count;
    let ends = prepared_layers[layer].curves[channel].endpoints;
    let x = value * 255.0;
    if (x <= ends.x) { return ends.y / 255.0; }
    if (x >= ends.z) { return ends.w / 255.0; }
    var start = 0u;
    if (count > 4u) {
        let bin = u32(clamp(value * 64.0, 0.0, 63.0));
        let packed_starts = prepared_layers[layer].curves[channel].segment_starts[bin / 4u];
        start = (packed_starts >> ((bin % 4u) * 8u)) & 255u;
    }
    for (var i = start; i + 1u < count; i += 1u) {
        let ends = prepared_layers[layer].curves[channel].segments[i].endpoints;
        if (x <= ends.z) {
            if (ends.z <= ends.x) { return clamp(ends.y / 255.0, 0.0, 1.0); }
            let coefficients = prepared_layers[layer].curves[channel].segments[i].coefficients;
            let t = (x - ends.x) / (ends.z - ends.x);
            let result = ((coefficients.x * t + coefficients.y) * t + coefficients.z) * t + coefficients.w;
            return clamp(result / 255.0, 0.0, 1.0);
        }
    }
    return ends.w / 255.0;
}
// The luma curve applies to all three channels. Locate its segments once and
// evaluate the channels together, sharing uniform storage reads across RGB.
fn apply_luma_prepared(color: vec3<f32>, layer: u32) -> vec3<f32> {
    let bypass = prepared_layers[layer].curves[0].bypass;
    if (bypass == 1u) { return color; }
    if (bypass == 2u) { return clamp(color, vec3<f32>(0.0), vec3<f32>(1.0)); }
    let count = prepared_layers[layer].curves[0].count;
    let endpoints = prepared_layers[layer].curves[0].endpoints;
    let x = color * 255.0;
    var result = select(vec3<f32>(endpoints.w / 255.0), vec3<f32>(endpoints.y / 255.0), x <= vec3<f32>(endpoints.x));
    var pending = (x > vec3<f32>(endpoints.x)) & (x < vec3<f32>(endpoints.z));
    var start = 0u;
    if (count > 4u) {
        let bin = u32(clamp(min(color.r, min(color.g, color.b)) * 64.0, 0.0, 63.0));
        let packed_starts = prepared_layers[layer].curves[0].segment_starts[bin / 4u];
        start = (packed_starts >> ((bin % 4u) * 8u)) & 255u;
    }
    for (var i = start; i + 1u < count && any(pending); i += 1u) {
        let ends = prepared_layers[layer].curves[0].segments[i].endpoints;
        let applies = pending & (x <= vec3<f32>(ends.z));
        if (any(applies)) {
            var curved = vec3<f32>(ends.y / 255.0);
            if (ends.z > ends.x) {
                let c = prepared_layers[layer].curves[0].segments[i].coefficients;
                let t = (x - ends.x) / (ends.z - ends.x);
                curved = (((c.x * t + c.y) * t + c.z) * t + c.w) / 255.0;
            }
            result = select(result, clamp(curved, vec3<f32>(0.0), vec3<f32>(1.0)), applies);
            pending = pending & !applies;
        }
    }
    return result;
}
fn apply_curves_prepared(color: vec3<f32>, layer: u32) -> vec3<f32> {
    let luma = apply_luma_prepared(color, layer);
    let r = luma.r;
    let g = luma.g;
    let b = luma.b;
    return clamp(vec3<f32>(apply_curve_prepared(r, layer, 1u), apply_curve_prepared(g, layer, 2u), apply_curve_prepared(b, layer, 3u)), vec3<f32>(0.0), vec3<f32>(1.0));
}

// Curve inputs are already within [0, 1]; each channel reads its own
// sampled composite of the luma and channel curves (layer 0: the photo's).
fn apply_curve_lut(color: vec3<f32>, layer: u32) -> vec3<f32> {
    let position = clamp(color, vec3<f32>(0.0), vec3<f32>(1.0)) * 1024.0;
    let index = min(vec3<u32>(position), vec3<u32>(1023u));
    let t = position - vec3<f32>(index);
    let base = layer * 1025u;
    let r = mix(curve_luts[base + index.x].x, curve_luts[base + index.x + 1u].x, t.x);
    let g = mix(curve_luts[base + index.y].y, curve_luts[base + index.y + 1u].y, t.y);
    let b = mix(curve_luts[base + index.z].z, curve_luts[base + index.z + 1u].z, t.z);
    return vec3<f32>(r, g, b);
}

// Whether some layer has a step (`preview_layers` flags): a loop over the
// layers in which every layer would skip it is not run at all.
fn any_layer_has(flag: u32) -> bool {
    return !PREPARED_LAYERS || (prepared_layers[0].flags.y & flag) != 0u;
}

// One slider's sum over the layers (0 when no layer sets it): its slot is
// the number of active sliders before it in the header's bit set.
fn layer_sum(param: u32, bits: vec2<u32>, s0: vec4<f32>, s1: vec4<f32>, s2: vec4<f32>, s3: vec4<f32>) -> f32 {
    let word = select(bits.x, bits.y, param >= 32u);
    let bit = 1u << (param % 32u);
    if ((word & bit) == 0u) { return 0.0; }
    let slot = countOneBits(word & (bit - 1u)) + select(0u, countOneBits(bits.x), param >= 32u);
    let v = select(select(s0, s1, slot >= 4u), select(s2, s3, slot >= 12u), slot >= 8u);
    return v[slot % 4u];
}

fn get_mask_influence(mask_index: u32, coords: vec2<u32>) -> f32 {
    return textureLoad(mask_textures, vec2<i32>(coords) - vec2<i32>(adjustments.source_window.xy), i32(mask_index), 0).r;
}

// Where the 3D table is read for `rgb`: through the LUT's shaper when it
// has one, a per-channel curve linear between its entries, mapped from the
// table's domain to the unit cube (engine `lut::Shaper::table_input`).
fn lut_table_input(rgb: vec3<f32>) -> vec3<f32> {
    let count = u32(lut_shaper[0].x);
    if (count == 0u) {
        return rgb;
    }
    let lo = lut_shaper[1].xyz;
    let x = clamp((rgb - lo) / (lut_shaper[2].xyz - lo), vec3<f32>(0.0), vec3<f32>(1.0));
    let position = x * f32(count - 1u);
    let index = min(vec3<u32>(floor(position)), vec3<u32>(count - 2u));
    let f = position - vec3<f32>(index);
    var shaped: vec3<f32>;
    for (var c = 0u; c < 3u; c = c + 1u) {
        let a = lut_shaper[5u + index[c]][c];
        let b = lut_shaper[6u + index[c]][c];
        shaped[c] = a + (b - a) * f[c];
    }
    let table_lo = lut_shaper[3].xyz;
    return clamp((shaped - table_lo) / (lut_shaper[4].xyz - table_lo), vec3<f32>(0.0), vec3<f32>(1.0));
}

fn sample_lut_tetrahedral(uv: vec3<f32>) -> vec3<f32> {
    let dims = vec3<f32>(textureDimensions(lut_texture));
    let size = dims - vec3<f32>(1.0);
    let scaled = clamp(uv, vec3<f32>(0.0), vec3<f32>(1.0)) * size;
    let i_base = floor(scaled);
    let f = scaled - i_base;
    let coord0 = vec3<i32>(i_base);
    let coord1 = min(coord0 + vec3<i32>(1), vec3<i32>(dims) - vec3<i32>(1));
    let c000 = textureLoad(lut_texture, coord0, 0).rgb;
    let c111 = textureLoad(lut_texture, coord1, 0).rgb;

    var res = vec3<f32>(0.0);

    if (f.r > f.g) {
        if (f.g > f.b) {
            let c100 = textureLoad(lut_texture, vec3<i32>(coord1.x, coord0.y, coord0.z), 0).rgb;
            let c110 = textureLoad(lut_texture, vec3<i32>(coord1.x, coord1.y, coord0.z), 0).rgb;

            res = c000 * (1.0 - f.r) +
                  c100 * (f.r - f.g) +
                  c110 * (f.g - f.b) +
                  c111 * (f.b);
        } else if (f.r > f.b) {
            let c100 = textureLoad(lut_texture, vec3<i32>(coord1.x, coord0.y, coord0.z), 0).rgb;
            let c101 = textureLoad(lut_texture, vec3<i32>(coord1.x, coord0.y, coord1.z), 0).rgb;

            res = c000 * (1.0 - f.r) +
                  c100 * (f.r - f.b) +
                  c101 * (f.b - f.g) +
                  c111 * (f.g);
        } else {
            let c001 = textureLoad(lut_texture, vec3<i32>(coord0.x, coord0.y, coord1.z), 0).rgb;
            let c101 = textureLoad(lut_texture, vec3<i32>(coord1.x, coord0.y, coord1.z), 0).rgb;

            res = c000 * (1.0 - f.b) +
                  c001 * (f.b - f.r) +
                  c101 * (f.r - f.g) +
                  c111 * (f.g);
        }
    } else {
        if (f.b > f.g) {
            let c001 = textureLoad(lut_texture, vec3<i32>(coord0.x, coord0.y, coord1.z), 0).rgb;
            let c011 = textureLoad(lut_texture, vec3<i32>(coord0.x, coord1.y, coord1.z), 0).rgb;

            res = c000 * (1.0 - f.b) +
                  c001 * (f.b - f.g) +
                  c011 * (f.g - f.r) +
                  c111 * (f.r);
        } else if (f.b > f.r) {
            let c010 = textureLoad(lut_texture, vec3<i32>(coord0.x, coord1.y, coord0.z), 0).rgb;
            let c011 = textureLoad(lut_texture, vec3<i32>(coord0.x, coord1.y, coord1.z), 0).rgb;

            res = c000 * (1.0 - f.g) +
                  c010 * (f.g - f.b) +
                  c011 * (f.b - f.r) +
                  c111 * (f.r);
        } else {
            let c010 = textureLoad(lut_texture, vec3<i32>(coord0.x, coord1.y, coord0.z), 0).rgb;
            let c110 = textureLoad(lut_texture, vec3<i32>(coord1.x, coord1.y, coord0.z), 0).rgb;

            res = c000 * (1.0 - f.g) +
                  c010 * (f.g - f.r) +
                  c110 * (f.r - f.b) +
                  c111 * (f.b);
        }
    }

    return res;
}

// The LUT at `amount` (0–2) from the colour without it and with it at
// 100 %: a mix up to 1, above it the LUT's change extrapolated and scaled
// down as a whole to stay inside the [0, 1] cube (softly; engine
// `lut::apply_amount` documents and tests the same steps).
fn lut_amount(base: vec3<f32>, lut: vec3<f32>, amount: f32) -> vec3<f32> {
    if (amount <= 1.0) {
        return mix(base, lut, amount);
    }
    let extra = (lut - base) * (amount - 1.0);
    let room = max(select(lut, vec3<f32>(1.0) - lut, extra > vec3<f32>(0.0)), vec3<f32>(0.0));
    let need = abs(extra);
    let ratios = select(vec3<f32>(64.0), min(room / max(need, vec3<f32>(1e-6)), vec3<f32>(64.0)), need > vec3<f32>(1e-6));
    let ratio = min(ratios.x, min(ratios.y, ratios.z));
    let ratio2 = ratio * ratio;
    let scale = ratio / sqrt(sqrt(1.0 + ratio2 * ratio2));
    return lut + extra * scale;
}

// The look's black point where version 9's lowered Blacks (or 16's, 18's)
// no longer darken its input: it acts on the look's colour too.
// From tone version 29 raised Whites and lowered Blacks act on it too
// (`whites_blacks_v29`, with the pixel's change `wb_change`).
fn scene_look_black_point(lut_color: vec3<f32>, t_blacks: f32, is_raw: u32, wb: vec2<f32>, wb_change: vec3<f32>) -> vec3<f32> {
    if (WHITES_BLACKS_V29 && ENABLE_TONE && (wb.x > 0.0 || wb.y > 0.0)) {
        return whites_blacks_v29(display_whites_blacks(lut_color, 0.0, t_blacks, is_raw), wb_change, wb);
    }
    if (ENABLE_TONE && blacks_v9_active(t_blacks, is_raw)) {
        if (BLACKS_V16 && adjustments.global.tone_version > 17.5) {
            return blacks_v18_black_point(lut_color, clamp(-t_blacks * 0.4, 0.0, 2.0));
        } else if (BLACKS_V16 && adjustments.global.tone_version > 15.5) {
            return blacks_v16_black_point(lut_color, clamp(-t_blacks * 0.4, 0.0, 1.0));
        }
        return blacks_v9_black_point(lut_color, clamp(-t_blacks * 0.4, 0.0, 1.0));
    }
    return lut_color;
}

// `lutVersion` 3 (`SCENE_LOOK_FIRST`): a built-in look on a black-and-white
// photo. The photo turns grey with its mix first; the look then reads a
// neutral scene colour that is as much brighter or darker than the pixel's
// scene luminance as the grey is than the colour it came from (linear
// display luminance), so the look's tone sees the brightness the mix chose
// and its colour adds only its own tint to the grey. Blended with the grey
// by Amount as on a colour photo; colour grading follows (the caller).
// Earlier recipes' looks read the scene colour after grading and brought the
// colour back (notes: benchmark-results/bwlut1-2026-12-07).
fn bw_scene_look(display: vec3<f32>, scene: vec3<f32>, t_blacks: f32, is_raw: u32, wb: vec2<f32>, wb_change: vec3<f32>) -> vec3<f32> {
    var grey: vec3<f32>;
    if (adjustments.global.bw_enabled == 1u) {
        grey = apply_black_and_white(display);
    } else {
        grey = apply_black_and_white_v2(display);
    }
    let colour_y = get_luma(display_to_linear(display));
    let grey_y = get_luma(display_to_linear(grey));
    let scene_y = max(get_luma(scene), 0.0);
    // Where the colour is black the grey's own linear value stands in.
    let scene_grey = select(grey_y, scene_y * grey_y / colour_y, colour_y > 1.0e-6);
    // The Classic and AgX looks grade the scene colour before black and
    // white, which drops that grading's tint with or without a look (as
    // before lutVersion 3); the look reads the plain grey there too.
    let look = sample_lut_tetrahedral(lut_table_input(linear_to_vlog(vec3<f32>(scene_grey))));
    return lut_amount(grey, hlsh_v30_apply(scene_look_black_point(look, t_blacks, is_raw, wb, wb_change)), adjustments.global.lut_intensity);
}

// `lutVersion` 4 (`SCENE_LOOK_FIRST`): a built-in look on a colour photo.
// It reads the scene colour as before and is blended by Amount with the
// base look's colour, but where black and white would turn the photo grey,
// so colour grading, vignetting and the layers' grading follow it (the
// caller; Camera Raw's order, as on a black-and-white photo of version 3).
// Earlier recipes' looks came after them and replaced them at Amount 100 %
// (notes: benchmark-results/lookgr1-2026-12-07).
fn colour_scene_look(display: vec3<f32>, scene: vec3<f32>, t_blacks: f32, is_raw: u32, wb: vec2<f32>, wb_change: vec3<f32>) -> vec3<f32> {
    let look = sample_lut_tetrahedral(lut_table_input(linear_to_vlog(scene)));
    return lut_amount(display, hlsh_v30_apply(scene_look_black_point(look, t_blacks, is_raw, wb, wb_change)), adjustments.global.lut_intensity);
}

fn apply_glow_bloom(
    color: vec3<f32>,
    blurred_color_input_space: vec3<f32>,
    amount: f32,
    is_raw: u32,
    exp: f32, bright: f32, con: f32, wh: f32
) -> vec3<f32> {
    if (amount <= 0.0) {
        return color;
    }

    var blurred_linear: vec3<f32>;
    if (is_raw == 1u) {
        blurred_linear = blurred_color_input_space;
    } else {
        blurred_linear = srgb_to_linear(blurred_color_input_space);
    }

    blurred_linear = apply_linear_exposure(blurred_linear, exp);
    blurred_linear = apply_filmic_exposure(blurred_linear, bright);
    if (adjustments.global.tone_version < 5.5) {
        if (TONE_V5) {
            blurred_linear = apply_tonal_adjustments_v5(blurred_linear, blurred_color_input_space, is_raw, 0.0, 0.0, wh, 0.0, exp2(exp));
        }
    } else if (WHITES_V12 && adjustments.global.tone_version > 11.5) {
        blurred_linear = apply_tonal_adjustments_v12(blurred_linear, blurred_color_input_space, 0.0, 0.0, is_raw, 0.0, 0.0, wh, 0.0, exp2(exp));
    } else {
        blurred_linear = apply_tonal_adjustments(blurred_linear, blurred_color_input_space, 0.0, 0.0, is_raw, 0.0, 0.0, wh, 0.0, exp2(exp));
    }

    let linear_luma = get_luma(max(blurred_linear, vec3<f32>(0.0)));

    var perceptual_luma: f32;
    if (linear_luma <= 1.0) {
        perceptual_luma = pow(max(linear_luma, 0.0), 1.0 / 2.2);
    } else {
        perceptual_luma = 1.0 + pow(linear_luma - 1.0, 1.0 / 2.2);
    }

    let luma_cutoff = mix(0.75, 0.08, clamp(amount, 0.0, 1.0));

    let cutoff_fade = smoothstep(
        luma_cutoff,
        luma_cutoff + 0.15,
        perceptual_luma
    );

    let excess = max(perceptual_luma - luma_cutoff, 0.0);

    let falloff_range = 5.5;
    let normalized = excess / falloff_range;

    let bloom_intensity =
        pow(smoothstep(0.0, 1.0, normalized), 0.45);

    var bloom_color: vec3<f32>;
    if (linear_luma > 0.01) {
        let color_ratio = blurred_linear / linear_luma;
        let warm_tint = vec3<f32>(1.03, 1.0, 0.97);
        bloom_color = color_ratio * warm_tint;
    } else {
        bloom_color = vec3<f32>(1.0, 0.99, 0.98);
    }

    let luma_factor = pow(linear_luma, 0.6);

    let black_gate_width = 0.5;
    let black_gate_raw = smoothstep(0.0, black_gate_width, linear_luma);
    let black_gate = pow(black_gate_raw, 0.5);

    bloom_color *= bloom_intensity * luma_factor * cutoff_fade * black_gate;

    let current_luma = get_luma(max(color, vec3<f32>(0.0)));
    let protection = 1.0 - smoothstep(1.0, 2.2, current_luma);

    return color + bloom_color * amount * 3.8 * protection;
}

// Projected light masks, evaluated in photograph coordinates for matching
// full-frame, tiled export and preview. Own analytic patterns, no bitmap assets.
fn relight_segment(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>) -> f32 {
    let ab = b - a;
    return length(p - a - ab * clamp(dot(p - a, ab) / dot(ab, ab), 0.0, 1.0));
}

// One texel of an imported pattern, bilinear and repeating within its slot;
// the image is centred on the pattern origin like the built-in shapes.
fn relight_custom_sample(p: vec2<f32>, origin: vec2<i32>, size: i32) -> f32 {
    let t = fract(p + vec2<f32>(0.5)) * f32(size) - vec2<f32>(0.5);
    let base = vec2<i32>(floor(t));
    let f = t - floor(t);
    let a = (base % size + size) % size;
    let b = (base + vec2<i32>(1) + size) % size;
    let v00 = textureLoad(relight_pattern_texture, origin + a, 0).r;
    let v10 = textureLoad(relight_pattern_texture, origin + vec2<i32>(b.x, a.y), 0).r;
    let v01 = textureLoad(relight_pattern_texture, origin + vec2<i32>(a.x, b.y), 0).r;
    let v11 = textureLoad(relight_pattern_texture, origin + b, 0).r;
    return mix(mix(v00, v10, f.x), mix(v01, v11, f.x), f.y);
}

// Softness widens a small fixed kernel instead of blurring the stored image.
fn relight_custom_pattern(p: vec2<f32>, slot: u32, softness: f32) -> f32 {
    let size = i32(textureDimensions(relight_pattern_texture).x / 2u);
    if (size < 1) { return 1.0; }
    let origin = vec2<i32>(i32(slot % 2u), i32(slot / 2u)) * size;
    let r = softness * 0.05;
    return (relight_custom_sample(p, origin, size) * 2.0
        + relight_custom_sample(p + vec2<f32>(r, 0.0), origin, size)
        + relight_custom_sample(p - vec2<f32>(r, 0.0), origin, size)
        + relight_custom_sample(p + vec2<f32>(0.0, r), origin, size)
        + relight_custom_sample(p - vec2<f32>(0.0, r), origin, size)) / 6.0;
}

fn relight_pattern(p: vec2<f32>, pattern: u32, softness: f32, pixel: f32, slot: u32) -> f32 {
    let edge = max(0.002 + softness * 0.22, pixel);
    let cell = abs(fract(p) - vec2<f32>(0.5));
    switch pattern {
        case 1u: { return 1.0 - smoothstep(0.23 - edge, 0.23 + edge, cell.y); }
        case 2u: {
            let box = 1.0 - smoothstep(0.47 - edge, 0.47 + edge, max(abs(p.x), abs(p.y)));
            let bars = smoothstep(0.025 - edge, 0.025 + edge, min(abs(p.x), abs(p.y)));
            return box * bars;
        }
        case 3u: { return 1.0 - smoothstep(0.15 - edge, 0.15 + edge, abs(p.y)); }
        case 4u: {
            // Smooth multiscale canopy shapes, deterministic at every resolution.
            let canopy = sin(p.x * 17.0 + sin(p.y * 11.0)) * sin(p.y * 19.0 - cos(p.x * 7.0))
                + 0.35 * sin(p.x * 39.0 + p.y * 29.0);
            return smoothstep(-0.12 - edge * 4.0, 0.12 + edge * 4.0, canopy);
        }
        case 5u: { return smoothstep(0.07 - edge, 0.07 + edge, min(cell.x, cell.y)); }
        case 6u: {
            // An original repeated frond silhouette: curved ribs and leaflets.
            let q = fract(p) - vec2<f32>(0.5);
            let rib = q.x - 0.22 * sin(q.y * 3.0);
            let stem = abs(rib);
            let leaflet = abs(fract(q.y * 7.0 + abs(rib) * 2.5) - 0.5);
            let canopy = (1.0 - smoothstep(0.32, 0.46, abs(rib)))
                * (1.0 - smoothstep(0.12 - edge, 0.12 + edge, leaflet));
            return 1.0 - max(canopy, 1.0 - smoothstep(0.015, 0.015 + edge, stem));
        }
        case 7u: {
            let q = fract(p) - vec2<f32>(0.5);
            var d = relight_segment(q, vec2<f32>(-0.1, 0.5), vec2<f32>(0.05, -0.5));
            for (var j = 0; j < 4; j++) {
                let y = -0.35 + f32(j) * 0.22;
                let side = select(-1.0, 1.0, j % 2 == 0);
                d = min(d, relight_segment(q, vec2<f32>(-0.1 * y, y + 0.15), vec2<f32>(side * 0.45, y - 0.2)));
            }
            return smoothstep(0.012, 0.028 + edge, d);
        }
        case 8u: {
            let a = smoothstep(0.25 - edge, 0.25 + edge, cell.x);
            let b = smoothstep(0.25 - edge, 0.25 + edge, cell.y);
            return a + b - 2.0 * a * b;
        }
        case 9u: { return 1.0 - smoothstep(0.22 - edge, 0.22 + edge, length(cell)); }
        case 10u: { return 1.0 - smoothstep(0.07 - edge, 0.07 + edge, cell.y); }
        case 11u: { return 1.0 - smoothstep(0.1 - edge, 0.1 + edge, abs(fract(p.x + p.y) - 0.5)); }
        case 12u: {
            let horizontal = smoothstep(0.12 - edge, 0.12 + edge, cell.y);
            let vertical = smoothstep(0.12 - edge, 0.12 + edge, cell.x);
            let over = step(0.5, fract((floor(p.x) + floor(p.y)) * 0.5));
            return mix(horizontal, vertical, over) * 0.8 + horizontal * vertical * 0.2;
        }
        case 13u: {
            let n = sin(p.x * 37.0 + sin(p.y * 43.0)) * sin(p.y * 31.0 - cos(p.x * 29.0));
            return smoothstep(-0.15 - edge * 3.0, 0.15 + edge * 3.0, n);
        }
        case 14u: {
            let a = abs(fract(p.x + p.y) - 0.5);
            let b = abs(fract(p.x - p.y) - 0.5);
            return smoothstep(0.07 - edge, 0.07 + edge, min(a, b));
        }
        case 15u: { return relight_custom_pattern(p, slot, softness); }
        default: { return 1.0; }
    }
}

// Visibility inside confident facial relief, with bounded work per light.
// Coarse scene silhouettes and missing/off-screen geometry are too uncertain
// for cast shadows. Fine bounded steps cannot jump over narrow nose/eye relief.
// Blended mesh boundaries are not occluders: their height includes coarse scene
// depth and would invent a raised rim around the face.
fn relight_visibility(uv: vec2<f32>, height: f32, direction: vec3<f32>, reach: f32, height_scale: f32, softness: f32, dims: vec2<f32>) -> f32 {
    let receiver = textureSampleLevel(relight_depth_texture, flare_sampler, uv, 0.0).a;
    if (receiver < 0.99) { return 1.0; }
    let resolution = vec2<f32>(textureDimensions(relight_depth_texture));
    let max_step = min(2.0 / min(resolution.x, resolution.y), 1.0 / 512.0);
    var step = min(0.75 / min(resolution.x, resolution.y), max_step);
    var travel = 1.25 / min(resolution.x, resolution.y);
    var visibility = 1.0;
    for (var sample = 0u; sample < 256u; sample++) {
        if (travel >= reach) { break; }
        let q = uv + direction.xy * travel * min(dims.x, dims.y) / dims;
        if (any(q <= vec2<f32>(0.0)) || any(q >= vec2<f32>(1.0))) { break; }
        let surface = textureSampleLevel(relight_depth_texture, flare_sampler, q, 0.0);
        if (surface.a < 0.995) { break; }
        let occluder = surface.z * height_scale;
        let clearance = height + direction.z * travel - occluder;
        let penumbra = 0.0008 + softness * travel * 0.18;
        visibility = min(visibility, smoothstep(-penumbra, penumbra, clearance + 0.001));
        if (visibility <= 0.0) { break; }
        step = min(step * 1.03, max_step);
        travel += step;
    }
    return mix(1.0, visibility, smoothstep(0.99, 1.0, receiver));
}

// Preserve inverse depth through storage and interpolation. Half-float texels
// shift projected patterns even when interpolated in f32. The unfilterable
// f32 camera texture uses explicit loads; legacy filtering stays unchanged.
fn relight_camera_sample(uv: vec2<f32>) -> vec4<f32> {
    let size = vec2<i32>(textureDimensions(relight_camera_texture));
    let pixel = clamp(uv * vec2<f32>(size) - vec2<f32>(0.5), vec2<f32>(0.0), vec2<f32>(size - vec2<i32>(1)));
    let a = vec2<i32>(floor(pixel));
    let b = min(a + vec2<i32>(1), size - vec2<i32>(1));
    let fraction = fract(pixel);
    let top = mix(textureLoad(relight_camera_texture, a, 0), textureLoad(relight_camera_texture, vec2<i32>(b.x, a.y), 0), fraction.x);
    let bottom = mix(textureLoad(relight_camera_texture, vec2<i32>(a.x, b.y), 0), textureLoad(relight_camera_texture, b, 0), fraction.x);
    return mix(top, bottom, fraction.y);
}

// Version-four geometry uses inverse depth and normalized camera intrinsics.
fn relight_position(uv: vec2<f32>, inverse: f32, strength: f32) -> vec3<f32> {
    let c = adjustments.global.relight_camera;
    let g = adjustments.global.relight_geometry;
    let distance = g.x + (1.0 / max(inverse, 0.000001) - g.x) * strength;
    return vec3<f32>((uv - c.zw) * distance / c.xy, g.x - distance) / g.y;
}

fn relight_source(uv: vec2<f32>, distance: f32, strength: f32) -> vec3<f32> {
    let c = adjustments.global.relight_camera;
    let g = adjustments.global.relight_geometry;
    return vec3<f32>((uv - c.zw) * g.x / c.xy / g.y, (g.x - g.z) * strength / g.y + distance);
}

fn relight_camera_normal(uv: vec2<f32>, surface: vec4<f32>, strength: f32) -> vec3<f32> {
    let c = adjustments.global.relight_camera;
    let original_distance = 1.0 / max(surface.z, 0.000001);
    let distance = adjustments.global.relight_geometry.x + (original_distance - adjustments.global.relight_geometry.x) * strength;
    let derivative = surface.xy * strength * original_distance * original_distance / (distance * distance);
    return normalize(vec3<f32>(-c.xy * derivative, 1.0 / distance - dot(derivative, uv - c.zw)));
}

fn relight_camera_visibility(uv: vec2<f32>, origin: vec3<f32>, direction: vec3<f32>, reach: f32, strength: f32, softness: f32) -> f32 {
    let receiver = relight_camera_sample(uv).a;
    if (receiver < 0.99) { return 1.0; }
    let c = adjustments.global.relight_camera;
    let g = adjustments.global.relight_geometry;
    let resolution = vec2<f32>(textureDimensions(relight_camera_texture));
    let depth_ratio = (g.x - origin.z * g.y) / g.x;
    var travel = 1.25 * depth_ratio / min(resolution.x, resolution.y);
    var step = min(0.75 / min(resolution.x, resolution.y), 1.0 / 512.0) * depth_ratio;
    var visibility = 1.0;
    for (var index = 0u; index < 256u; index++) {
        if (travel >= reach) { break; }
        let ray = origin + direction * travel;
        let distance = g.x - ray.z * g.y;
        if (distance <= g.x * 0.0001) { break; }
        let q = ray.xy * g.y * c.xy / distance + c.zw;
        if (any(q <= vec2<f32>(0.0)) || any(q >= vec2<f32>(1.0))) { break; }
        let surface = relight_camera_sample(q);
        if (surface.a < 0.995) { break; }
        let occluder = relight_position(q, surface.z, strength).z;
        let penumbra = 0.0008 + softness * travel * 0.18;
        visibility = min(visibility, smoothstep(-penumbra, penumbra, ray.z - occluder + 0.001));
        if (visibility <= 0.0) { break; }
        let max_step = min(2.0 / min(resolution.x, resolution.y), 1.0 / 512.0) * distance / g.x;
        step = min(step * 1.03, max_step);
        travel += step;
    }
    return mix(1.0, visibility, smoothstep(0.99, 1.0, receiver));
}

// Dielectric skin surface: GGX distribution, separable Smith masking and
// Schlick Fresnel (IOR 1.4 -> F0=1/36). This models an added light's reflection;
// it does not estimate or remove the photograph's original specular highlights.
// Return diffuse energy fraction and reflected radiance for unit illumination.
fn relight_skin(normal: vec3<f32>, light: vec3<f32>, view: vec3<f32>, softness: f32, amount: f32) -> vec2<f32> {
    return relight_skin_lobe(normal, light, view, 0.5 + 0.25 * softness, amount);
}

// Range version 3: skin's own sheen is a narrower lobe. The broad one of
// range 2 lay over the whole face as a grey haze; real skin highlights sit
// on the forehead, nose bridge and cheekbones (notes:
// benchmark-results/rr-relight-realism-2026-11-01).
const RELIGHT_RANGE3_ROUGHNESS: f32 = 0.3;

fn relight_skin_lobe(normal: vec3<f32>, light: vec3<f32>, view: vec3<f32>, roughness: f32, amount: f32) -> vec2<f32> {
    let nl = max(dot(normal, light), 0.0);
    let nv = max(dot(normal, view), 0.0);
    if (amount <= 0.0 || nl <= 0.0 || nv <= 0.0) { return vec2<f32>(1.0, 0.0); }
    let half_vector = normalize(light + view);
    let nh = max(dot(normal, half_vector), 0.0);
    let vh = clamp(dot(half_vector, view), 0.0, 1.0);
    // Broaden the lobe for softer sources; the skin roughness is a modest
    // default, not a recovered material parameter.
    let alpha2 = roughness * roughness * roughness * roughness;
    let denominator = nh * nh * (alpha2 - 1.0) + 1.0;
    let distribution = alpha2 / (3.14159265 * denominator * denominator);
    let masking_v = 2.0 * nv / (nv + sqrt(alpha2 + (1.0 - alpha2) * nv * nv));
    let masking_l = 2.0 * nl / (nl + sqrt(alpha2 + (1.0 - alpha2) * nl * nl));
    let fresnel = (1.0 / 36.0 + (35.0 / 36.0) * pow(1.0 - vh, 5.0)) * amount;
    // The diffuse lighting convention absorbs 1/pi; use the same incident
    // energy here. N.L cancels the microfacet BRDF's denominator.
    let reflected = 3.14159265 * fresnel * distribution * masking_v * masking_l / (4.0 * nv);
    return vec2<f32>(1.0 - fresnel, reflected);
}

struct RelightEnergy {
    diffuse: vec3<f32>,
    reflected: vec3<f32>,
    shadow_ev: f32,
    has_light: bool,
    // The range-4 lights' share of `diffuse` and `reflected` (summed over
    // channels); 1 where no light reaches and every lit light is range 4.
    range4: f32,
}

// The version-five subject atlas (relight_source.rs encode_subject): part 0
// (left) people normal, matte and weight; part 1 (right) skin shine share
// and background reach. Filtering stays inside each half.
fn relight_subject_sample(uv: vec2<f32>, part: f32) -> vec4<f32> {
    let size = vec2<f32>(textureDimensions(relight_depth_texture));
    let half_width = size.x * 0.5;
    let x = clamp(uv.x * half_width, 0.5, half_width - 0.5) + part * half_width;
    return textureSampleLevel(relight_depth_texture, flare_sampler, vec2<f32>(x / size.x, uv.y), 0.0);
}

// Visibility of a background receiver from a light, with the subject as a
// thin card at its median distance (relight_source.rs, version five): the
// ray towards the light reaches the subject's distance at one point; the
// matte there (averaged over a softness-sized disc) is the shadow.
fn relight_subject_shadow(uv: vec2<f32>, reach: f32, direction: vec3<f32>, strength: f32, softness: f32) -> f32 {
    let subject_inverse = adjustments.global.relight_source[3].x;
    if (adjustments.global.relight_source[2].y < 0.5 || subject_inverse <= 0.0 || direction.z <= 0.05) { return 1.0; }
    let c = adjustments.global.relight_camera;
    let g = adjustments.global.relight_geometry;
    // The receiver at the background's depth around the subject (the reach
    // map: (inverse / subject's)², relight_source.rs), not the depth map,
    // which blurs the subject into its surroundings.
    let receiver = relight_position(uv, sqrt(max(reach, 0.0)) * subject_inverse, strength);
    let gap = relight_position(uv, subject_inverse, strength).z - receiver.z;
    if (gap <= 0.0001) { return 1.0; }
    let hit = receiver + direction * (gap / direction.z);
    let distance = g.x - hit.z * g.y;
    if (distance <= g.x * 0.0001) { return 1.0; }
    let q = hit.xy * g.y * c.xy / distance + c.zw;
    // A penumbra grows with the distance between card and receiver.
    let radius = (0.002 + softness * 0.05) * length(q - uv) + 0.001;
    var covered = 0.0;
    for (var k = 0u; k < 8u; k++) {
        let a = f32(k) * 0.7853982;
        let p = q + vec2<f32>(cos(a), sin(a)) * radius;
        if (all(p > vec2<f32>(0.0)) && all(p < vec2<f32>(1.0))) {
            covered += relight_subject_sample(p, 0.0).z;
        }
    }
    if (all(q > vec2<f32>(0.0)) && all(q < vec2<f32>(1.0))) {
        covered += 2.0 * relight_subject_sample(q, 0.0).z;
    }
    return 1.0 - covered / 10.0;
}

fn relight_people_normal(people: vec4<f32>) -> vec3<f32> {
    return vec3<f32>(people.xy, sqrt(max(1.0 - dot(people.xy, people.xy), 0.0)));
}

// The photo's own lighting at a people normal (relight_source.rs: ambient
// plus one wrapped Lambert light), clamped so deep shadows are not lifted beyond
// their signal.
fn relight_source_shading(n: vec3<f32>) -> f32 {
    let c = adjustments.global.relight_source;
    // relight_source.rs WRAP: the photo's own soft terminator.
    let s = c[0].x + c[0].y * max((dot(n, vec3<f32>(c[0].z, c[0].w, c[1].x)) + 0.35) / 1.35, 0.0);
    return clamp(s, RELIGHT_MIN_SHADING, 1.0);
}

// relight_source.rs MIN_SHADING: deeper shadows are not lifted further.
const RELIGHT_MIN_SHADING: f32 = 0.2;
// Range version 2: the terminator wrap at Softness 100 % and the share of
// the light every surface gets at Diffusion 100 % (notes:
// benchmark-results/rl-relight-ux-2026-10-31).
const RELIGHT_RANGE2_WRAP: f32 = 1.2;
const RELIGHT_RANGE2_FILL: f32 = 0.5;
// Range version 2: Face reflections 100 % is a visible sheen (a dielectric
// skin lobe alone stays below one L* step).
const RELIGHT_RANGE2_SHINE: f32 = 12.0;
// Range version 3 (notes: benchmark-results/rr-relight-realism-2026-11-01):
// the lowest shading of the photo's own light a new light is divided by. The
// fit's shadow side holds fill light it does not model (often ambient 0), so
// 0.2 lifted shadow sides fivefold and flattened the face's modelling.
const RELIGHT_RANGE3_MIN_SHADING: f32 = 0.5;
// Range version 3's sheen relative to range 2's, for its narrower lobe.
const RELIGHT_RANGE3_SHINE: f32 = 0.5;
// The band inside the matte's edge, as a share of the short side, where
// people normals turn less sideways: the model's silhouette normals graze
// over a band wider than the true rim and lit it as a bright outline.
const RELIGHT_RANGE3_RIM: f32 = 0.006;
const RELIGHT_RANGE3_RIM_FLATTEN: f32 = 0.65;
// The share of the subject's relief a pattern follows.
const RELIGHT_RANGE3_PATTERN_RELIEF: f32 = 0.6;

// Range version 4 (notes: benchmark-results/rls-relight-side-2026-11-03):
// the most a recipe's lights multiply the photo's own light by, as a soft
// limit. Gains up to 4 (Strength 100) on a face already lit burnt JPEG skin
// to flat orange and clipped RAW skin; the photo's light doubled is a strong
// key that keeps skin texture.
const RELIGHT_RANGE4_MAX_GAIN: f32 = 2.0;
// Range version 4: the level an already-rendered photo's added light rolls
// off towards in each channel, short of white: rolling off towards 1 ran
// skin's red channel into clipping first (flat orange highlights).
const RELIGHT_RANGE4_WHITE: f32 = 0.96;

// Whether every lit light of the recipe has range version 4.
fn relight_range4_only() -> bool {
    if (!RELIGHT_RANGE4) { return false; }
    var any = false;
    for (var i = 0u; i < 4u; i++) {
        if (adjustments.global.relight[i * 5u].w > 0.0) {
            if ((u32(adjustments.global.relight[i * 5u + 3u].y + 0.5) & 512u) == 0u) { return false; }
            any = true;
        }
    }
    return any;
}

// Range version 4's roll-off of a gain above the photo's own light towards
// RELIGHT_RANGE4_MAX_GAIN, one scale for all channels so the light keeps
// its hue.
fn relight_range4_rolloff(gain: vec3<f32>) -> vec3<f32> {
    let peak = max(gain.x, max(gain.y, gain.z));
    let room = RELIGHT_RANGE4_MAX_GAIN - 1.0;
    if (peak <= 1.0) { return gain; }
    return gain * (1.0 + room * (1.0 - exp(-(peak - 1.0) / room))) / peak;
}

// Whether a lit light of the recipe has range version 3 (relight.rs
// RANGE_3_FLAG). The scene-wide range-3 changes follow the lights, not only
// the pipeline: a display variant compiled with RELIGHT_RANGE3 also renders
// older recipes while their own variant compiles.
fn relight_range3_scene() -> bool {
    if (!RELIGHT_RANGE3) { return false; }
    for (var i = 0u; i < 4u; i++) {
        if (adjustments.global.relight[i * 5u].w > 0.0
            && (u32(adjustments.global.relight[i * 5u + 3u].y + 0.5) & 256u) != 0u) {
            return true;
        }
    }
    return false;
}

// A people normal near the matte's edge, turned towards the camera by how
// close the edge is (range version 3).
fn relight_rim_normal(n: vec3<f32>, uv: vec2<f32>, dims: vec2<f32>) -> vec3<f32> {
    let r = RELIGHT_RANGE3_RIM * min(dims.x, dims.y) / dims;
    var interior = 1.0;
    for (var k = 0u; k < 8u; k++) {
        let a = f32(k) * 0.7853982;
        interior = min(interior, relight_subject_sample(uv + vec2<f32>(cos(a), sin(a)) * r, 0.0).z);
    }
    let edge = 1.0 - smoothstep(0.5, 1.0, interior);
    let xy = n.xy * (1.0 - RELIGHT_RANGE3_RIM_FLATTEN * edge);
    return vec3<f32>(xy, sqrt(max(1.0 - dot(xy, xy), 0.0)));
}


fn relight_energy(surface: vec4<f32>, uv: vec2<f32>, coord: vec2<u32>, dims: vec2<f32>, scene_only: bool, people: vec4<f32>, reach_map: f32) -> RelightEnergy {
    var normal = vec3<f32>(0.0, 0.0, 1.0);
    let camera_mode = scene_only || adjustments.global.relight_geometry.w > 0.5;
    let strength = adjustments.global.relight_surface.x;
    let has_depth = scene_only || any(adjustments.global.relight_depth.xy != vec2<u32>(0u)) && (strength > 0.0 || camera_mode);
    let camera_lighting = has_depth && camera_mode;
    var world_position = vec3<f32>(0.0);
    var view = vec3<f32>(0.0, 0.0, 1.0);
    let surface_lighting = scene_only || has_depth && adjustments.global.relight_surface.z > 0.5;
    var depth_value = 0.0;
    var skin = 0.0;
    // Height and its derivatives must use the same physical scale.
    let height_scale = adjustments.global.relight_surface.x * 0.25;
    if (has_depth) {
        let slope = surface.xy * min(dims.x, dims.y) / dims;
        depth_value = surface.z;
        if (surface_lighting && !scene_only) { skin = smoothstep(0.5, 1.0, surface.a) * adjustments.global.relight_surface.w; }
        normal = normalize(vec3<f32>(-slope * height_scale, 1.0));
        if (camera_lighting) {
            world_position = relight_position(uv, surface.z, strength);
            normal = relight_camera_normal(uv, surface, strength);
            view = normalize(vec3<f32>(-(uv - adjustments.global.relight_camera.zw) / adjustments.global.relight_camera.xy, 1.0));
            // Version five: far surfaces (sky, distant land; inverse depth
            // well below the photo's median) have no dependable direction.
            // Light them evenly, as surfaces facing the camera.
            if (!scene_only && adjustments.global.relight_source[2].w > 0.5) {
                var even = 1.0 - smoothstep(0.12, 0.35, surface.z * adjustments.global.relight_geometry.x);
                // Behind a subject (its matte), monocular depth invents relief
                // in bokeh and plain backdrops: light the background evenly.
                if (adjustments.global.relight_source[2].y > 0.5) {
                    even = max(even, 1.0 - people.z);
                }
                normal = normalize(mix(normal, vec3<f32>(0.0, 0.0, 1.0), even));
            }
            // People normals of a version-five subject are finer than the
            // depth's: they carry the light response where people are.
            if (people.w > 0.0) {
                var people_normal = relight_people_normal(people);
                if (relight_range3_scene()) { people_normal = relight_rim_normal(people_normal, uv, dims); }
                normal = normalize(mix(normal, people_normal, people.w));
            }
        }
    }
    // Range version 3: no skin sheen on the eyes (the atlas's eye mask).
    var eyes = 0.0;
    if (relight_range3_scene() && people.z > 0.0) { eyes = relight_subject_sample(uv, 1.0).z; }
    var light_gain = vec3<f32>(0.0);
    var reflected_light = vec3<f32>(0.0);
    var shadow_ev = 0.0;
    var has_light = false;
    var range4_energy = 0.0;
    for (var i = 0u; i < 4u; i++) {
        let color = adjustments.global.relight[i * 5u];
        if (color.w <= 0.0) { continue; }
        has_light = true;
        let placement = adjustments.global.relight[i * 5u + 1u];
        let shape = adjustments.global.relight[i * 5u + 2u];
        let settings = adjustments.global.relight[i * 5u + 3u];
        let controls = adjustments.global.relight[i * 5u + 4u];
        let source_delta = (uv - controls.xy) * dims / min(dims.x, dims.y);
        let delta = (uv - placement.xy) * dims / min(dims.x, dims.y);
        let c = cos(shape.x);
        let s = sin(shape.x);
        // Project onto the inferred height field, so gobo stripes bend over
        // faces/objects instead of remaining a flat overlay. No extra samples.
        var projected = delta;
        if (has_depth) {
            let height = depth_value * height_scale;
            let travel = min(cos(settings.w) / max(sin(settings.w), 0.15), 3.0);
            projected += vec2<f32>(-s, c) * height * travel;
            if (surface_lighting) {
                projected = delta - vec2<f32>(-s, c) * height * travel;
                if (placement.w > 0.5) {
                    let source_z = height_scale + controls.w;
                    projected = delta + source_delta * height / max(source_z - height, 0.05);
                }
            }
        }
        let range3 = RELIGHT_RANGE3 && (u32(settings.y + 0.5) & 256u) != 0u;
        if (camera_lighting) {
            let c_camera = adjustments.global.relight_camera;
            let g_camera = adjustments.global.relight_geometry;
            var pattern_center = (placement.xy - c_camera.zw) * g_camera.x / c_camera.xy / g_camera.y;
            let sun_direction = vec3<f32>(-s * cos(settings.w), c * cos(settings.w), sin(settings.w));
            var position = world_position;
            let subject_inverse = adjustments.global.relight_source[3].x;
            if (range3 && !scene_only && subject_inverse > 0.0) {
                // Range version 3: the pattern's centre is where it lies on
                // the subject, not on the camera's reference plane; a low
                // light moved it off the face by depth × cot(elevation).
                let anchor = relight_position(placement.xy, subject_inverse, strength);
                pattern_center = anchor.xy - sun_direction.xy * anchor.z / max(sun_direction.z, 0.0001);
                if (placement.w > 0.5) {
                    let source = relight_source(controls.xy, controls.w, strength);
                    pattern_center = anchor.xy + (anchor.xy - source.xy) * anchor.z / max(source.z - anchor.z, 0.0001);
                }
            }
            // Range version 3: monocular depth invents relief in plain
            // backdrops, which bent a pattern into waves: behind the subject
            // the pattern falls on a plane at the subject's distance. On the
            // subject, depth blurred towards the background at its silhouette
            // shifted the pattern into bright slivers along the edge: there
            // it stays no farther than that plane.
            if (range3 && !scene_only && subject_inverse > 0.0) {
                let plane = relight_position(uv, subject_inverse, strength);
                // Its relief is damped: monocular depth of hair and foreheads
                // is noisy, and a grazing light turned that noise into swirls.
                let on_subject = mix(plane, relight_position(uv, max(surface.z, subject_inverse), strength), RELIGHT_RANGE3_PATTERN_RELIEF);
                position = mix(plane, on_subject, people.z);
            }
            projected = position.xy - sun_direction.xy * position.z / max(sun_direction.z, 0.0001) - pattern_center;
            if (placement.w > 0.5) {
                let source = relight_source(controls.xy, controls.w, strength);
                projected = position.xy + (position.xy - source.xy) * position.z / max(source.z - position.z, 0.0001) - pattern_center;
            }
        }
        let pc = cos(controls.z);
        let ps = sin(controls.z);
        let p = vec2<f32>(pc * projected.x + ps * projected.y, -ps * projected.x + pc * projected.y) / shape.y;
        let pixel = 1.0 / (min(dims.x, dims.y) * shape.y);
        // Bit 0 inverts the pattern; the bits above name a mask layer + 1.
        let flags = u32(settings.y + 0.5);
        var mask = relight_pattern(p, u32(settings.x), shape.z, pixel, i);
        if ((flags & 1u) != 0u) { mask = 1.0 - mask; }
        let radius = length(source_delta) / placement.z;
        let spot = 1.0 - smoothstep(max(0.0, 0.95 - shape.z * 0.9), 1.0, radius);
        var footprint = select(1.0, spot, placement.w > 0.5);
        if (camera_lighting && placement.w > 0.5) {
            // Cone radius is specified at the reference plane. Its physical
            // footprint expands with distance from the source.
            let source = relight_source(controls.xy, controls.w, strength);
            let gap = source.z - world_position.z;
            let cone_radius = length(world_position.xy - source.xy) * source.z / (max(gap, 0.0001) * placement.z);
            footprint = (1.0 - smoothstep(max(0.0, 0.95 - shape.z * 0.9), 1.0, cone_radius)) * select(0.0, 1.0, gap > 0.0);
        }
        // A light limited to a mask layer acts only where that layer does;
        // a layer missing from this render (one-layer previews) excludes it.
        let mask_slot = (flags >> 1u) & 63u;
        // Range version 2 (relight.rs RANGE_2_FLAG): Softness sets how
        // softly the light turns away over a surface, Diffusion how much of
        // it reaches the side turned away.
        let range2 = (flags & 128u) != 0u;
        if (mask_slot > 0u) {
            if (ENABLE_MASKS && mask_slot <= adjustments.mask_count) {
                footprint *= get_mask_influence(mask_slot - 1u, coord);
            } else {
                footprint = 0.0;
            }
        }
        var response = 1.0;
        var attenuation = 1.0;
        var specular = 0.0;
        if (has_depth) {
            let sun_direction = vec3<f32>(-s * cos(settings.w), c * cos(settings.w), sin(settings.w));
            let spot_direction = normalize(vec3<f32>(-source_delta, sin(settings.w) + depth_value * 0.4));
            var direction = select(sun_direction, spot_direction, placement.w > 0.5);
            response = mix(max(dot(normal, direction), 0.0), 1.0, shape.w);
            if (surface_lighting) {
                var reach = 2.0;
                if (placement.w > 0.5) {
                    // Scene height grows towards the camera. A foreground
                    // surface is closer to the source, not farther from it.
                    let source_z = height_scale + controls.w;
                    let to_light = vec3<f32>(-source_delta, source_z - depth_value * height_scale);
                    let distance2 = max(dot(to_light, to_light), 0.0025);
                    reach = sqrt(distance2);
                    direction = to_light / reach;
                    // Intensity is referenced to one short-side unit. A
                    // finite emitter radius avoids a singular near-field gain.
                    attenuation = 0.36 / (distance2 + 0.01);
                }
                if (camera_lighting && placement.w > 0.5) {
                    let to_light = relight_source(controls.xy, controls.w, strength) - world_position;
                    let distance2 = max(dot(to_light, to_light), 0.0025);
                    reach = sqrt(distance2);
                    direction = to_light / reach;
                    attenuation = 0.36 / (distance2 + 0.01);
                }
                // Skin scatters light under its surface: people (version
                // five) get a soft terminator instead of a cut-out edge.
                if (RELIGHT_RANGE2 && range2) {
                    // A softer (larger) source reaches further around the
                    // surface without dimming the side facing it.
                    let soft = max(shape.z * RELIGHT_RANGE2_WRAP, 0.15 * people.w);
                    response = mix(max(dot(normal, direction) + soft, 0.0) / (1.0 + soft), RELIGHT_RANGE2_FILL, shape.w);
                    var material = relight_skin(normal, direction, view, shape.z, skin);
                    if (range3) {
                        material = relight_skin_lobe(normal, direction, view, RELIGHT_RANGE3_ROUGHNESS + 0.25 * shape.z, skin);
                    }
                    response *= material.x;
                    specular = material.y * RELIGHT_RANGE2_SHINE;
                    if (range3) { specular *= RELIGHT_RANGE3_SHINE * (1.0 - eyes); }
                } else {
                    let wrap = max(shape.w * 0.2, 0.4 * people.w);
                    response = max(dot(normal, direction) + wrap, 0.0) / ((1.0 + wrap) * (1.0 + wrap));
                    let material = relight_skin(normal, direction, view, shape.z, skin);
                    response *= material.x;
                    specular = material.y;
                }
                // Facial cast shadows march the coarse face mesh; against the
                // finer people normals (version five) they cut hard-edged
                // patches (under the nose). People keep their normal shading.
                if (!scene_only && response > 0.0 && settings.z > 0.0 && people.w < 0.5) {
                    var visibility = 1.0;
                    if (camera_lighting) {
                        visibility = relight_camera_visibility(uv, world_position, direction, reach, strength, shape.z);
                    } else {
                        visibility = relight_visibility(uv, depth_value * height_scale, direction, reach, height_scale, shape.z, dims);
                    }
                    let shadow = mix(1.0, mix(visibility, 1.0, shape.w * 0.08), settings.z);
                    response *= shadow;
                    specular *= shadow;
                }
                // The subject's shadow on its background (version five):
                // only the matte occludes, so depth noise casts nothing.
                if (!scene_only && camera_lighting && response > 0.0 && settings.z > 0.0 && people.z < 0.5) {
                    let thrown = relight_subject_shadow(uv, reach_map, direction, strength, shape.z);
                    response *= mix(1.0, thrown, settings.z * (1.0 - shape.w * 0.5));
                }
            }
        }
        let transmission = select(mix(mask, 1.0, shape.w), mix(1.0, mask, settings.z), surface_lighting);
        let illumination = transmission * footprint * response * attenuation;
        light_gain += color.rgb * color.w * illumination;
        reflected_light += color.rgb * color.w * transmission * footprint * attenuation * specular;
        if (RELIGHT_RANGE4 && (flags & 512u) != 0u) {
            range4_energy += dot(color.rgb * color.w * transmission * footprint * attenuation * (response + specular), vec3<f32>(1.0));
        }
        if (!surface_lighting) {
            shadow_ev += (1.0 - mask) * footprint * settings.z * color.w * (1.0 - shape.w);
        }
    }
    var range4 = 0.0;
    if (RELIGHT_RANGE4) {
        let total = dot(light_gain + reflected_light, vec3<f32>(1.0));
        range4 = select(select(0.0, 1.0, relight_range4_only()), clamp(range4_energy / total, 0.0, 1.0), total > 0.0);
    }
    return RelightEnergy(light_gain, reflected_light, shadow_ev, has_light, range4);
}

fn apply_relight(rgb: vec3<f32>, coord: vec2<u32>, dims: vec2<f32>, exposure_gain: f32) -> vec3<f32> {
    let uv = vec2<f32>(coord) / dims;
    let camera_mode = adjustments.global.relight_geometry.w > 0.5;
    let strength = adjustments.global.relight_surface.x;
    let has_depth = any(adjustments.global.relight_depth.xy != vec2<u32>(0u)) && (strength > 0.0 || camera_mode);
    let surface_lighting = has_depth && adjustments.global.relight_surface.z > 0.5;
    let range3_scene = relight_range3_scene();
    var surface = vec4<f32>(0.0);
    if (has_depth) {
        if (camera_mode) { surface = relight_camera_sample(uv); }
        else { surface = textureSampleLevel(relight_depth_texture, flare_sampler, uv, 0.0); }
    }
    // A version-five subject: people normals (xy), matte, normal weight.
    var people = vec4<f32>(0.0);
    var background_reach = 1.0;
    var shine = 0.0;
    // A subject bitmap that could not be loaded leaves the 1×1 placeholder
    // bound: then there is no subject (relight.rs subject_image).
    if (camera_mode && has_depth && adjustments.global.relight_source[2].y > 0.5 && textureDimensions(relight_depth_texture).x > 2u) {
        people = relight_subject_sample(uv, 0.0);
        let intrinsic = relight_subject_sample(uv, 1.0);
        shine = intrinsic.x;
        background_reach = intrinsic.y;
        // Soft matte edges mix the person with the background (hair against
        // sky): only confidently covered pixels take the person's normal and
        // shading, or background light would be divided by the person's.
        // Range version 3 lights the matte's edge as the mix of person and
        // background it is (below), so the person keeps its own normal
        // there; the coarse scene depth's blurred bevel showed as a jagged
        // outline.
        if (!range3_scene) {
            people.w *= smoothstep(0.5, 0.95, people.z);
        }
    }
    var confidence = 0.0;
    var planes: array<vec4<f32>, 4>;
    var weights: array<f32, 4>;
    if (camera_mode && has_depth && strength > 0.0 && surface.a < 0.2) {
        // Tangent planes coincide on a continuous planar surface. Where they
        // disagree, interpolate incident light, never an invented wall joining
        // disconnected depths. Use the original scene grid, before face-atlas
        // upsampling can blend those depths irreversibly.
        let size = vec2<i32>(textureDimensions(relight_scene_texture));
        let pixel = clamp(uv * vec2<f32>(size) - vec2<f32>(0.5), vec2<f32>(0.0), vec2<f32>(size - vec2<i32>(1)));
        let a = vec2<i32>(floor(pixel));
        let b = min(a + vec2<i32>(1), size - vec2<i32>(1));
        let f = fract(pixel);
        let coords = array<vec2<i32>, 4>(a, vec2<i32>(b.x, a.y), vec2<i32>(a.x, b.y), b);
        weights = array<f32, 4>((1.0-f.x)*(1.0-f.y), f.x*(1.0-f.y), (1.0-f.x)*f.y, f.x*f.y);
        var scene_surface = vec4<f32>(0.0);
        var low = 1e10;
        var high = 0.0;
        for (var j = 0u; j < 4u; j++) {
            let tap = textureLoad(relight_scene_texture, coords[j], 0);
            scene_surface += weights[j] * tap;
            let offset = uv - (vec2<f32>(coords[j]) + vec2<f32>(0.5)) / vec2<f32>(size);
            let inverse = max(tap.z + dot(tap.xy, offset), tap.z * 0.1);
            planes[j] = vec4<f32>(tap.xy, inverse, 0.0);
            low = min(low, inverse);
            high = max(high, inverse);
        }
        confidence = smoothstep(0.005, 0.025, (high-low) / max(surface.z, 0.000001)) * (1.0 - smoothstep(0.0, 0.2, surface.a)) * (1.0 - people.w);
        // An evenly lit version-five background has no depth edges to keep.
        if (adjustments.global.relight_source[2].y > 0.5) {
            confidence *= people.z;
        }
        let face_weight = smoothstep(0.0, 0.2, surface.a);
        surface = vec4<f32>(mix(scene_surface.xyz, surface.xyz, face_weight), surface.a);
    }
    let energy = relight_energy(surface, uv, coord, dims, false, people, background_reach);
    var light_gain = energy.diffuse;
    // Range version 4's changes act on the range-4 lights' share of the
    // light here, so an older light keeps its look where a range-4 light
    // added to its recipe does not reach.
    let range4 = energy.range4;
    // Range version 3: a pixel on the matte's edge is part subject, part
    // background; the subject's light alone lit its background share as a
    // bright, hard rim. Its own light is the coverage-weighted mix.
    let mixed_edge = range3_scene && camera_mode && has_depth && energy.has_light
        && adjustments.global.relight_source[3].x > 0.0 && people.z > 0.0 && people.z < 1.0;
    var background_light = RelightEnergy(vec3<f32>(0.0), vec3<f32>(0.0), 0.0, false, 0.0);
    if (mixed_edge) {
        background_light = relight_energy(surface, uv, coord, dims, false, vec4<f32>(0.0), background_reach);
    }
    // Incident radiance must receive the same exposure as the diffuse photo.
    // Otherwise reducing exposure leaves newly added dielectric highlights fixed.
    var reflected_light = energy.reflected * exposure_gain;
    let shadow_ev = energy.shadow_ev;
    let has_light = energy.has_light;
    if (confidence > 0.0 && has_light) {
        var separated = vec3<f32>(0.0);
        for (var j = 0u; j < 4u; j++) {
            separated += weights[j] * relight_energy(planes[j], uv, coord, dims, true, vec4<f32>(0.0), 1.0).diffuse;
        }
        light_gain = mix(light_gain, separated, confidence);
    }
    // A light set up for the subject reaches its background only near it:
    // a wall right behind it, not the sky or a distant backdrop (version
    // five, the analysis's reach map; Original light alone keeps those).
    if (camera_mode && has_depth && adjustments.global.relight_source[3].x > 0.0 && !range3_scene) {
        let reach = mix(1.0, background_reach, 1.0 - people.z);
        light_gain *= reach;
        reflected_light *= reach;
    }
    // New light lights the material, not the already lit photo: divide by
    // the photo's own shading where it is known (I·L/S = A·L).
    if (people.w > 0.0 && adjustments.global.relight_source[2].z > 0.5) {
        var shading = relight_source_shading(relight_people_normal(people));
        // Range version 4: a new light's skin sheen only where the photo's
        // own light shows the skin. In its deep shadows the photo holds no
        // surface detail, and the sheen alone painted a grey, smooth mask.
        if (RELIGHT_RANGE4) {
            reflected_light *= mix(1.0, mix(1.0, smoothstep(RELIGHT_MIN_SHADING, RELIGHT_RANGE3_MIN_SHADING, shading), people.w), range4);
        }
        if (range3_scene) { shading = max(shading, RELIGHT_RANGE3_MIN_SHADING); }
        light_gain /= mix(1.0, shading, people.w);
    }
    if (range3_scene && camera_mode && has_depth && adjustments.global.relight_source[3].x > 0.0) {
        // The subject's share takes the subject's light, the background's
        // its own, reduced by its reach.
        if (mixed_edge) {
            light_gain = mix(background_light.diffuse * background_reach, light_gain, people.z);
            reflected_light = mix(background_light.reflected * exposure_gain * background_reach, reflected_light, people.z);
        } else {
            let reach = mix(1.0, background_reach, 1.0 - people.z);
            light_gain *= reach;
            reflected_light *= reach;
        }
    }
    // Multiplicative illumination preserves photographic texture and black;
    // accumulate lights commutatively so reordering does not change the result.
    var original = select(1.0, adjustments.global.relight_surface.y, has_light);
    // Range version 3: Original light is the subject's own light that the new
    // light replaces. The background keeps its light (a backdrop is lit by
    // its own lights and spill; dimming it cut the subject out as if under a
    // spot) and gets the new light by its reach.
    if (range3_scene && camera_mode && has_depth && adjustments.global.relight_source[3].x > 0.0) {
        var subject = people.z;
        // Range version 4: the face mesh is the person too. A matte that
        // missed a brightly lit cheek kept its light there and cut a hard
        // edge through the face.
        if (RELIGHT_RANGE4) { subject = mix(subject, max(subject, smoothstep(0.0, 0.2, surface.a)), range4); }
        original = mix(1.0, original, subject);
    }
    var gain = (vec3<f32>(original) + light_gain) * exp2(-shadow_ev);
    if (RELIGHT_RANGE4 && range4 > 0.0) {
        // Range version 4: the range-4 lights' gain above the photo's own
        // light rolls off (on top of the older lights' gain, which stays).
        let older = (vec3<f32>(original) + light_gain * (1.0 - range4)) * exp2(-shadow_ev);
        gain = older + relight_range4_rolloff(gain) - relight_range4_rolloff(older);
    }
    // The original light's skin shine goes with the original light. Range
    // version 4 keeps it: on side-lit faces the analysis takes the lit cheek
    // for shine (brighter than its fitted light explains), and removing it
    // left a grey, hard-edged mask there.
    let kept = select(0.0, range4, RELIGHT_RANGE4);
    let photo = rgb * (1.0 - shine * (1.0 - kept) * people.z * (1.0 - original));
    if (adjustments.global.is_raw_image == 0u && has_light) {
        // Already-rendered photos have no scene highlight headroom. Roll off
        // added light continuously, preserving texture instead of clipping it.
        let base = photo * min(gain, vec3<f32>(1.0));
        let extra = photo * max(gain - vec3<f32>(1.0), vec3<f32>(0.0)) + reflected_light;
        // Range version 4: short of white, so no channel clips.
        let white = select(1.0, mix(1.0, RELIGHT_RANGE4_WHITE, range4), RELIGHT_RANGE4);
        let room = max(vec3<f32>(white) - base, vec3<f32>(0.00001));
        if (surface_lighting) {
            // One scale for the added RGB energy: per-channel rolloff would
            // change the light's hue as intensity increases.
            let relative = extra / room;
            let peak = max(relative.x, max(relative.y, relative.z));
            let scale = select(1.0, (1.0 - exp(-peak)) / max(peak, 0.00001), peak > 0.00001);
            return base + extra * scale;
        }
        return base + room * (vec3<f32>(1.0) - exp(-extra / room));
    }
    return photo * gain + reflected_light;
}

fn apply_halation(
    color: vec3<f32>,
    blurred_color_input_space: vec3<f32>,
    amount: f32,
    is_raw: u32,
    exp: f32, bright: f32, con: f32, wh: f32
) -> vec3<f32> {
    if (amount <= 0.0) { return color; }

    var blurred_linear: vec3<f32>;
    if (is_raw == 1u) {
        blurred_linear = blurred_color_input_space;
    } else {
        blurred_linear = srgb_to_linear(blurred_color_input_space);
    }

    blurred_linear = apply_linear_exposure(blurred_linear, exp);
    blurred_linear = apply_filmic_exposure(blurred_linear, bright);
    if (adjustments.global.tone_version < 5.5) {
        if (TONE_V5) {
            blurred_linear = apply_tonal_adjustments_v5(blurred_linear, blurred_color_input_space, is_raw, 0.0, 0.0, wh, 0.0, exp2(exp));
        }
    } else if (WHITES_V12 && adjustments.global.tone_version > 11.5) {
        blurred_linear = apply_tonal_adjustments_v12(blurred_linear, blurred_color_input_space, 0.0, 0.0, is_raw, 0.0, 0.0, wh, 0.0, exp2(exp));
    } else {
        blurred_linear = apply_tonal_adjustments(blurred_linear, blurred_color_input_space, 0.0, 0.0, is_raw, 0.0, 0.0, wh, 0.0, exp2(exp));
    }

    let linear_luma = get_luma(max(blurred_linear, vec3<f32>(0.0)));

    var perceptual_luma: f32;
    if (linear_luma <= 1.0) {
        perceptual_luma = pow(max(linear_luma, 0.0), 1.0 / 2.2);
    } else {
        perceptual_luma = 1.0 + pow(linear_luma - 1.0, 1.0 / 2.2);
    }

    let luma_cutoff = mix(0.85, 0.1, clamp(amount, 0.0, 1.0));

    if (perceptual_luma <= luma_cutoff) { return color; }

    let excess = perceptual_luma - luma_cutoff;
    let range = max(1.5 - luma_cutoff, 0.1);
    let halation_mask = smoothstep(0.0, range * 0.6, excess);

    let halation_core = vec3<f32>(1.0, 0.15, 0.03);
    let halation_fringe = vec3<f32>(1.0, 0.32, 0.10);

    let intensity_blend = smoothstep(0.0, 0.7, halation_mask);
    let halation_tint = mix(halation_fringe, halation_core, intensity_blend);

    let glow_intensity = halation_mask * linear_luma;
    let halation_glow = halation_tint * glow_intensity;

    let color_luma = get_luma(max(color, vec3<f32>(0.0)));
    let desat_strength = halation_mask * 0.12;
    let affected_color = mix(color, vec3<f32>(color_luma), desat_strength);

    let contrast_reduced = mix(vec3<f32>(0.5), affected_color, 1.0 - halation_mask * 0.06);

    return contrast_reduced + halation_glow * amount * 2.5;
}

/// Noise reduction, then sharpening, of the input at one pixel.
// Moiré (Capture One's tool; Lightroom's is a brush setting): colour moiré
// is false colour whose hue swings around neutral from one pattern period
// to the next. On a 5 × 5 grid of the input (step from Pattern), the mean
// relative chroma m and its energy e give the swing 1 − |m| / sqrt(e): about
// 1 for moiré, at most 0.5 for colour edges and thin coloured lines and 0
// for even colour. Where it swings, the chroma moves towards the mean;
// lightness is kept (notes: reference/moire.md).
fn moire_chroma(c: vec3<f32>) -> vec3<f32> {
    let l = max(get_luma(c), 1e-4);
    return c / l - vec3<f32>(1.0);
}

fn apply_moire(color: vec3<f32>, coords_i: vec2<i32>, amount: f32, pattern_step: f32) -> vec3<f32> {
    let detail_scale = select(1.0, adjustments.global.detail_scale, adjustments.global.detail_scale > 0.0);
    let step = max(pattern_step * detail_scale, 0.5);
    let dims = vec2<i32>(input_dims()) - vec2<i32>(1);
    var mean = vec3<f32>(0.0);
    var energy = 0.0;
    var weight = 0.0;
    for (var dy = -2; dy <= 2; dy = dy + 1) {
        for (var dx = -2; dx <= 2; dx = dx + 1) {
            let offset = vec2<f32>(f32(dx), f32(dy)) * step;
            let p = clamp(coords_i + vec2<i32>(round(offset)), vec2<i32>(0), dims);
            let q = moire_chroma(max(load_input(p).rgb, vec3<f32>(0.0)));
            let w = exp(-f32(dx * dx + dy * dy) / 4.5);
            mean += q * w;
            energy += dot(q, q) * w;
            weight += w;
        }
    }
    mean /= weight;
    energy /= weight;
    if (energy < 1e-6) {
        return color;
    }
    let swing = 1.0 - length(mean) / sqrt(energy);
    let w = amount * smoothstep(MOIRE_SWING.x, MOIRE_SWING.y, swing);
    if (w <= 0.0) {
        return color;
    }
    let floored = gamut_floor(color);
    let l = get_luma(max(color, vec3<f32>(0.0)));
    let q = moire_chroma(floored);
    return gamut_floor(vec3<f32>(l) * (vec3<f32>(1.0) + mix(q, mean, w)));
}

const MOIRE_SWING: vec2<f32> = vec2<f32>(0.45, 0.8);

// Diffraction correction (diffraction.rs): an unsharp mask of perceptual
// luminance whose radius (original pixels, `sharpen_falloff.y`) and amount
// (`.z`) follow the Airy disk of the shot's f-number and pixel pitch.
fn apply_diffraction_correction(color: vec3<f32>, coords_i: vec2<i32>, is_raw: u32) -> vec3<f32> {
    let detail_scale = select(1.0, adjustments.global.detail_scale, adjustments.global.detail_scale > 0.0);
    let sigma = adjustments.global.sharpen_falloff.y * detail_scale;
    if (sigma < 0.3) {
        return color;
    }
    let reach = i32(min(ceil(2.0 * sigma), 3.0));
    let dims = vec2<i32>(input_dims()) - vec2<i32>(1);
    var sum = 0.0;
    var weight = 0.0;
    for (var sy = -reach; sy <= reach; sy = sy + 1) {
        for (var sx = -reach; sx <= reach; sx = sx + 1) {
            let w = exp(-f32(sx * sx + sy * sy) / (2.0 * sigma * sigma));
            let c = clamp(coords_i + vec2<i32>(sx, sy), vec2<i32>(0), dims);
            sum += sharpen_perc(load_input(c).rgb, is_raw) * w;
            weight += w;
        }
    }
    let l = sharpen_perc(color, is_raw);
    if (l <= 1e-4) {
        return color;
    }
    // As the sharpening: with noise reduction on, the detail comes from
    // the input and keeps only its share above the noise.
    let detail = sharpen_detail(l, sum / weight, is_raw);
    let l_sharp = max(l + adjustments.global.sharpen_falloff.z * detail, l * 0.5);
    // Like the sharpening: deep shadows and near-white tones are left
    // alone, so noise is not lifted and highlights are not pushed to clip.
    let floor = select(0.03, 0.10, is_raw == 1u);
    let protect = smoothstep(0.0, floor, l) * (1.0 - smoothstep(0.92, 1.0, l));
    let ratio = mix(l, l_sharp, protect) / l;
    if (is_raw == 1u) {
        return color * (ratio * ratio);
    }
    return color * ratio;
}

fn detail_stage(
    initial_linear_rgb: vec3<f32>,
    tile_coord: vec2<u32>,
    absolute_coord_i: vec2<i32>,
    luma_nr: f32,
    color_nr: f32,
    sharpness: f32,
    sharp_thresh: f32,
    scale: f32,
    is_raw: u32,
    moire: vec2<f32>
) -> vec3<f32> {
    var rgb = initial_linear_rgb;
    if (ENABLE_NOISE_REDUCTION) {
        rgb = apply_noise_reduction(rgb, absolute_coord_i, luma_nr, color_nr, scale, is_raw);
    }
    if (moire.x > 0.0) {
        rgb = apply_moire(rgb, absolute_coord_i, moire.x, moire.y);
    }
    if (ENABLE_SHARPEN) {
        let sharpness_blurred = textureLoad(sharpness_blur_texture, tile_coord, 0).rgb;
        let tonal_blurred = textureLoad(tonal_blur_texture, tile_coord, 0).rgb;
        var amount = sharpness;
        let falloff = adjustments.global.sharpen_falloff.x;
        if (falloff > 0.0) {
            // Capture One's Sharpness Falloff: more sharpening towards the
            // corners, where lenses are softer; fitted to its frequency gain
            // (notes: reference/diffraction.md): quadratic in the slider,
            // ×1.44 at a corner at 100.
            let dims = vec2<f32>(input_dims());
            let uv = (vec2<f32>(absolute_coord_i) / dims - 0.5) * 2.0;
            amount *= 1.0 + FALLOFF_GAIN * falloff * falloff * dot(uv, uv);
        }
        let unsharpened = rgb;
        rgb = apply_sharpen(rgb, sharpness_blurred, tonal_blurred, absolute_coord_i, amount, sharp_thresh, is_raw);
        if (SHARPEN_VIEW && rgb.x <= SHARPEN_VIEW_MARK + 0.5) {
            return rgb;
        }
        if (adjustments.global.sharpen_falloff.w >= 6.0 && is_raw == 0u && amount > 0.8) {
            rgb = sharpen_v6_reach(unsharpened, rgb, amount);
        }
    }
    if (adjustments.global.sharpen_falloff.z > 0.0) {
        rgb = apply_diffraction_correction(rgb, absolute_coord_i, is_raw);
    }
    return rgb;
}

/// The input at one pixel, chromatic aberration corrected, in linear light.
fn initial_linear_at(absolute_coord: vec2<u32>, is_raw: u32) -> vec3<f32> {
    let ca_rc = adjustments.global.chromatic_aberration_red_cyan;
    let ca_by = adjustments.global.chromatic_aberration_blue_yellow;
    var color_from_texture = load_input(vec2<i32>(absolute_coord)).rgb;
    if (abs(ca_rc) > 0.000001 || abs(ca_by) > 0.000001) {
        color_from_texture = apply_ca_correction(absolute_coord, ca_rc, ca_by);
    }
    if (is_raw == 0u) {
        return srgb_to_linear(color_from_texture);
    }
    return color_from_texture;
}

/// Fills the detail cache for the render region at the global amounts.
@compute @workgroup_size(8, 8, 1)
fn detail_main(@builtin(global_invocation_id) invocation: vec3<u32>) {
    if (invocation.x >= adjustments.render_region.z || invocation.y >= adjustments.render_region.w) { return; }
    let id = invocation.xy + adjustments.render_region.xy;
    let out_dims = vec2<u32>(textureDimensions(detail_output));
    if (id.x >= out_dims.x || id.y >= out_dims.y) { return; }

    const REFERENCE_DIMENSION: f32 = 1080.0;
    let full_dims = vec2<f32>(input_dims());
    let scale = max(0.1, min(full_dims.x, full_dims.y) / REFERENCE_DIMENSION);
    let absolute_coord = id + vec2<u32>(adjustments.tile_offset_x, adjustments.tile_offset_y);
    let is_raw = adjustments.global.is_raw_image;
    let g = adjustments.global;
    let rgb = detail_stage(
        initial_linear_at(absolute_coord, is_raw), id, vec2<i32>(absolute_coord),
        g.luma_noise_reduction, g.color_noise_reduction, g.sharpness, g.sharpness_threshold,
        scale, is_raw, g.moire.xy
    );
    textureStore(detail_output, id, vec4<f32>(rgb, 1.0));
}

@compute @workgroup_size(8, 8, 1)
fn main(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_id) local: vec3<u32>,
    @builtin(num_workgroups) groups: vec3<u32>
) {
    // Find this workgroup's region; the dispatch rounds the grid up.
    var flat = group.x + group.y * groups.x;
    var region = vec4<u32>(0u);
    var found = false;
    let region_count = render_regions[0].x;
    for (var r = 1u; r <= region_count; r = r + 1u) {
        let candidate = render_regions[r];
        let count = ((candidate.z + 7u) / 8u) * ((candidate.w + 7u) / 8u);
        if (flat < count) {
            region = candidate;
            found = true;
            break;
        }
        flat = flat - count;
    }
    if (!found) { return; }
    let columns = (region.z + 7u) / 8u;
    let invocation = vec2<u32>((flat % columns) * 8u + local.x, (flat / columns) * 8u + local.y);
    if (invocation.x >= region.z || invocation.y >= region.w) { return; }
    // Blurs still include the surrounding halo. Only evaluate the expensive
    // adjustment stack for retained pixels; keep its original tile coordinates.
    let id = vec3<u32>(invocation + region.xy, 0u);
    let out_dims = vec2<u32>(textureDimensions(output_texture));
    if (id.x >= out_dims.x || id.y >= out_dims.y) { return; }

    const REFERENCE_DIMENSION: f32 = 1080.0;
    let full_dims = vec2<f32>(input_dims());
    let current_ref_dim = min(full_dims.x, full_dims.y);
    let scale = max(0.1, current_ref_dim / REFERENCE_DIMENSION);

    let absolute_coord = id.xy + vec2<u32>(adjustments.tile_offset_x, adjustments.tile_offset_y);
    let absolute_coord_i = vec2<i32>(absolute_coord);

    let original_alpha = load_input(vec2<i32>(absolute_coord)).a;
    let is_raw = adjustments.global.is_raw_image;
    let initial_linear_rgb = initial_linear_at(absolute_coord, is_raw);

    var t_exposure = adjustments.global.exposure;
    var t_brightness = adjustments.global.brightness;
    var t_contrast = adjustments.global.contrast;
    var t_highlights = adjustments.global.highlights;
    var t_shadows = adjustments.global.shadows;
    var t_whites = adjustments.global.whites;
    var t_blacks = adjustments.global.blacks;
    var t_saturation = adjustments.global.saturation;
    var t_temperature = adjustments.global.temperature;
    var t_tint = adjustments.global.tint;
    var t_vibrance = adjustments.global.vibrance;
    var t_luma_nr = adjustments.global.luma_noise_reduction;
    var t_color_nr = adjustments.global.color_noise_reduction;
    var t_clarity = adjustments.global.clarity;
    var t_dehaze = adjustments.global.dehaze;
    var t_structure = adjustments.global.structure;
    var t_glow = adjustments.global.glow_amount;
    var t_halation = adjustments.global.halation_amount;
    var t_flare = adjustments.global.flare_amount;
    var t_sharpness = adjustments.global.sharpness;
    var t_sharp_thresh = adjustments.global.sharpness_threshold;
    var t_hue = adjustments.global.hue;
    var t_defringe = 0.0;

    var h0_h = adjustments.global.hsl[0].hue; var h0_s = adjustments.global.hsl[0].saturation; var h0_l = adjustments.global.hsl[0].luminance;
    var h1_h = adjustments.global.hsl[1].hue; var h1_s = adjustments.global.hsl[1].saturation; var h1_l = adjustments.global.hsl[1].luminance;
    var h2_h = adjustments.global.hsl[2].hue; var h2_s = adjustments.global.hsl[2].saturation; var h2_l = adjustments.global.hsl[2].luminance;
    var h3_h = adjustments.global.hsl[3].hue; var h3_s = adjustments.global.hsl[3].saturation; var h3_l = adjustments.global.hsl[3].luminance;
    var h4_h = adjustments.global.hsl[4].hue; var h4_s = adjustments.global.hsl[4].saturation; var h4_l = adjustments.global.hsl[4].luminance;
    var h5_h = adjustments.global.hsl[5].hue; var h5_s = adjustments.global.hsl[5].saturation; var h5_l = adjustments.global.hsl[5].luminance;
    var h6_h = adjustments.global.hsl[6].hue; var h6_s = adjustments.global.hsl[6].saturation; var h6_l = adjustments.global.hsl[6].luminance;
    var h7_h = adjustments.global.hsl[7].hue; var h7_s = adjustments.global.hsl[7].saturation; var h7_l = adjustments.global.hsl[7].luminance;

    var t_moire = adjustments.global.moire.x;
    var t_moire_step = adjustments.global.moire.y;
    // While the masks stay the same, the layers' sums come from one pass
    // (layer_sums.wgsl) instead of a loop over every layer; a layer whose
    // slider is moving is left out of them and added here from the header.
    if (ENABLE_MASKS && LAYER_SUMS) {
        let header = layer_sums[0];
        let bits = bitcast<vec2<u32>>(header.xy);
        let pixels = bitcast<u32>(header.w);
        let vec4_count = (countOneBits(bits.x) + countOneBits(bits.y) + 3u) / 4u;
        let sum_coord = vec2<u32>(vec2<i32>(absolute_coord) - vec2<i32>(adjustments.source_window.xy));
        let sum_pixel = 6u + sum_coord.y * bitcast<u32>(layer_sums[1].x) + sum_coord.x;
        var s0 = layer_sums[sum_pixel];
        var s1 = vec4<f32>(0.0);
        var s2 = vec4<f32>(0.0);
        var s3 = vec4<f32>(0.0);
        if (vec4_count > 1u) { s1 = layer_sums[sum_pixel + pixels]; }
        if (vec4_count > 2u) { s2 = layer_sums[sum_pixel + 2u * pixels]; }
        if (vec4_count > 3u) { s3 = layer_sums[sum_pixel + 3u * pixels]; }
        if (bitcast<u32>(layer_sums[1].z) != 0u) {
            let influence = get_mask_influence(bitcast<u32>(layer_sums[1].y), absolute_coord);
            if (influence > 0.001) {
                s0 += layer_sums[2] * influence;
                s1 += layer_sums[3] * influence;
                s2 += layer_sums[4] * influence;
                s3 += layer_sums[5] * influence;
            }
        }
        t_exposure += layer_sum(0u, bits, s0, s1, s2, s3);
        t_brightness += layer_sum(1u, bits, s0, s1, s2, s3);
        t_contrast += layer_sum(2u, bits, s0, s1, s2, s3);
        t_highlights += layer_sum(3u, bits, s0, s1, s2, s3);
        t_shadows += layer_sum(4u, bits, s0, s1, s2, s3);
        t_whites += layer_sum(5u, bits, s0, s1, s2, s3);
        t_blacks += layer_sum(6u, bits, s0, s1, s2, s3);
        t_saturation += layer_sum(7u, bits, s0, s1, s2, s3);
        t_temperature += layer_sum(8u, bits, s0, s1, s2, s3);
        t_tint += layer_sum(9u, bits, s0, s1, s2, s3);
        t_vibrance += layer_sum(10u, bits, s0, s1, s2, s3);
        t_hue += layer_sum(11u, bits, s0, s1, s2, s3);
        t_luma_nr += layer_sum(12u, bits, s0, s1, s2, s3);
        t_color_nr += layer_sum(13u, bits, s0, s1, s2, s3);
        t_clarity += layer_sum(14u, bits, s0, s1, s2, s3);
        t_dehaze += layer_sum(15u, bits, s0, s1, s2, s3);
        t_structure += layer_sum(16u, bits, s0, s1, s2, s3);
        t_glow += layer_sum(17u, bits, s0, s1, s2, s3);
        t_halation += layer_sum(18u, bits, s0, s1, s2, s3);
        t_flare += layer_sum(19u, bits, s0, s1, s2, s3);
        t_defringe += layer_sum(20u, bits, s0, s1, s2, s3);
        t_sharpness += layer_sum(21u, bits, s0, s1, s2, s3);
        h0_h += layer_sum(22u, bits, s0, s1, s2, s3);
        h0_s += layer_sum(23u, bits, s0, s1, s2, s3);
        h0_l += layer_sum(24u, bits, s0, s1, s2, s3);
        h1_h += layer_sum(25u, bits, s0, s1, s2, s3);
        h1_s += layer_sum(26u, bits, s0, s1, s2, s3);
        h1_l += layer_sum(27u, bits, s0, s1, s2, s3);
        h2_h += layer_sum(28u, bits, s0, s1, s2, s3);
        h2_s += layer_sum(29u, bits, s0, s1, s2, s3);
        h2_l += layer_sum(30u, bits, s0, s1, s2, s3);
        h3_h += layer_sum(31u, bits, s0, s1, s2, s3);
        h3_s += layer_sum(32u, bits, s0, s1, s2, s3);
        h3_l += layer_sum(33u, bits, s0, s1, s2, s3);
        h4_h += layer_sum(34u, bits, s0, s1, s2, s3);
        h4_s += layer_sum(35u, bits, s0, s1, s2, s3);
        h4_l += layer_sum(36u, bits, s0, s1, s2, s3);
        h5_h += layer_sum(37u, bits, s0, s1, s2, s3);
        h5_s += layer_sum(38u, bits, s0, s1, s2, s3);
        h5_l += layer_sum(39u, bits, s0, s1, s2, s3);
        h6_h += layer_sum(40u, bits, s0, s1, s2, s3);
        h6_s += layer_sum(41u, bits, s0, s1, s2, s3);
        h6_l += layer_sum(42u, bits, s0, s1, s2, s3);
        h7_h += layer_sum(43u, bits, s0, s1, s2, s3);
        h7_s += layer_sum(44u, bits, s0, s1, s2, s3);
        h7_l += layer_sum(45u, bits, s0, s1, s2, s3);
    }
    for (var i = 0u; ENABLE_MASKS && !LAYER_SUMS && any_layer_has(1u) && i < adjustments.mask_count; i = i + 1u) {
        if (PREPARED_LAYERS && (prepared_layers[i + 1u].flags.x & 1u) == 0u) { continue; }
        let influence = get_mask_influence(i, absolute_coord);
        if (influence > 0.001) {
            if (PREPARED_LAYERS) {

            t_exposure += adjustments.mask_adjustments[i].exposure * influence;
            t_brightness += adjustments.mask_adjustments[i].brightness * influence;
            t_contrast += adjustments.mask_adjustments[i].contrast * influence;
            t_highlights += adjustments.mask_adjustments[i].highlights * influence;
            t_shadows += adjustments.mask_adjustments[i].shadows * influence;
            t_whites += adjustments.mask_adjustments[i].whites * influence;
            t_blacks += adjustments.mask_adjustments[i].blacks * influence;

            t_saturation += adjustments.mask_adjustments[i].saturation * influence;
            t_temperature += adjustments.mask_adjustments[i].temperature * influence;
            t_tint += adjustments.mask_adjustments[i].tint * influence;
            t_vibrance += adjustments.mask_adjustments[i].vibrance * influence;
            t_hue += adjustments.mask_adjustments[i].hue * influence;

            // Groups a layer leaves at zero add nothing: with many layers
            // the per-pixel sums were most of the frame.
            let layer_flags = prepared_layers[i + 1u].flags.x;
            if ((layer_flags & 64u) != 0u) {
            t_luma_nr += adjustments.mask_adjustments[i].luma_noise_reduction * influence;
            t_color_nr += adjustments.mask_adjustments[i].color_noise_reduction * influence;
            t_clarity += adjustments.mask_adjustments[i].clarity * influence;
            t_dehaze += adjustments.mask_adjustments[i].dehaze * influence;
            t_structure += adjustments.mask_adjustments[i].structure * influence;

            t_glow += adjustments.mask_adjustments[i].glow_amount * influence;
            t_halation += adjustments.mask_adjustments[i].halation_amount * influence;
            t_flare += adjustments.mask_adjustments[i].flare_amount * influence;
            t_defringe += adjustments.mask_adjustments[i].defringe * influence;
            t_sharpness += adjustments.mask_adjustments[i].sharpness * influence;
            t_moire += adjustments.mask_adjustments[i].moire.x * influence;
            if (adjustments.mask_adjustments[i].moire.x > 0.0) { t_moire_step = adjustments.mask_adjustments[i].moire.y; }
            }

            if ((layer_flags & 128u) != 0u) {
            h0_h += adjustments.mask_adjustments[i].hsl[0].hue * influence; h0_s += adjustments.mask_adjustments[i].hsl[0].saturation * influence; h0_l += adjustments.mask_adjustments[i].hsl[0].luminance * influence;
            h1_h += adjustments.mask_adjustments[i].hsl[1].hue * influence; h1_s += adjustments.mask_adjustments[i].hsl[1].saturation * influence; h1_l += adjustments.mask_adjustments[i].hsl[1].luminance * influence;
            h2_h += adjustments.mask_adjustments[i].hsl[2].hue * influence; h2_s += adjustments.mask_adjustments[i].hsl[2].saturation * influence; h2_l += adjustments.mask_adjustments[i].hsl[2].luminance * influence;
            h3_h += adjustments.mask_adjustments[i].hsl[3].hue * influence; h3_s += adjustments.mask_adjustments[i].hsl[3].saturation * influence; h3_l += adjustments.mask_adjustments[i].hsl[3].luminance * influence;
            h4_h += adjustments.mask_adjustments[i].hsl[4].hue * influence; h4_s += adjustments.mask_adjustments[i].hsl[4].saturation * influence; h4_l += adjustments.mask_adjustments[i].hsl[4].luminance * influence;
            h5_h += adjustments.mask_adjustments[i].hsl[5].hue * influence; h5_s += adjustments.mask_adjustments[i].hsl[5].saturation * influence; h5_l += adjustments.mask_adjustments[i].hsl[5].luminance * influence;
            h6_h += adjustments.mask_adjustments[i].hsl[6].hue * influence; h6_s += adjustments.mask_adjustments[i].hsl[6].saturation * influence; h6_l += adjustments.mask_adjustments[i].hsl[6].luminance * influence;
            h7_h += adjustments.mask_adjustments[i].hsl[7].hue * influence; h7_s += adjustments.mask_adjustments[i].hsl[7].saturation * influence; h7_l += adjustments.mask_adjustments[i].hsl[7].luminance * influence;
            }
            } else {
            let m = adjustments.mask_adjustments[i];

            t_exposure += m.exposure * influence;
            t_brightness += m.brightness * influence;
            t_contrast += m.contrast * influence;
            t_highlights += m.highlights * influence;
            t_shadows += m.shadows * influence;
            t_whites += m.whites * influence;
            t_blacks += m.blacks * influence;

            t_saturation += m.saturation * influence;
            t_temperature += m.temperature * influence;
            t_tint += m.tint * influence;
            t_vibrance += m.vibrance * influence;

            t_luma_nr += m.luma_noise_reduction * influence;
            t_color_nr += m.color_noise_reduction * influence;
            t_clarity += m.clarity * influence;
            t_dehaze += m.dehaze * influence;
            t_structure += m.structure * influence;

            t_glow += m.glow_amount * influence;
            t_halation += m.halation_amount * influence;
            t_flare += m.flare_amount * influence;
            t_hue += m.hue * influence;
            t_defringe += m.defringe * influence;
            t_sharpness += m.sharpness * influence;
            t_moire += m.moire.x * influence;
            if (m.moire.x > 0.0) { t_moire_step = m.moire.y; }

            h0_h += m.hsl[0].hue * influence; h0_s += m.hsl[0].saturation * influence; h0_l += m.hsl[0].luminance * influence;
            h1_h += m.hsl[1].hue * influence; h1_s += m.hsl[1].saturation * influence; h1_l += m.hsl[1].luminance * influence;
            h2_h += m.hsl[2].hue * influence; h2_s += m.hsl[2].saturation * influence; h2_l += m.hsl[2].luminance * influence;
            h3_h += m.hsl[3].hue * influence; h3_s += m.hsl[3].saturation * influence; h3_l += m.hsl[3].luminance * influence;
            h4_h += m.hsl[4].hue * influence; h4_s += m.hsl[4].saturation * influence; h4_l += m.hsl[4].luminance * influence;
            h5_h += m.hsl[5].hue * influence; h5_s += m.hsl[5].saturation * influence; h5_l += m.hsl[5].luminance * influence;
            h6_h += m.hsl[6].hue * influence; h6_s += m.hsl[6].saturation * influence; h6_l += m.hsl[6].luminance * influence;
            h7_h += m.hsl[7].hue * influence; h7_s += m.hsl[7].saturation * influence; h7_l += m.hsl[7].luminance * influence;
            }
        }
    }

    // Tone version 29: raised Whites and lowered Blacks (the photo's and its
    // layers') leave the earlier responses (the scene stage's Whites,
    // version 8's white point, version 18's black point) for
    // `whites_blacks_v29` on the look's finished colour (`look_finish`); a
    // phone DNG's defaults, which the engine keeps out of the sliders from
    // that version on (`phone_defaults`), stay with the earlier responses.
    // Glow and Halation read the whole Whites, as before. `wb_default_l`:
    // the channels' L* in the photo's default rendering
    // (`whites_blacks_default_lstar`), set before Clarity.
    var wb_whites = 0.0;
    var wb_blacks = 0.0;
    var wb_change = vec3<f32>(0.0);
    var wb_default_l = vec3<f32>(0.0);
    var wb_sliders = vec2<f32>(0.0);
    // Tone version 30's X reads the colour entering the tone stage
    // (`hlsh_v30_x`), its Z the default L* (`wb_default_l`).
    var hlsh_pre_tone = vec3<f32>(0.0);
    let hlsh_probe = adjustments.global.output_space.w == HLSH_GUARD_PROBE;
    let hlsh = HLSH_V30 && hlsh_v30_on(is_raw) && (t_highlights < 0.0 || t_shadows > 0.0 || hlsh_probe);
    // (`WHITES_BLACKS_V29` here too, so variants without it compile none of it.)
    if (WHITES_BLACKS_V29 && whites_blacks_v29_on(is_raw)) {
        wb_whites = max(t_whites, 0.0);
        wb_blacks = min(t_blacks, 0.0);
        t_whites -= wb_whites;
        t_blacks -= wb_blacks;
        wb_sliders = vec2<f32>(whites_slider_v29(wb_whites), blacks_slider_v29(wb_blacks));
    }
    if (adjustments.global.phone_defaults != 0u) {
        t_whites += PHONE_WHITES;
        t_blacks += PHONE_BLACKS;
    }

    let final_hsl = array<HslColor, 8>(
        HslColor(h0_h, h0_s, h0_l, 0.0), HslColor(h1_h, h1_s, h1_l, 0.0),
        HslColor(h2_h, h2_s, h2_l, 0.0), HslColor(h3_h, h3_s, h3_l, 0.0),
        HslColor(h4_h, h4_s, h4_l, 0.0), HslColor(h5_h, h5_s, h5_l, 0.0),
        HslColor(h6_h, h6_s, h6_l, 0.0), HslColor(h7_h, h7_s, h7_l, 0.0)
    );

    let tonal_blurred = textureLoad(tonal_blur_texture, id.xy, 0).rgb;
    let clarity_blurred = textureLoad(clarity_blur_texture, id.xy, 0).rgb;
    let structure_blurred = textureLoad(structure_blur_texture, id.xy, 0).rgb;

    // The split preview runs Highlights and the base look in separate
    // passes. Both reconstruct the shoulder from the same summed sliders.
    let lifted_ev = select(0.0, max(t_exposure, 0.0), is_raw == 1u && base_look_is_camera_raw());
    // Only replace the compression actually released by lifting the
    // midtones. With no lift, rolling a single bright channel off again
    // changes the hue and can draw a rim on a saturated background.
    var lift_weight = 0.0;
    if (ENABLE_HIGHLIGHTS && HIGHLIGHTS_V14 && adjustments.global.tone_version > 13.5
            && lifted_ev > 0.0 && t_highlights < 0.0) {
        lift_weight = lifted_midtone_weight(hl_v3_shift(true), lifted_ev);
    }
    let shoulder_amount = lift_weight * clamp(-t_highlights / HL_K100, 0.0, 1.0);

    // Layers that change noise reduction or sharpening need their own amounts.
    let cached_detail = adjustments.detail_cache.x != 0u
        && t_luma_nr == adjustments.global.luma_noise_reduction
        && t_color_nr == adjustments.global.color_noise_reduction
        && t_sharpness == adjustments.global.sharpness
        && t_moire == adjustments.global.moire.x;
    var locally_contrasted_rgb: vec3<f32>;
    if (cached_detail) {
        locally_contrasted_rgb = textureLoad(detail_texture, id.xy, 0).rgb;
    } else {
        locally_contrasted_rgb = detail_stage(
            initial_linear_rgb, id.xy, absolute_coord_i,
            t_luma_nr, t_color_nr, t_sharpness, t_sharp_thresh, scale, is_raw,
            vec2<f32>(min(t_moire, 1.0), t_moire_step)
        );
    }

    // The mask view: the Masking factor the sharpening marked (1 where it
    // did not mask); the photo goes on unsharpened for the histogram.
    var sharpen_view_mask = 1.0;
    if (SHARPEN_VIEW && locally_contrasted_rgb.x <= SHARPEN_VIEW_MARK + 0.5) {
        sharpen_view_mask = SHARPEN_VIEW_MARK - locally_contrasted_rgb.x;
        locally_contrasted_rgb = initial_linear_rgb;
    }

    if (adjustments.global.defringe[0].x > 0.0 || adjustments.global.defringe[1].x > 0.0 || t_defringe > 0.0) {
        locally_contrasted_rgb = apply_defringe(locally_contrasted_rgb, absolute_coord_i, t_defringe);
    }

    // Structure works on fine detail (the small blur), Clarity on the medium
    // scale (the large blur), as in Capture One and Lightroom.
    let exposure_gain = exp2(t_exposure);
    if (PRESENCE_V3 && adjustments.global.structure_version == 3u) {
        locally_contrasted_rgb = apply_structure_v3(locally_contrasted_rgb, vec2<i32>(id.xy), scale,
            band_amount(t_structure, STRUCTURE_GAIN_RAISE, STRUCTURE_GAIN_LOWER), exposure_gain);
    } else if (STRUCTURE_V4 && adjustments.global.structure_version >= 4u) {
        locally_contrasted_rgb = apply_structure_v4(locally_contrasted_rgb, absolute_coord_i,
            band_amount(t_structure, STRUCTURE4_GAIN_RAISE, STRUCTURE4_GAIN_LOWER), is_raw, exposure_gain);
    } else {
        locally_contrasted_rgb = apply_band_contrast(locally_contrasted_rgb, clarity_blurred,
            band_amount(t_structure, STRUCTURE_GAIN_RAISE, STRUCTURE_GAIN_LOWER), is_raw, exposure_gain);
    }
    // Tone version 29's default rendering starts here (`whites_blacks_default`),
    // tone version 30's Z too. (The outer condition holds overrides only: the
    // variant builder does not fold `A || (HLSH_V30 && …)` with A decided at
    // run time, which kept this call in every variant.)
    if (WHITES_BLACKS_V29 || HLSH_V30) {
        if ((WHITES_BLACKS_V29 && ENABLE_TONE && (wb_whites > 0.0 || wb_blacks < 0.0)) || hlsh) {
            wb_default_l = whites_blacks_default_lstar(locally_contrasted_rgb, t_temperature, t_tint, is_raw);
        }
    }
    if (PRESENCE_V3 && adjustments.global.clarity_version >= 5u) {
        // Lowered Clarity acts after Exposure instead (`clarity_lower_gain`).
        var clarity5 = t_clarity;
        if (CLARITY_LOWER) {
            clarity5 = max(t_clarity, 0.0);
        }
        locally_contrasted_rgb = apply_band_contrast_log_v5(locally_contrasted_rgb,
            vec2<i32>(id.xy), band_amount(clarity5, CLARITY5_GAIN_RAISE, CLARITY5_GAIN_LOWER), exposure_gain);
    } else if (PRESENCE_V3 && adjustments.global.clarity_version >= 3u) {
        locally_contrasted_rgb = apply_band_contrast_log_v3(locally_contrasted_rgb, vec2<i32>(id.xy), scale,
            band_amount(t_clarity, CLARITY3_GAIN_RAISE, CLARITY2_GAIN_LOWER), exposure_gain);
    } else if (adjustments.global.clarity_version >= 2u) {
        locally_contrasted_rgb = apply_band_contrast_log(locally_contrasted_rgb, vec2<i32>(id.xy), scale,
            band_amount(t_clarity, CLARITY2_GAIN_RAISE, CLARITY2_GAIN_LOWER), exposure_gain);
    } else {
        locally_contrasted_rgb = apply_band_contrast(locally_contrasted_rgb, structure_blurred,
            band_amount(t_clarity, CLARITY_GAIN_RAISE, CLARITY_GAIN_LOWER), is_raw, exposure_gain);
    }
    locally_contrasted_rgb = apply_centre_local_contrast(locally_contrasted_rgb, adjustments.global.centre, absolute_coord_i, clarity_blurred, is_raw);

    // Camera profile and/or Kelvin white balance (camera_profile.rs).
    if (adjustments.global.camera_profile.w != 0u && is_raw != 0u) {
        locally_contrasted_rgb = apply_camera_profile(locally_contrasted_rgb);
    }
    var processed_rgb = apply_linear_exposure(locally_contrasted_rgb, t_exposure);
    if (ENABLE_RELIGHT) {
        processed_rgb = apply_relight(processed_rgb, absolute_coord, full_dims, exposure_gain);
    }

    if (ENABLE_EFFECTS) {
        if (t_glow > 0.0) {
            processed_rgb = apply_glow_bloom(
                processed_rgb, structure_blurred, t_glow, is_raw,
                t_exposure, t_brightness, t_contrast, t_whites + wb_whites
            );
        }
        if (t_halation > 0.0) {
            processed_rgb = apply_halation(
                processed_rgb, clarity_blurred, t_halation, is_raw,
                t_exposure, t_brightness, t_contrast, t_whites + wb_whites
            );
        }
    }
    if (t_flare > 0.0) {
        let uv = vec2<f32>(absolute_coord) / full_dims;
        var flare_color = textureSampleLevel(flare_texture, flare_sampler, uv, 0.0).rgb;
        flare_color *= 1.4;
        flare_color = flare_color * flare_color;
        let linear_luma = get_luma(max(processed_rgb, vec3<f32>(0.0)));
        var perceptual_luma: f32;
        if (linear_luma <= 1.0) {
            perceptual_luma = pow(max(linear_luma, 0.0), 1.0 / 2.2);
        } else {
            perceptual_luma = 1.0 + pow(linear_luma - 1.0, 1.0 / 2.2);
        }
        let protection = 1.0 - smoothstep(0.7, 1.8, perceptual_luma);
        processed_rgb += flare_color * t_flare * protection;
    }
    if (CLARITY_LOWER && t_clarity < 0.0 && adjustments.global.clarity_version >= 5u) {
        processed_rgb *= exp2(clarity_lower_gain(processed_rgb, absolute_coord_i, t_clarity, is_raw));
    }

    var composite_rgb_linear = apply_dehaze(processed_rgb, structure_blurred, is_raw, t_dehaze);
    // The line above stays as it was, so pipelines without DEHAZE_V2 compile
    // the code they always had.
    if (DEHAZE_V2 && adjustments.global.dehaze_version >= 2u && t_dehaze < 0.0) {
        composite_rgb_linear = apply_dehaze_lower_v2(processed_rgb, structure_blurred, is_raw, t_dehaze);
    }
    if (DEHAZE_V3 && adjustments.global.dehaze_version >= 4u) {
        if (t_dehaze < 0.0) {
            composite_rgb_linear = apply_dehaze_lower_v4(processed_rgb, t_dehaze, vec2<i32>(id.xy));
        } else if (t_dehaze > 0.0 && adjustments.global.dehaze_version >= 5u) {
            composite_rgb_linear = apply_dehaze_raise_v5(processed_rgb, structure_blurred, is_raw, t_dehaze,
                get_luma(initial_linear_rgb), vec2<i32>(id.xy));
        } else if (t_dehaze > 0.0) {
            composite_rgb_linear = apply_dehaze_raise_v4(processed_rgb, structure_blurred, is_raw, t_dehaze,
                get_luma(initial_linear_rgb), vec2<i32>(id.xy));
        }
    } else if (DEHAZE_V3 && adjustments.global.dehaze_version >= 3u) {
        if (t_dehaze < 0.0) {
            composite_rgb_linear = apply_dehaze_lower_v3(processed_rgb, structure_blurred, is_raw, t_dehaze);
        } else if (t_dehaze > 0.0) {
            composite_rgb_linear = apply_dehaze_raise_v3(processed_rgb, structure_blurred, is_raw, t_dehaze);
        }
    }
    let temperature_coupled = (adjustments.global.temperature_version & 0xffu) >= 2u;
    let tint_travel = ((adjustments.global.temperature_version >> 8u) & 0xffu) >= 2u;
    if (temperature_coupled || tint_travel) {
        composite_rgb_linear = apply_white_balance_v2(composite_rgb_linear, t_temperature, t_tint, temperature_coupled, tint_travel);
    } else {
        composite_rgb_linear = apply_white_balance(composite_rgb_linear, t_temperature, t_tint);
    }
    composite_rgb_linear = apply_centre_tonal_and_color(composite_rgb_linear, adjustments.global.centre, absolute_coord_i);
    hlsh_pre_tone = composite_rgb_linear;
    if (ENABLE_TONE) {
        var wide_luma = 0.0;
        // The tonal blur the tone stage reads; tone version 25 scales it
        // beside strong edges for raised Blacks (below).
        var tone_blurred = tonal_blurred;
        if (t_shadows > 0.0 && adjustments.global.tone_version > 5.5) {
            wide_luma = shadows_v6_level(id.xy);
        }
        // The lines above stay as they were, so pipelines without
        // SHADOWS_V19 compile the code they always had.
        if (SHADOWS_V19 && t_shadows > 0.0 && adjustments.global.tone_version > 18.5) {
            wide_luma = shadows_v19_level(id.xy);
        }
        // Apart from the lines above, so pipelines without SHADOWS_V27
        // compile the code they always had.
        if (SHADOWS_V27 && t_shadows > 0.0 && adjustments.global.tone_version > 26.5) {
            wide_luma = shadows_v27_level(id.xy);
        }
        var whites_offset = 0.0;
        if (t_whites < 0.0 && adjustments.global.tone_version > 9.5 && base_look_is_camera_raw()) {
            whites_offset = whites_v10_offset(vec2<i32>(id.xy), initial_linear_rgb, scale);
        }
        // Apart from the lines above, so pipelines without WHITES_V22
        // compile the code they always had.
        if (WHITES_V22 && t_whites < 0.0 && adjustments.global.tone_version > 21.5 && base_look_is_camera_raw()) {
            whites_offset = whites_v22_offset(whites_offset);
        }
        // Apart from the lines above, so pipelines without EDGE_LEVEL_V25
        // compile the code they always had.
        if (EDGE_LEVEL_V25 && is_raw == 1u && adjustments.global.tone_version > 24.5 && base_look_is_camera_raw() && (t_blacks > 0.0 || t_whites < 0.0)) {
            let edge_v25 = edge_v25_side(absolute_coord_i, vec2<i32>(id.xy), scale);
            if (t_whites < 0.0 && edge_v25.x < 1.0) {
                let own = edge_v25_log(load_input(absolute_coord_i).rgb);
                whites_offset = mix(own - edge_v25.y, whites_offset, edge_v25.x);
            }
            // Raised Blacks' level is the tonal blur's luminance (the tone
            // stage's `tonal_level`): the blur scaled to the side level, so
            // the stage's functions stay as they are.
            if (t_blacks > 0.0 && edge_v25.x < 1.0) {
                let level = edge_v25_log(tonal_blurred);
                tone_blurred = tonal_blurred * exp2(mix(edge_v25.y, level, edge_v25.x) - level);
            }
        }
        // Version 18 gives the RAW look's black point Blacks amounts beyond
        // version 17's −100 (image_processing.rs `blacks_amount_v18`, for a
        // RAW with the Standard tone mapper, which its base look turns into
        // the Camera Raw look). Should such a RAW render without that look,
        // Blacks' scene gain keeps version 17's reach; AgX and Classic
        // never get the remapped amounts and keep their sum.
        var scene_blacks = t_blacks;
        if (is_raw == 1u && adjustments.global.tone_version > 17.5 && adjustments.global.tonemapper_mode == 2u) {
            scene_blacks = max(t_blacks, -2.5);
        }
        if (SHADOWS_V20 && t_shadows > 0.0 && adjustments.global.tone_version > 19.5) {
            composite_rgb_linear = apply_tonal_adjustments_v20(composite_rgb_linear, tone_blurred, wide_luma, whites_offset, is_raw, t_contrast, t_shadows, t_whites, scene_blacks, exposure_gain);
        } else if (adjustments.global.tone_version < 5.5) {
            if (TONE_V5) {
                composite_rgb_linear = apply_tonal_adjustments_v5(composite_rgb_linear, tonal_blurred, is_raw, t_contrast, t_shadows, t_whites, scene_blacks, exposure_gain);
            }
        } else if (SHADOWS_V13 && adjustments.global.tone_version > 12.5) {
            composite_rgb_linear = apply_tonal_adjustments_v13(composite_rgb_linear, tone_blurred, wide_luma, whites_offset, is_raw, t_contrast, t_shadows, t_whites, scene_blacks, exposure_gain);
        } else if (WHITES_V12 && adjustments.global.tone_version > 11.5) {
            composite_rgb_linear = apply_tonal_adjustments_v12(composite_rgb_linear, tone_blurred, wide_luma, whites_offset, is_raw, t_contrast, t_shadows, t_whites, scene_blacks, exposure_gain);
        } else {
            composite_rgb_linear = apply_tonal_adjustments(composite_rgb_linear, tone_blurred, wide_luma, whites_offset, is_raw, t_contrast, t_shadows, t_whites, scene_blacks, exposure_gain);
        }
    }
    if (ENABLE_HIGHLIGHTS) {
        if (HIGHLIGHTS_V14 && adjustments.global.tone_version > 13.5) {
            composite_rgb_linear = apply_highlights_adjustment_v14(composite_rgb_linear, absolute_coord_i, scale, is_raw, t_highlights, lifted_ev, lift_weight, shoulder_amount);
        } else {
            composite_rgb_linear = apply_highlights_adjustment(composite_rgb_linear, absolute_coord_i, scale, is_raw, t_highlights);
        }
    }
    composite_rgb_linear = apply_color_calibration(composite_rgb_linear, adjustments.global.color_calibration);
    if (adjustments.global.calibration_active.x != 0u) {
        composite_rgb_linear = apply_camera_raw_calibration(composite_rgb_linear);
    }
    // Before the colour controls: tone version 29's change reference.
    let wb_pre_colour = composite_rgb_linear;
    // The colour the mixer selects bands by (`apply_hsl_panel`).
    if (MIXER_PROBES && adjustments.global.output_space.w == MIXER_INPUT_PROBE) {
        textureStore(output_texture, id.xy, mixer_probe_pixel(gamut_floor(composite_rgb_linear)));
        return;
    }
    // Versions 2 and 3 are compiled only where `HSL_V2` is set and run
    // instead of version 1 (version 1 before them cost 2 ms of a display
    // frame). Elsewhere the override is false and version 1 runs as before:
    // behind a test of the recipe's response at run time the compiler
    // changed its rounding (exports of version-1 recipes moved by one level
    // in 0.07 % of values).
    if (HSL_V2 && adjustments.global.hsl[0].response > 0.5) {
        if (adjustments.global.hsl[0].response > 1.5) {
            composite_rgb_linear = apply_hsl_panel_v3(composite_rgb_linear, final_hsl);
        } else {
            composite_rgb_linear = apply_hsl_panel_v2(composite_rgb_linear, final_hsl);
        }
    } else {
        composite_rgb_linear = apply_hsl_panel(composite_rgb_linear, final_hsl, absolute_coord_i);
    }
    composite_rgb_linear = apply_hue_shift(composite_rgb_linear, t_hue);
    if (VIBRANCE_V3 && adjustments.global.vibrance_version >= 3u) {
        composite_rgb_linear = apply_creative_color_v3(composite_rgb_linear, t_saturation, t_vibrance);
    } else if (VIBRANCE_V2 && adjustments.global.vibrance_version >= 2u) {
        composite_rgb_linear = apply_creative_color_v2(composite_rgb_linear, t_saturation, t_vibrance);
    } else {
        composite_rgb_linear = apply_creative_color(composite_rgb_linear, t_saturation, t_vibrance);
    }

    composite_rgb_linear = apply_color_grading(
        composite_rgb_linear,
        adjustments.global.color_grading_shadows,
        adjustments.global.color_grading_midtones,
        adjustments.global.color_grading_highlights,
        adjustments.global.color_grading_global,
        adjustments.global.color_grading_blending,
        adjustments.global.color_grading_balance
    );

    for (var i = 0u; ENABLE_MASKS && any_layer_has(2u) && i < adjustments.mask_count; i = i + 1u) {
        if (PREPARED_LAYERS && (prepared_layers[i + 1u].flags.x & 2u) == 0u) { continue; }
        let influence = get_mask_influence(i, absolute_coord);
        if (influence > 0.001) {
            if (PREPARED_LAYERS) {
            let mask_graded = apply_color_grading(
                composite_rgb_linear,
                adjustments.mask_adjustments[i].color_grading_shadows, adjustments.mask_adjustments[i].color_grading_midtones, adjustments.mask_adjustments[i].color_grading_highlights, adjustments.mask_adjustments[i].color_grading_global, adjustments.mask_adjustments[i].color_grading_blending, adjustments.mask_adjustments[i].color_grading_balance
            );
            composite_rgb_linear = mix(composite_rgb_linear, mask_graded, influence);
            } else {
            let m = adjustments.mask_adjustments[i];
            let mask_graded = apply_color_grading(
                composite_rgb_linear,
                m.color_grading_shadows, m.color_grading_midtones, m.color_grading_highlights, m.color_grading_global, m.color_grading_blending, m.color_grading_balance
            );
            composite_rgb_linear = mix(composite_rgb_linear, mask_graded, influence);
            }
        }
    }

    if (adjustments.global.vignette_amount != 0.0 && adjustments.global.tonemapper_mode < 2u) {
        let full_dims_f = vec2<f32>(input_dims());
        let coord_f = vec2<f32>(absolute_coord);
        let v_amount = adjustments.global.vignette_amount;
        let v_mid = adjustments.global.vignette_midpoint;
        let v_round = 1.0 - adjustments.global.vignette_roundness;
        let v_feather = adjustments.global.vignette_feather * 0.5;
        let aspect = full_dims_f.y / full_dims_f.x;
        let uv_centered = (coord_f / full_dims_f - 0.5) * 2.0;
        let uv_round = sign(uv_centered) * pow(abs(uv_centered), vec2<f32>(v_round, v_round));
        let d = length(uv_round * vec2<f32>(1.0, aspect)) * 0.5;
        let vignette_mask = smoothstep(v_mid - v_feather, v_mid + v_feather, d);
        if (v_amount < 0.0) {
            composite_rgb_linear *= (1.0 + v_amount * vignette_mask);
        } else {
            composite_rgb_linear = mix(composite_rgb_linear, vec3<f32>(1.0), v_amount * vignette_mask);
        }
    }

    var default_tonemapped: vec3<f32>;
    if (adjustments.global.tonemapper_mode == 1u) {
        default_tonemapped = agx_full_transform(composite_rgb_linear);
    } else if (adjustments.global.tonemapper_mode >= 2u && is_raw == 1u) {
        default_tonemapped = camera_raw_tonemap(composite_rgb_linear * exp2(adjustments.global.baseline_exposure));
        default_tonemapped = display_whites_blacks(default_tonemapped, t_whites, t_blacks, is_raw);
    } else if (is_raw == 1u) {
        var srgb_emulated = linear_to_srgb(composite_rgb_linear);
        const BRIGHTNESS_GAMMA: f32 = 1.1;
        srgb_emulated = pow(srgb_emulated, vec3<f32>(1.0 / BRIGHTNESS_GAMMA));
        const CONTRAST_MIX: f32 = 0.75;
        let contrast_curve = srgb_emulated * srgb_emulated * (3.0 - 2.0 * srgb_emulated);
        default_tonemapped = mix(srgb_emulated, contrast_curve, CONTRAST_MIX);
        // The per-channel curve acted on the colour clipped to sRGB;
        // negative channels (colour beyond sRGB) follow its tone change.
        let encoded = encode_signed(gamut_floor(composite_rgb_linear));
        let clipped = clamp(encoded, vec3<f32>(0.0), vec3<f32>(1.0));
        let beyond = select(clipped, encoded, encoded < vec3<f32>(0.0));
        default_tonemapped = carry_beyond_srgb(beyond, clipped, default_tonemapped);
    } else if (adjustments.global.hdr_headroom > 1.0) {
        default_tonemapped = linear_to_display(hdr_source_rolloff(composite_rgb_linear, adjustments.global.hdr_headroom));
    } else {
        default_tonemapped = linear_to_display(composite_rgb_linear);
    }
    default_tonemapped = look_finish(default_tonemapped, is_raw, shoulder_amount, t_clarity, t_dehaze);
    if (adjustments.global.tonemapper_mode >= 2u && is_raw == 1u) {
        // The photo's luminance with tone version 29's Whites and Blacks at
        // 0, for their anchors (`whites_blacks_probe_pixel`).
        if (adjustments.global.output_space.w == WHITES_BLACKS_PROBE) {
            textureStore(output_texture, id.xy, whites_blacks_probe_pixel(default_tonemapped));
            return;
        }
        if (WHITES_BLACKS_V29 && ENABLE_TONE && (wb_whites > 0.0 || wb_blacks < 0.0)) {
            // The colour before the colour controls where they changed it,
            // so only the tone controls count as change.
            var before_colour = whites_blacks_lstar(default_tonemapped);
            if (any(wb_pre_colour != composite_rgb_linear)) {
                before_colour = whites_blacks_lstar(look_finish(display_whites_blacks(
                    camera_raw_tonemap(wb_pre_colour * exp2(adjustments.global.baseline_exposure)),
                    t_whites, t_blacks, is_raw), is_raw, shoulder_amount, t_clarity, t_dehaze));
            }
            wb_change = before_colour - wb_default_l;
            default_tonemapped = whites_blacks_v29(default_tonemapped, wb_change, wb_sliders);
        }
        // Tone version 30's correction, after Whites and Blacks, taken its
        // guard step times; the looks that read the scene colour take the
        // same (`hlsh_v30_apply`). The guard probe stores what the guards
        // read instead.
        if (HLSH_V30 && hlsh) {
            let z = hlsh_v30_z(wb_default_l);
            let u = hlsh_v30_lstar(default_tonemapped);
            let guard = select(1.0, adjustments.highlights_shadows.y, adjustments.highlights_shadows.x > 0.5);
            // The default display of the pixel (X) and, for a brightening
            // correction, of its neighbourhood (the bound): one loop, so
            // the default rendering compiles once.
            var shown = array<vec3<f32>, 2>(vec3<f32>(0.0), vec3<f32>(0.0));
            var x = 0.0;
            var q = 0.0;
            for (var i = 0u; i < 2u; i = i + 1u) {
                if (i == 1u && (hlsh_probe || q * guard <= 0.0)) {
                    break;
                }
                var pre = hlsh_pre_tone;
                if (i == 1u) {
                    pre = hlsh_v30_neighbourhood(tonal_blurred, t_exposure, t_temperature, t_tint, is_raw);
                }
                shown[i] = hlsh_v30_default_display(pre, is_raw);
                if (i == 0u) {
                    x = hlsh_v30_lstar(shown[0]);
                    q = hlsh_v30_q(z, u, x, hlsh_v30_highlights(t_highlights), hlsh_v30_shadows(t_shadows),
                        t_exposure, 1.0 - smoothstep(0.0, 50.0, t_dehaze * 750.0));
                } else {
                    hlsh_hi = hlsh_v30_bound(shown[0], shown[1]);
                }
            }
            if (hlsh_probe) {
                textureStore(output_texture, id.xy, hlsh_v30_probe_pixel(adjustments.global.output_space.z, default_tonemapped, z, x, q));
                return;
            }
            hlsh_q = q * guard;
            default_tonemapped = hlsh_v30_apply(default_tonemapped);
        }
    }
    var range_view = -1.0;
    // `show_clipping`: 0 none, 0x40000001 highlights only, 0x40000002
    // shadows only, 1 both (below); otherwise `2 + index` shows that colour
    // range (crates/engine `color_range_view_index`, at most eight). The
    // side flags stay above any index, so the bound keeps them out.
    if (adjustments.global.show_clipping >= 2u
        && adjustments.global.show_clipping - 2u < adjustments.global.color_range_count.x
        && adjustments.global.show_clipping - 2u < 8u) {
        range_view = color_range_view_weight(default_tonemapped, adjustments.global.show_clipping - 2u);
    }
    // The colour each colour editor receives (its probe, display variants
    // only): the code below, up to the colour editor of the probed layer.
    if (MIXER_PROBES && color_range_probe_slot() != 0u) {
        let slot = color_range_probe_slot();
        var entering = default_tonemapped;
        var influence = 1.0;
        if (slot > 1u) {
            if (adjustments.global.color_range_count.x > 0u) {
                entering = apply_color_ranges(entering, 0u, adjustments.global.color_range_count.x);
            }
            for (var i = 0u; ENABLE_MASKS && i < adjustments.mask_count && i + 2u < slot; i = i + 1u) {
                let count = adjustments.mask_adjustments[i].color_range_count;
                if (count == 0u) { continue; }
                let layer_influence = get_mask_influence(i, absolute_coord);
                if (layer_influence > 0.001) {
                    entering = mix(entering, apply_color_ranges(entering, i + 1u, count), layer_influence);
                }
            }
            if (slot - 2u >= adjustments.mask_count) {
                influence = -1.0;
            } else {
                influence = get_mask_influence(slot - 2u, absolute_coord);
            }
        }
        if (influence >= 0.0) {
            textureStore(output_texture, id.xy, color_range_probe_pixel(entering, influence));
            return;
        }
    }
    if (adjustments.global.color_range_count.x > 0u) {
        default_tonemapped = apply_color_ranges(default_tonemapped, 0u, adjustments.global.color_range_count.x);
    }
    for (var i = 0u; ENABLE_MASKS && any_layer_has(32u) && i < adjustments.mask_count; i = i + 1u) {
        if (PREPARED_LAYERS && (prepared_layers[i + 1u].flags.x & 32u) == 0u) { continue; }
        let count = adjustments.mask_adjustments[i].color_range_count;
        if (count == 0u) { continue; }
        let influence = get_mask_influence(i, absolute_coord);
        if (influence > 0.001) {
            default_tonemapped = mix(default_tonemapped, apply_color_ranges(default_tonemapped, i + 1u, count), influence);
        }
    }
    // The colour the B&W mix selects bands by (`apply_black_and_white*`).
    if (MIXER_PROBES && adjustments.global.output_space.w == BW_INPUT_PROBE) {
        textureStore(output_texture, id.xy, mixer_probe_pixel(display_to_linear(default_tonemapped)));
        return;
    }
    if (SCENE_LOOK_FIRST && adjustments.global.has_lut == 1u && adjustments.global.lut_is_scene_referred == 2u) {
        // lutVersion 3 (black and white): grey, then the look on the grey;
        // lutVersion 4 (colour): the look. Grading and vignetting follow
        // (the look block after grading leaves uniform 2 alone). A look
        // whose file did not load (`has_lut` 0) leaves the plain photo.
        if (adjustments.global.bw_enabled != 0u) {
            default_tonemapped = bw_scene_look(default_tonemapped, composite_rgb_linear, t_blacks, is_raw, wb_sliders, wb_change);
        } else {
            default_tonemapped = colour_scene_look(default_tonemapped, composite_rgb_linear, t_blacks, is_raw, wb_sliders, wb_change);
        }
    } else if (adjustments.global.bw_enabled == 1u) {
        default_tonemapped = apply_black_and_white(default_tonemapped);
    } else if (adjustments.global.bw_enabled != 0u) {
        default_tonemapped = apply_black_and_white_v2(default_tonemapped);
    }
    if (adjustments.global.grading_active != 0u) {
        default_tonemapped = apply_grading(default_tonemapped, 0u);
    }
    if (adjustments.global.vignette_amount != 0.0 && adjustments.global.tonemapper_mode >= 2u) {
        default_tonemapped = apply_vignette(default_tonemapped, vec2<f32>(absolute_coord), vec2<f32>(input_dims()));
    }
    for (var i = 0u; ENABLE_MASKS && any_layer_has(16u) && i < adjustments.mask_count; i = i + 1u) {
        if (PREPARED_LAYERS && (prepared_layers[i + 1u].flags.x & 16u) == 0u) { continue; }
        if (!PREPARED_LAYERS && adjustments.mask_adjustments[i].grading_active == 0u) { continue; }
        let influence = get_mask_influence(i, absolute_coord);
        if (influence > 0.001) {
            default_tonemapped = mix(default_tonemapped, apply_grading(default_tonemapped, i + 1u), influence);
        }
    }
    var base_srgb: vec3<f32>;
    let is_scene_lut = (adjustments.global.has_lut == 1u && adjustments.global.lut_is_scene_referred == 1u);

    if (is_scene_lut) {
        let vlog_encoded = linear_to_vlog(composite_rgb_linear);
        var lut_color = sample_lut_tetrahedral(lut_table_input(vlog_encoded));
        // The LUT reads the scene colour, which version 9's lowered Blacks
        // no longer darkens: its black point acts on the LUT's colour too
        // (from tone version 29 raised Whites and lowered Blacks).
        if (WHITES_BLACKS_V29 && ENABLE_TONE && (wb_whites > 0.0 || wb_blacks < 0.0)) {
            lut_color = whites_blacks_v29(display_whites_blacks(lut_color, 0.0, t_blacks, is_raw), wb_change, wb_sliders);
        } else if (ENABLE_TONE && blacks_v9_active(t_blacks, is_raw)) {
            if (BLACKS_V16 && adjustments.global.tone_version > 17.5) {
                lut_color = blacks_v18_black_point(lut_color, clamp(-t_blacks * 0.4, 0.0, 2.0));
            } else if (BLACKS_V16 && adjustments.global.tone_version > 15.5) {
                lut_color = blacks_v16_black_point(lut_color, clamp(-t_blacks * 0.4, 0.0, 1.0));
            } else {
                lut_color = blacks_v9_black_point(lut_color, clamp(-t_blacks * 0.4, 0.0, 1.0));
            }
        }
        lut_color = hlsh_v30_apply(lut_color);
        base_srgb = lut_amount(default_tonemapped, lut_color, adjustments.global.lut_intensity);
    } else {
        base_srgb = default_tonemapped;
    }

    base_srgb = apply_filmic_exposure(base_srgb, t_brightness);
    // Levels' input probe (`output_space.w`, set only by the Levels
    // histogram's render): the colour Levels receive, clipped to the sRGB
    // cube, without anything after it (no output mapping, no dither).
    if (adjustments.global.output_space.w != 0u) {
        // The pickers' 16-bit split (display variants only).
        if (MIXER_PROBES && (adjustments.global.output_space.w & 15u) == LEVELS_PRECISE_PROBE) {
            textureStore(output_texture, id.xy, levels_precise_probe_pixel(clamp(base_srgb, vec3<f32>(0.0), vec3<f32>(1.0))));
            return;
        }
        textureStore(output_texture, id.xy, vec4<f32>(clamp(base_srgb, vec3<f32>(0.0), vec3<f32>(1.0)), original_alpha));
        return;
    }
    // The per-channel tools below act on the colour clipped to the sRGB
    // cube and carry the rest (carry_beyond_srgb).
    if (adjustments.global.levels_active.x != 0u) {
        let clipped = clamp(base_srgb, vec3<f32>(0.0), vec3<f32>(1.0));
        base_srgb = carry_beyond_srgb(base_srgb, clipped, apply_levels(clipped));
    }
    if (adjustments.global.region_curve_active.x != 0u) {
        let clipped = clamp(base_srgb, vec3<f32>(0.0), vec3<f32>(1.0));
        base_srgb = carry_beyond_srgb(base_srgb, clipped, apply_region_curve(clipped));
    }

    let display = display_unit(base_srgb);
    let wide_curves = adjustments.global.curve_space != 0u;
    var curve_input = clamp(display, vec3<f32>(0.0), vec3<f32>(1.0));
    if (wide_curves) {
        curve_input = wide_curve_input(display);
    }
    var final_rgb = curve_input;
    if (ENABLE_CURVES) {
        if (LONG_CURVES || (PREPARED_LAYERS && (prepared_layers[0].flags.x & 8u) != 0u)) {
            final_rgb = apply_curve_lut(curve_input, 0u);
        } else if (PREPARED_LAYERS && (prepared_layers[0].flags.x & 256u) != 0u) {
            // Neutral RGB curves (only the Luminance curve is set): what
            // `apply_curves_prepared` returns for bypassed curves.
            final_rgb = clamp(curve_input, vec3<f32>(0.0), vec3<f32>(1.0));
        } else if (PREPARED_LAYERS) {
            final_rgb = apply_curves_prepared(curve_input, 0u);
        } else if (DIRECT_CURVES) {
            final_rgb = apply_all_curves_direct(curve_input, 0u);
        } else {
            final_rgb = apply_all_curves(curve_input,
                adjustments.global.luma_curve, adjustments.global.luma_curve_count,
                adjustments.global.red_curve, adjustments.global.red_curve_count,
                adjustments.global.green_curve, adjustments.global.green_curve_count,
                adjustments.global.blue_curve, adjustments.global.blue_curve_count
            );
        }
    }
    if (wide_curves) {
        final_rgb = wide_curve_output(final_rgb);
    } else {
        final_rgb = carry_beyond_srgb(display, curve_input, final_rgb);
    }
    if (ENABLE_CURVES && adjustments.global.luminance_curve_count >= 2u) {
        final_rgb = apply_luminance_curve(final_rgb, 0u, adjustments.global.luminance_curve_count);
    }

    for (var i = 0u; ENABLE_MASKS && any_layer_has(4u) && ENABLE_CURVES && i < adjustments.mask_count; i = i + 1u) {
        if (PREPARED_LAYERS && (prepared_layers[i + 1u].flags.x & 4u) == 0u) { continue; }
        let influence = get_mask_influence(i, absolute_coord);
        if (influence > 0.001) {
            var mask_curved_srgb: vec3<f32>;
            let mask_wide = adjustments.mask_adjustments[i].curve_space != 0u;
            var mask_input = clamp(final_rgb, vec3<f32>(0.0), vec3<f32>(1.0));
            if (mask_wide) {
                mask_input = wide_curve_input(final_rgb);
            }
            if (PREPARED_LAYERS && (prepared_layers[i + 1u].flags.x & 256u) != 0u) {
                mask_curved_srgb = clamp(mask_input, vec3<f32>(0.0), vec3<f32>(1.0));
            } else if (PREPARED_LAYERS && (prepared_layers[i + 1u].flags.x & 8u) != 0u) {
                mask_curved_srgb = apply_curve_lut(mask_input, i + 1u);
            } else if (PREPARED_LAYERS) {
                mask_curved_srgb = apply_curves_prepared(mask_input, i + 1u);
            } else if (DIRECT_CURVES) {
                mask_curved_srgb = apply_all_curves_direct(mask_input, i + 1u);
            } else {
                let m = adjustments.mask_adjustments[i];
                mask_curved_srgb = apply_all_curves(mask_input,
                    m.luma_curve, m.luma_curve_count,
                    m.red_curve, m.red_curve_count,
                    m.green_curve, m.green_curve_count,
                    m.blue_curve, m.blue_curve_count
                );
            }
            if (mask_wide) {
                mask_curved_srgb = wide_curve_output(mask_curved_srgb);
            } else {
                mask_curved_srgb = carry_beyond_srgb(final_rgb, mask_input, mask_curved_srgb);
            }
            let luminance_count = adjustments.mask_adjustments[i].luminance_curve_count;
            if (luminance_count >= 2u) {
                mask_curved_srgb = apply_luminance_curve(mask_curved_srgb, i + 1u, luminance_count);
            }
            final_rgb = mix(final_rgb, mask_curved_srgb, influence);
        }
    }

    if (adjustments.global.bw_toning_active != 0u) {
        final_rgb = apply_bw_toning(final_rgb);
    }

    if (adjustments.global.has_lut == 1u && adjustments.global.lut_is_scene_referred == 0u) {
        let lut_input = clamp(final_rgb, vec3<f32>(0.0), vec3<f32>(1.0));
        let lut_color = carry_beyond_srgb(final_rgb, lut_input, sample_lut_tetrahedral(lut_table_input(lut_input)));
        final_rgb = lut_amount(final_rgb, lut_color, adjustments.global.lut_intensity);
    }

    if (ENABLE_EFFECTS) {
        if (adjustments.global.grain_amount > 0.0 && adjustments.global.grain_version < 2u && adjustments.global.grain_structure == GRAIN_EVEN) {
            let coord = vec2<f32>(absolute_coord_i);
            var amount = adjustments.global.grain_amount * 0.5;
            let grain_frequency = (1.0 / max(adjustments.global.grain_size, 0.1)) / scale;
            let roughness = adjustments.global.grain_roughness;
            let luma = max(0.0, get_luma(final_rgb));
            var luma_mask = smoothstep(0.0, 0.15, luma) * (1.0 - smoothstep(0.6, 1.0, luma));
            if (adjustments.global.tonemapper_mode >= 2u) {
                // Lightroom's grain (measured in Camera Raw, notes: reference/grain.md):
                // about twice as strong, even across the tonal range up to near
                // black and white, and stronger as it gets finer below size 25.
                amount *= GRAIN_GAIN * (1.0 + GRAIN_FINE_BOOST * max(0.0, 1.0 - adjustments.global.grain_size * 2.0));
                luma_mask = smoothstep(0.0, 0.03, luma) * (1.0 - smoothstep(0.97, 1.0, luma));
            }
            let base_coord = coord * grain_frequency;
            let rough_coord = coord * grain_frequency * 0.6;
            let noise_base = gradient_noise(base_coord);
            let noise_rough = gradient_noise(rough_coord + vec2<f32>(5.2, 1.3));
            let noise_val = mix(noise_base, noise_rough, roughness);
            final_rgb += vec3<f32>(noise_val) * amount * luma_mask;
        }
        if (adjustments.global.grain_amount > 0.0 && adjustments.global.grain_version < 2u && adjustments.global.grain_structure != GRAIN_EVEN) {
            final_rgb = apply_grain_structure(final_rgb, vec2<f32>(absolute_coord_i), scale);
        }
        if (adjustments.global.grain_amount > 0.0 && adjustments.global.grain_version == 2u) {
            final_rgb = apply_portable_grain(final_rgb, absolute_coord);
        }
        if (adjustments.global.grain_amount > 0.0 && adjustments.global.grain_version >= 3u) {
            let film_base = final_rgb;
            final_rgb = apply_film_grain(final_rgb, absolute_coord);
            if (adjustments.global.grain_version >= 4u) {
                final_rgb = symmetric_film_print(film_base, final_rgb);
            }
        }
    }

    // Clipping warnings, each side on its own (`show_clipping` as above):
    // one side's flag, or 1 for both.
    let warn_highlights = adjustments.global.show_clipping == 1u
        || adjustments.global.show_clipping == 0x40000001u;
    let warn_shadows = adjustments.global.show_clipping == 1u
        || adjustments.global.show_clipping == 0x40000002u;
    let clip_channels = clipping_channels(final_rgb);
    let clips_highlights = (clip_channels & 7u) != 0u;
    let clips_shadows = (clip_channels & 56u) != 0u;
    let unmarked_rgb = final_rgb;
    if (warn_highlights || warn_shadows) {
        let HIGHLIGHT_WARNING_COLOR = vec3<f32>(1.0, 0.0, 0.0);
        let SHADOW_WARNING_COLOR = vec3<f32>(0.0, 0.0, 1.0);
        if (warn_highlights && clips_highlights) {
            final_rgb = HIGHLIGHT_WARNING_COLOR;
        } else if (warn_shadows && clips_shadows) {
            final_rgb = SHADOW_WARNING_COLOR;
        }
    }

    // Colour editor "Show range": the selected range in colour, the rest grey.
    if (range_view >= 0.0) {
        let grey = vec3<f32>(get_luma(clamp(final_rgb, vec3<f32>(0.0), vec3<f32>(1.0))));
        final_rgb = mix(grey * 0.6 + 0.2, final_rgb, range_view);
    }

    // The sharpening view replaces the photo; the histogram keeps the
    // photo's colours (`marked` below).
    if (SHARPEN_VIEW && adjustments.global.show_clipping == SHARPEN_VIEW_MASK) {
        final_rgb = vec3<f32>(sharpen_view_mask);
    } else if (SHARPEN_VIEW && adjustments.global.show_clipping == SHARPEN_VIEW_GREY) {
        final_rgb = vec3<f32>(get_luma(clamp(final_rgb, vec3<f32>(0.0), vec3<f32>(1.0))));
    } else if (CLIPPING_VIEW && adjustments.global.show_clipping == CLIPPING_VIEW_HIGHLIGHTS) {
        // Black; a channel that clips at white lights in its colour, all
        // three white (the warnings' own test, `clipping_channels`).
        final_rgb = vec3<f32>((vec3<u32>(clip_channels) >> vec3<u32>(0u, 1u, 2u)) & vec3<u32>(1u));
    } else if (CLIPPING_VIEW && adjustments.global.show_clipping == CLIPPING_VIEW_SHADOWS) {
        // White; a channel that clips at black is taken out (blue alone
        // leaves yellow), all three black.
        final_rgb = vec3<f32>(1.0) - vec3<f32>((vec3<u32>(clip_channels) >> vec3<u32>(3u, 4u, 5u)) & vec3<u32>(1u));
    }

    if (DEFER_OUTPUT) {
        textureStore(output_texture, id.xy, vec4<f32>(final_rgb, original_alpha));
        return;
    }

    let marked = any(final_rgb != unmarked_rgb);
    final_rgb = encode_output(final_rgb);

    if (HIGH_PRECISION_OUTPUT == 0u) {
        let dither_amount = 1.0 / 255.0;
        final_rgb += dither(id.xy + render_regions[0].yz) * dither_amount;
    }

    let output_rgb = clamp(final_rgb, vec3<f32>(0.0), vec3<f32>(1.0));
    textureStore(output_texture, id.xy, vec4<f32>(output_rgb, original_alpha));

    if (textureDimensions(analytics_output).x > 1u) {
        var analytics_rgb = output_rgb;
        if (marked) {
            analytics_rgb = encode_output(unmarked_rgb);
            if (HIGH_PRECISION_OUTPUT == 0u) {
                analytics_rgb += dither(id.xy + render_regions[0].yz) * (1.0 / 255.0);
            }
            analytics_rgb = clamp(analytics_rgb, vec3<f32>(0.0), vec3<f32>(1.0));
        }
        // Alpha: bit 0 shadows, bit 1 highlights clip; bits 2–4 the
        // highlight channels (r, g, b), bits 5–7 the shadow channels.
        let marks = select(0u, 1u, clips_shadows) | select(0u, 2u, clips_highlights)
            | ((clip_channels & 7u) << 2u) | ((clip_channels >> 3u) << 5u);
        textureStore(analytics_output, id.xy, vec4<f32>(analytics_rgb, f32(marks) / 255.0));
    }
}

// The colours `main` stored with DEFER_OUTPUT, addressed like output_texture.
@group(0) @binding(25) var deferred_texture: texture_2d<f32>;

// The end of `main` for one output (DEFER_OUTPUT): the same code on the same
// values, so each output matches its own render. One region (render_regions).
@compute @workgroup_size(8, 8, 1)
fn encode_deferred(@builtin(global_invocation_id) invocation: vec3<u32>) {
    let region = render_regions[1];
    if (invocation.x >= region.z || invocation.y >= region.w) { return; }
    let id = vec3<u32>(invocation.xy + region.xy, 0u);
    let deferred = textureLoad(deferred_texture, id.xy, 0);
    var final_rgb = encode_output(deferred.rgb);

    if (HIGH_PRECISION_OUTPUT == 0u) {
        let dither_amount = 1.0 / 255.0;
        final_rgb += dither(id.xy + render_regions[0].yz) * dither_amount;
    }

    textureStore(output_texture, id.xy, vec4<f32>(clamp(final_rgb, vec3<f32>(0.0), vec3<f32>(1.0)), deferred.a));
}
