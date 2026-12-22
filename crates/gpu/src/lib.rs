//! GPU layer of the Rawtonic engine (ADR 0009): the wgpu develop pipeline
//! (`GpuProcessor`, specialised shader variants, tiled CPU readback) and the
//! native display presentation onto a surface the app creates. Derived from
//! RapidRAW (commit a82251f, AGPL-3.0); no Tauri dependencies.

pub mod device_start;
mod display_variant_ir;
pub mod dx12_compiler;
pub mod gpu_processing;
pub mod memory_turns;
pub mod pipeline_cache;
pub mod tone_proxy;
pub mod toneroot;
mod zoom_motion;

use rawtonic_engine::{
    base_colour, camera_profile, image_processing, lut, mask_generation, scopes,
};
#[cfg(feature = "performance-profiling")]
use rawtonic_runtime::performance;
