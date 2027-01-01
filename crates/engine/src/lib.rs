//! Develop layer of the Rawtonic engine (ADR 0009): the adjustment model and
//! its translation to GPU uniforms, geometry, CPU detail stages, scopes, auto
//! analysis, camera defaults and looks, colour tools, lens correction maths.
//! Derived from RapidRAW (commit a82251f, AGPL-3.0); no Tauri dependencies.

pub mod adjustment_utils;
pub mod ai_selections;
pub mod applied_style;
pub mod auto_adjust;
pub mod auto_straighten;
pub mod avif;
pub mod base_colour;
pub mod baseline_exposure;
pub mod bw_toning;
pub mod cache_utils;
pub mod calibration;
pub mod camera_crop;
pub mod camera_profile;
pub mod camera_store;
pub mod capture_one_exposure;
pub mod color_grading;
pub mod color_noise;
pub mod develop_defaults;
pub mod diffraction;
pub mod dust;
pub mod edge_fringe;
pub mod embedded_lens;
pub mod face_retouch;
pub mod file_io;
pub mod film_grain;
pub mod formats;
pub mod guided_perspective;
pub mod hdr_source;
pub mod heif;
pub mod highlights_shadows;
pub mod highlights_shadows_guard;
pub mod icc_profile;
pub mod image_loader;
pub mod image_processing;
pub mod input_profile;
pub mod lanczos;
pub mod lateral_ca;
pub mod lens_blur;
pub mod lens_correction;
pub mod lens_detect;
pub mod lens_recipe;
pub mod lightroom_crop;
pub mod lightroom_masks;
pub mod lightroom_retouch;
pub mod lightroom_upright;
pub mod luma_levels;
pub mod lut;
pub mod manual_vignette;
pub mod mask_generation;
pub mod mask_parameters;
pub mod mask_thumbnail;
pub mod masks;
pub mod moved_frame;
pub mod negative;
pub mod output_color_space;
pub mod pasted_versions;
pub mod patch_fill;
pub mod path_to_white;
pub mod point_curve;
pub mod preview_ranges;
pub mod proxy_codec;
pub mod recipe_frame;
pub mod recipe_versions;
pub mod red_eye;
pub mod region_curve;
pub mod relight;
pub mod scopes;
pub mod series_match;
pub mod source_facts;
pub mod source_frame;
pub mod spot_removal;
pub mod upright;
pub mod warp_gpu;
pub mod white_balance_estimate;
pub mod whites_blacks;

use rawtonic_rawdecode::{
    airlight, camera_exposure, capture_info, color_calibration, dng_color, dng_opcodes, image_key,
    noise_level, raw_processing, unit_calibration,
};
use rawtonic_runtime::allocator;
#[cfg(feature = "performance-profiling")]
use rawtonic_runtime::performance;
