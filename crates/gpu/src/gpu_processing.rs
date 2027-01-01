use std::sync::{Arc, Mutex};
use std::time::Instant;

use half::f16;
#[cfg(test)]
use image::Luma;
use image::{DynamicImage, GenericImageView, GrayImage, ImageBuffer, Rgba};
use std::num::NonZero;

use rawtonic_rawdecode::gpu_poll::poll;
use rawtonic_rawdecode::gpu_submit::{self, wait_without_blocking};
use rawtonic_rawdecode::gpu_util::create_buffer_init;
use wgpu::util::{DeviceExt, TextureDataOrder};

use crate::display_variant_ir::{DisplayShader, ExportShaders};
use crate::image_processing::{
    AllAdjustments, MAX_MASKS, Point, SHARPEN_VIEW_MASK, boxed_uniforms, is_sharpen_view,
    uses_view_variant,
};
use crate::lut::Lut;
use crate::mask_generation::MaskBitmap;
use crate::scopes::{ClippedSides, LayerClipMarks, LayerMasks};
use crate::zoom_motion::ZoomMotion;
use rawtonic_engine::color_noise::{self, ChromaPyramid};
use rawtonic_engine::moved_frame::{DevelopedFrame, Fill, Following, Moved};
use rawtonic_engine::output_color_space::OutputColorSpace;
use rawtonic_engine::recipe_versions::{
    ClarityVersion, DehazeVersion, GrainVersion, StructureVersion, VibranceVersion,
};
use rayon::prelude::*;

#[cfg(test)]
#[path = "gpu_processing_compile_probe.rs"]
mod compile_probe;

#[cfg(test)]
#[path = "gpu_processing_tests.rs"]
mod preview_tests;

#[path = "frame_completion.rs"]
mod frame_completion;
pub use frame_completion::FrameCompletions;

#[path = "preview_recovery.rs"]
mod preview_recovery;
#[path = "scope_reduce.rs"]
mod scope_reduce;
pub use preview_recovery::{PreviewCheck, PreviewRecovery};
pub use scope_reduce::AnalyticsImage;

#[path = "camera_cover.rs"]
pub mod camera_cover;
#[path = "clarity_base.rs"]
mod clarity_base;
#[path = "clarity_lower.rs"]
mod clarity_lower;
#[path = "compile_waits.rs"]
mod compile_waits;
pub use compile_waits::{asked_for, compile_awaited, on_compile_awaited};
#[path = "color_noise_view.rs"]
pub mod color_noise_view;
#[path = "edge_gate.rs"]
mod edge_gate;
#[path = "effect_passes.rs"]
mod effect_passes;
#[path = "fit_lanczos.rs"]
mod fit_lanczos;
#[path = "tone_split.rs"]
mod tone_split;
pub(crate) use tone_split::ToneSplitParts;
#[path = "frame_supersession.rs"]
mod frame_supersession;
pub use frame_supersession::{
    FRAME_SUPERSEDED, is_superseded, supersedable, superseded as frame_superseded,
};
#[path = "idle_compile_child.rs"]
mod idle_compile_child;
#[path = "idle_compiles.rs"]
mod idle_compiles;
pub use idle_compile_child::{
    HELPER_ERROR_FILE, IdleCompileHelper, compile_in_helper_process, set_idle_compile_helper,
    set_on_cold_helper_compile,
};
#[path = "monitor_transform.rs"]
pub mod monitor_transform;
#[path = "multi_view.rs"]
pub mod multi_view;
#[path = "preview_layers.rs"]
mod preview_layers;
#[path = "processor_turns.rs"]
mod processor_turns;
pub use idle_compile_child::idle_compiles_in_helpers;
pub use idle_compiles::{
    IdleCompileMemoryGuard, set_before_export_compile, set_idle_compile_memory_guard,
};
pub use multi_view::{CellExtent, CellLayer, CellZoom, CellZooms, MultiView, MultiViewCell};
use multi_view::{DisplayBindings, DisplayPass, PrimaryDraw, encode_display_pass};
use preview_layers::{
    CURVE_LUT_SAMPLES, LAYER_SUMS_HEADER, LUMINANCE_LUT_WORDS, LayerSumsPlan, PreparedLayer,
    SummedLayers, curve_lut, luminance_lut, plan_layer_sums, prepare_layers, summed_layers,
};
pub use processor_turns::{PreviewJobTurns, ProcessorSlot};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Roi {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// The processing device; `display` is the window surface when the app has one.
#[derive(Clone)]
pub struct GpuContext {
    pub device: Arc<wgpu::Device>,
    pub queue: Arc<wgpu::Queue>,
    pub limits: wgpu::Limits,
    pub display: Arc<std::sync::Mutex<Option<WgpuDisplay>>>,
    /// The colour space display frames are encoded in, as the window layer
    /// is tagged (Display P3 on macOS, sRGB elsewhere and headless).
    pub display_space: rawtonic_engine::output_color_space::OutputColorSpace,
}

/// The GPU allocator's block sizes (Vulkan and DX12; Metal ignores them).
/// On an integrated GPU its memory is the system's. wgpu's `Performance`
/// blocks (128-256 MB from the start, the last one of each memory type
/// kept) held freed export buffers beside a Radeon 680M's 2-photo export.
/// Blocks that start at 8 MB and grow to 256 MB returned them: app headless
/// export of 7 large RAWs at 2 jobs 4.42 -> 4.23 GB, at 1 job 3.37 ->
/// 2.98 GB, GUI at 1 thread 5.86 -> 5.43 GB. `MemoryUsage` (8-64 MB) saved
/// more, but the display at 100 % (3840 x 2880 regions) drew ~7 % fewer
/// frames in an Exposure drag, 8-128 MB ~4 %; 8-256 MB drew as many as
/// `Performance` (630 vs 632 frames, medians; notes:
/// benchmark-results/wmema-2026-11-18). The display and the exports share
/// one device. Discrete GPUs keep `Performance`.
fn memory_hints(device_type: wgpu::DeviceType) -> wgpu::MemoryHints {
    const MB: u64 = 1 << 20;
    if device_type == wgpu::DeviceType::IntegratedGpu {
        wgpu::MemoryHints::Manual {
            suballocated_device_memory_block_size: 8 * MB..256 * MB,
        }
    } else {
        wgpu::MemoryHints::Performance
    }
}

#[cfg(test)]
mod memory_hints_tests {
    use super::*;

    #[test]
    fn integrated_gpus_start_with_small_allocator_blocks() {
        let wgpu::MemoryHints::Manual {
            suballocated_device_memory_block_size: sizes,
        } = memory_hints(wgpu::DeviceType::IntegratedGpu)
        else {
            panic!("integrated GPUs set their block sizes");
        };
        assert_eq!(sizes, 8 << 20..256 << 20);
        for other in [
            wgpu::DeviceType::DiscreteGpu,
            wgpu::DeviceType::VirtualGpu,
            wgpu::DeviceType::Cpu,
            wgpu::DeviceType::Other,
        ] {
            assert!(matches!(
                memory_hints(other),
                wgpu::MemoryHints::Performance
            ));
        }
    }
}

/// The processing device requested from `adapter`: its own limits and, where
/// available, adapter-specific texture format features. Shared by the app's
/// window context and [`GpuContext::headless`].
pub fn processing_device_descriptor(adapter: &wgpu::Adapter) -> wgpu::DeviceDescriptor<'static> {
    let mut required_features = wgpu::Features::empty();
    if adapter
        .features()
        .contains(wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES)
    {
        required_features |= wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES;
    }
    // Used only once the app opens a cache file (`pipeline_cache::open`).
    required_features |= crate::pipeline_cache::device_features(adapter);
    // Each render submission's own GPU time, for the watchdog's log
    // (`gpu_submit::time_on_gpu`).
    required_features |= adapter.features() & rawtonic_rawdecode::gpu_submit::TIMING_FEATURES;
    wgpu::DeviceDescriptor {
        label: Some("Processing Device"),
        required_features,
        required_limits: adapter.limits(),
        experimental_features: wgpu::ExperimentalFeatures::default(),
        memory_hints: memory_hints(adapter.get_info().device_type),
        trace: wgpu::Trace::Off,
    }
}

/// The sampled textures a shader stage binds through `entries` (what
/// `wgpu::Limits::max_sampled_textures_per_shader_stage` limits).
fn sampled_textures(entries: &[wgpu::BindGroupLayoutEntry]) -> u32 {
    entries
        .iter()
        .filter(|entry| matches!(entry.ty, wgpu::BindingType::Texture { .. }))
        .map(|entry| entry.count.map_or(1, std::num::NonZeroU32::get))
        .sum()
}

impl GpuContext {
    /// A processing context without a window surface, for exports and tools
    /// outside the app. Registers the device for the GPU X-Trans demosaic
    /// and the edge-fringe pass (`fringeVersion` 5).
    pub fn headless() -> Result<Self, String> {
        Self::headless_with_pipeline_cache(None)
    }

    /// [`Self::headless`] with the pipeline cache file kept in `cache_dir`
    /// (as the app keeps it, [`crate::pipeline_cache`]), where the backend
    /// has one. The device starts with the backend fallback of
    /// [`crate::device_start`].
    pub fn headless_with_pipeline_cache(
        cache_dir: Option<&std::path::Path>,
    ) -> Result<Self, String> {
        Self::headless_with_pipeline_cache_of(cache_dir, env!("CARGO_PKG_VERSION"))
    }

    /// [`Self::headless_with_pipeline_cache`] with the cache file named for
    /// program version `build` (`pipeline_cache::open`): the app's idle
    /// compile helper names it as the app does, so the app finds it.
    pub fn headless_with_pipeline_cache_of(
        cache_dir: Option<&std::path::Path>,
        build: &str,
    ) -> Result<Self, String> {
        let crate::device_start::StartedDevice {
            adapter,
            device,
            queue,
            ..
        } = crate::device_start::start_device(|_| None, wgpu::Backends::empty(), |_| {})?;
        let info = adapter.get_info();
        log_adapter(&info);
        let limits = adapter.limits();
        if let Some(dir) = cache_dir {
            crate::pipeline_cache::open(&device, &info, dir, build);
        }
        device.on_uncaptured_error(Arc::new(|err: wgpu::Error| {
            log::error!("[wgpu-error] {}", err);
        }));
        let context = GpuContext {
            device: Arc::new(device),
            queue: Arc::new(queue),
            limits,
            display: Arc::new(Mutex::new(None)),
            display_space: Default::default(),
        };
        rawtonic_rawdecode::gpu_demosaic::register(context.device.clone(), context.queue.clone());
        rawtonic_engine::edge_fringe::gpu::register(context.device.clone(), context.queue.clone());
        Ok(context)
    }
}

/// An uploaded source texture, kept between renders of the same photo.
pub struct GpuImageCache {
    /// The device the textures were made on: a cache of a device the app
    /// replaced after a loss (DVL2) is uploaded again.
    pub device: std::sync::Weak<wgpu::Device>,
    pub texture: wgpu::Texture,
    pub texture_view: wgpu::TextureView,
    pub width: u32,
    pub height: u32,
    pub transform_hash: u64,
    /// The source's chroma pyramid for the multi-scale colour noise
    /// reduction, built on first use (rawtonic_engine::color_noise).
    pub chroma: Option<Arc<ChromaPyramid>>,
    /// The renderer's textures for `chroma` (level 1 and its reconstruction,
    /// the finest level's energy).
    chroma_gpu: Option<Box<ChromaGpu>>,
    /// The chroma pyramid built and measured on the GPU from `texture`
    /// (`colorNoiseVersion` 11, `Tuning::gpu_pyramid`), built on first use;
    /// exports free it once their level 1 is rebuilt.
    chroma_levels: Option<Box<GpuPyramid>>,
    /// The measurement `chroma` filters with instead of its own (`PreparedAdjustments::color_noise_measurement`: the source
    /// is a region of a photograph); `None`: their own.
    chroma_given: Option<Box<color_noise::NoiseMeasurement>>,
    /// The foreground source before this one, while it is small: drag drafts
    /// render from a smaller copy than the final frame, and each switch
    /// uploaded the source again, rebuilt its chroma pyramid and freed GPU
    /// memory (the first draft of every drag took 70–150 ms on the Linux PC;
    /// notes: parity-gaps/G55-performance.md). Cleared with this cache.
    spare: Option<Box<GpuImageCache>>,
    /// The source downsampled for tone version 29's Whites/Blacks anchors
    /// and the anchors of its last recipes (`tone_proxy`).
    tone_proxy: Option<Box<crate::tone_proxy::ToneProxyCache>>,
    /// The part of a photograph this source holds, when it is the window of
    /// a placed region.
    region: Option<Box<SourceRegion>>,
}

/// The window of a photograph uploaded to render one region of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SourceRegion {
    /// The photograph's own transform hash and the region's place in it.
    photo: (u64, crate::image_processing::PhotoPlacement),
    /// What is rendered, and the pixels uploaded for it (`placed_window`).
    roi: Roi,
    window: Roi,
    /// A settled frame's with its pan margin (`region_frame`), kept beside a
    /// drag's.
    settled: bool,
}

impl SourceRegion {
    /// Whether this window renders the region `wanted` too: it holds every
    /// pixel needed, for the same region or for a drag over a settled one.
    /// Never another settled region: a pan makes its own window and leaves
    /// none of the one before behind.
    fn serves(&self, wanted: &Self) -> bool {
        self.photo == wanted.photo
            && (self.roi == wanted.roi || (self.settled && !wanted.settled))
            && intersect_roi(self.window, wanted.window) == Some(wanted.window)
    }
}

/// Sources up to this size (Rgba16Float) are kept as the spare: the largest
/// preview, 3840 x 2560, whose drags render a smaller copy where it is slow.
const SPARE_SOURCE_MAX_BYTES: u64 = 80 << 20;

impl GpuImageCache {
    /// The uploaded source `texture`, nothing derived from it yet.
    fn of_texture(
        context: &GpuContext,
        texture: wgpu::Texture,
        texture_view: wgpu::TextureView,
        (width, height): (u32, u32),
        transform_hash: u64,
    ) -> Self {
        Self {
            device: Arc::downgrade(&context.device),
            texture,
            texture_view,
            width,
            height,
            transform_hash,
            chroma: None,
            chroma_gpu: None,
            chroma_levels: None,
            chroma_given: None,
            spare: None,
            tone_proxy: None,
            region: None,
        }
    }

    fn is_source(
        &self,
        device: &Arc<wgpu::Device>,
        transform_hash: u64,
        width: u32,
        height: u32,
    ) -> bool {
        std::sync::Weak::ptr_eq(&self.device, &Arc::downgrade(device))
            && self.transform_hash == transform_hash
            && self.width == width
            && self.height == height
    }

    /// The window kept for the region `wanted` (this source's or the spare's),
    /// if one serves it. The recipe decides how far beyond a region a render
    /// reads (`region_reach`), and a slider passing 0 (Clarity) needs less for
    /// that one frame: a smaller window was a new source, uploaded for a
    /// single frame, that pushed out the kept ones (SCOPE100).
    fn window_kept_for(&self, wanted: &SourceRegion) -> Option<Roi> {
        std::iter::once(self)
            .chain(self.spare.as_deref())
            .filter_map(|source| source.region.as_deref())
            .find(|kept| kept.serves(wanted))
            .map(|kept| kept.window)
    }

    fn worth_keeping(&self) -> bool {
        u64::from(self.width) * u64::from(self.height) * 8 <= SPARE_SOURCE_MAX_BYTES
    }
}

/// Thresholds, steepness and colour noise version a packed chroma texture
/// was rebuilt with.
type ChromaKey = [u32; color_noise::LEVELS + 2];

/// Level-1 pixels up to which display frames rebuild level 1 on the GPU
/// (a 2304 px preview has 1.3 M); larger sources rebuild it on the CPU.
const GPU_RECONSTRUCTION_MAX_PIXELS: usize = 4 << 20;

/// The multi-scale colour noise reduction's textures for one input texture
/// (the whole photo, or one window of it).
pub struct ChromaGpu {
    /// The thresholds the packed reconstruction holds (None: not yet built).
    key: Option<ChromaKey>,
    /// Level-1 window: origin and size in level-1 samples.
    window: [u32; 4],
    /// Level 1 (xy) and its reconstruction (zw), Rgba16Float.
    packed: wgpu::Texture,
    packed_view: wgpu::TextureView,
    /// The finest level's local energy per input pixel, R32Float.
    energy_view: wgpu::TextureView,
    /// Display frames: the coarse levels, rebuilt on the GPU.
    reconstruction: Option<ChromaReconstruction>,
    /// Whether level 1 (and so the energy) is the GPU pyramid's
    /// ([`GpuPyramid`]) rather than the CPU pyramid's.
    gpu: bool,
}

struct ChromaReconstruction {
    /// Prepared levels 1…4 (detail xy, local energy z, chroma-edge ratio w).
    levels: Vec<wgpu::TextureView>,
    /// The luminance-following part of each prepared level's detail (xy).
    follow: Vec<wgpu::TextureView>,
    /// Rebuilt levels 1…4.
    rebuilt: Vec<wgpu::TextureView>,
    /// Level 5 as it is (smoothed per threshold set above Amount 25).
    coarsest: wgpu::TextureView,
    /// Levels 2…5 unfiltered (chroma xy, luminance z), for the aware
    /// expansion of the finer level.
    originals: Vec<wgpu::TextureView>,
    /// The tuning the prepared levels were made with.
    tuning: color_noise::Tuning,
    /// Level 1 (xy).
    level1: wgpu::TextureView,
}

/// Compute pipelines of color_noise.wgsl and color_noise_pyramid.wgsl.
pub struct ChromaPipelines {
    energy: wgpu::ComputePipeline,
    reconstruct: wgpu::ComputePipeline,
    pack: wgpu::ComputePipeline,
    pack_band: wgpu::ComputePipeline,
    first_level: wgpu::ComputePipeline,
    reduce_level: wgpu::ComputePipeline,
    block_stats: wgpu::ComputePipeline,
    coherent_gradient: wgpu::ComputePipeline,
    prepare_level: wgpu::ComputePipeline,
    finest_energy: wgpu::ComputePipeline,
    smooth_coarsest: wgpu::ComputePipeline,
}

impl ChromaPipelines {
    fn new(device: &wgpu::Device) -> Result<Self, String> {
        let module = create_shader(
            device,
            "Colour Noise Shader",
            include_str!("shaders/color_noise.wgsl"),
        )?;
        let pyramid = create_shader(
            device,
            "Colour Noise Pyramid Shader",
            include_str!("shaders/color_noise_pyramid.wgsl"),
        )?;
        // The workgroup tiles are filled whole before they are read; naga's
        // zero fill of them (one invocation writes every element while the
        // others wait at a barrier) only cost time.
        let pipeline_of = |module: &wgpu::ShaderModule, entry: &str| {
            create_compute_pipeline(
                device,
                &wgpu::ComputePipelineDescriptor {
                    label: Some(entry),
                    layout: None,
                    module,
                    entry_point: Some(entry),
                    compilation_options: wgpu::PipelineCompilationOptions {
                        zero_initialize_workgroup_memory: false,
                        ..Default::default()
                    },
                    cache: None,
                },
                CompileWeight::Tiny,
            )
        };
        let pipeline = |entry: &str| pipeline_of(&module, entry);
        let pyramid_pipeline = |entry: &str| pipeline_of(&pyramid, entry);
        Ok(Self {
            energy: pipeline("finest_energy")?,
            reconstruct: pipeline("reconstruct_level")?,
            pack: pipeline("pack_finest")?,
            pack_band: pipeline("pack_band")?,
            first_level: pyramid_pipeline("first_level")?,
            reduce_level: pyramid_pipeline("reduce_level")?,
            block_stats: pyramid_pipeline("block_stats")?,
            coherent_gradient: pyramid_pipeline("coherent_gradient")?,
            prepare_level: pyramid_pipeline("prepare_level")?,
            finest_energy: pyramid_pipeline("finest_energy")?,
            smooth_coarsest: pyramid_pipeline("smooth_coarsest")?,
        })
    }
}

#[repr(C)]
#[derive(Debug, Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
struct ColorNoiseParams {
    source: [u32; 4],
    level: [u32; 4],
    is_raw: u32,
    threshold2: f32,
    steepness: f32,
    /// Squared factor of the chroma-edge guard of the level being rebuilt
    /// (`Tuning::edge_scale2`).
    edge2: f32,
    /// Inverse squared range of the level's aware expansion
    /// (`Tuning::aware_inv2`); 0 = plain expansion.
    aware_inv2: f32,
    /// `Tuning::aware_far`.
    aware_far: f32,
    /// 1 when the aware expansion's guide is the prepared level's
    /// (`PreparedLevel::guide`, in the luminance-following texture's zw),
    /// 0 for the finer sample's own chroma.
    guide: f32,
    _pad: f32,
    /// The colour noise profile by brightness (`ChromaPyramid::profile`),
    /// for the finest level's energy and the aware expansion.
    profile: [f32; color_noise::PROFILE_BINS],
}

/// A pyramid level as an Rgba32Float texture: chroma (xy), luminance (z).
fn chroma_plane_texture(
    context: &GpuContext,
    plane: &color_noise::Plane,
    label: &str,
) -> wgpu::TextureView {
    let data: Vec<[f32; 4]> = plane.data.iter().map(|v| [v[0], v[1], v[2], 0.0]).collect();
    float_texture(
        context,
        label,
        plane.width,
        plane.height,
        wgpu::TextureFormat::Rgba32Float,
        Some(bytemuck::cast_slice(&data)),
    )
    .create_view(&Default::default())
}

fn float_texture(
    context: &GpuContext,
    label: &str,
    width: usize,
    height: usize,
    format: wgpu::TextureFormat,
    data: Option<&[u8]>,
) -> wgpu::Texture {
    let texture = context.device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: width as u32,
            height: height as u32,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        // Tests read the colour noise textures back.
        usage: wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::STORAGE_BINDING
            | wgpu::TextureUsages::COPY_DST
            | if cfg!(test) {
                wgpu::TextureUsages::COPY_SRC
            } else {
                wgpu::TextureUsages::empty()
            },
        view_formats: &[],
    });
    if let Some(data) = data {
        write_whole_texture(context, &texture, data);
    }
    texture
}

fn write_whole_texture(context: &GpuContext, texture: &wgpu::Texture, data: &[u8]) {
    let size = texture.size();
    let bytes_per_texel = data.len() as u32 / (size.width * size.height);
    context.queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        data,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(size.width * bytes_per_texel),
            rows_per_image: Some(size.height),
        },
        size,
    );
}

/// The window of level 1 a photo window's finest level reads: one sample
/// beyond the expansion taps of its pixels on each side.
fn chroma_level_window(window: Roi, level_width: usize, level_height: usize) -> [u32; 4] {
    let span = |start: u32, size: u32, n: usize| {
        let first = (start / 2).saturating_sub(2);
        let end = ((start + size).saturating_sub(1) / 2 + 3).min(n as u32);
        (first, end - first)
    };
    let (x, w) = span(window.x, window.width, level_width);
    let (y, h) = span(window.y, window.height, level_height);
    [x, y, w, h]
}

/// Level 1 and `rebuilt` as the renderer reads them (Rgba16Float), for the
/// level-1 `window`.
fn pack_chroma(
    level1: &color_noise::Plane,
    rebuilt: &color_noise::Plane,
    window: [u32; 4],
) -> Vec<f16> {
    let [x0, y0, w, h] = window.map(|v| v as usize);
    let mut texels = vec![f16::ZERO; w * h * 4];
    texels
        .par_chunks_mut(4 * w)
        .enumerate()
        .for_each(|(row, out)| {
            let start = (y0 + row) * level1.width + x0;
            let level = &level1.data[start..start + w];
            let rebuilt = &rebuilt.data[start..start + w];
            for ((texel, g), r) in out
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(level)
                .zip(rebuilt)
            {
                *texel = [g[0], g[1], r[0], r[1]].map(f16::from_f32);
            }
        });
    texels
}

/// Uniforms of color_noise_pyramid.wgsl (`PyramidParams`).
#[repr(C)]
#[derive(Debug, Copy, Clone, Default, bytemuck::Pod, bytemuck::Zeroable)]
struct PyramidParams {
    fine_size: [u32; 2],
    out_size: [u32; 2],
    is_raw: u32,
    stride: u32,
    blocks: [u32; 2],
    from_source: u32,
    radius: i32,
    luma2: f32,
    edge2: f32,
    steepness: f32,
    regular: f32,
    inv_s: f32,
    inv_r: f32,
    offset: [u32; 2],
    _pad: [u32; 2],
    profile: [f32; color_noise::PROFILE_BINS],
}

/// Waits until the GPU has done `encoder`'s work, submitted, without a
/// blocking poll (which holds the device's fence lock until the GPU is done
/// and so stalls other threads' submissions): the colour noise pyramid is
/// built stage by stage, and a display frame submitted meanwhile runs after
/// the stage in flight, not after all of them.
fn submit_and_wait(
    context: &GpuContext,
    label: &'static str,
    pixels: u64,
    encoder: wgpu::CommandEncoder,
) -> Result<(), String> {
    let (tx, done) = std::sync::mpsc::channel();
    gpu_submit::submit(
        &context.device,
        &context.queue,
        label,
        pixels,
        Some(encoder.finish()),
    );
    context.queue.on_submitted_work_done(move || {
        let _ = tx.send(());
    });
    wait_without_blocking(&context.device, &context.queue, &done)
}

/// Photos of this width fail to build their GPU pyramid (tests of the
/// failure path).
#[cfg(test)]
static FAILING_PYRAMID_WIDTH: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Input pixels per band of the finest energy pass (one submission each).
const ENERGY_BAND_PIXELS: u32 = 8 << 20;

/// One dispatch of a color_noise_pyramid.wgsl entry point over `size`
/// invocations (`group` per workgroup side), with `entries` (binding,
/// resource) of the bindings it uses.
fn pyramid_pass(
    context: &GpuContext,
    encoder: &mut wgpu::CommandEncoder,
    pipeline: &wgpu::ComputePipeline,
    params: Option<&PyramidParams>,
    entries: &[(u32, wgpu::BindingResource)],
    size: [u32; 2],
    group: u32,
) {
    let device = &context.device;
    let buffer = params.map(|params| {
        create_buffer_init(
            device,
            &wgpu::util::BufferInitDescriptor {
                label: Some("Colour noise pyramid params"),
                contents: bytemuck::bytes_of(params),
                usage: wgpu::BufferUsages::UNIFORM,
            },
        )
    });
    let mut all: Vec<wgpu::BindGroupEntry> = entries
        .iter()
        .map(|(binding, resource)| wgpu::BindGroupEntry {
            binding: *binding,
            resource: resource.clone(),
        })
        .collect();
    if let Some(buffer) = &buffer {
        all.push(wgpu::BindGroupEntry {
            binding: 3,
            resource: buffer.as_entire_binding(),
        });
    }
    let group0 = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("Colour noise pyramid BG"),
        layout: &pipeline.get_bind_group_layout(0),
        entries: &all,
    });
    let mut pass = encoder.begin_compute_pass(&Default::default());
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, &group0, &[]);
    pass.dispatch_workgroups(size[0].div_ceil(group), size[1].div_ceil(group), 1);
}

fn texture_view(view: &wgpu::TextureView) -> wgpu::BindingResource<'_> {
    wgpu::BindingResource::TextureView(view)
}

fn empty_view(
    context: &GpuContext,
    label: &str,
    size: [u32; 2],
    format: wgpu::TextureFormat,
) -> wgpu::TextureView {
    float_texture(
        context,
        label,
        size[0] as usize,
        size[1] as usize,
        format,
        None,
    )
    .create_view(&Default::default())
}

/// The chroma pyramid of an input texture built and measured on the GPU
/// (`colorNoiseVersion` 11, `color_noise::Tuning::gpu_pyramid`;
/// color_noise_pyramid.wgsl): version 10's levels (linear means) and noise
/// measurement, from the pixels the renderer reads.
pub struct GpuPyramid {
    /// Levels 1…LEVELS: chroma (xy), luminance (z), measurable (w),
    /// Rgba32Float.
    levels: Vec<wgpu::TextureView>,
    /// Their sizes.
    sizes: Vec<[u32; 2]>,
    /// The photo's colour and luminance noise.
    measured: color_noise::NoiseMeasurement,
    /// Whether `measured` is another photograph's (the whole photograph the
    /// source is a region of, `PreparedAdjustments::color_noise_measurement`).
    given: bool,
}

impl GpuPyramid {
    /// Builds the pyramid of the `width` × `height` `input` (linear when
    /// `is_raw`, otherwise sRGB-encoded) and measures its noise; waits for
    /// the GPU to read the measured blocks back. `None` for images too small
    /// to filter (as `ChromaPyramid::build`).
    fn build(
        context: &GpuContext,
        pipelines: &ChromaPipelines,
        input: &wgpu::TextureView,
        width: u32,
        height: u32,
        is_raw: bool,
    ) -> Result<Option<Self>, String> {
        #[cfg(test)]
        if width == FAILING_PYRAMID_WIDTH.load(std::sync::atomic::Ordering::Relaxed) {
            return Err("GPU work did not finish (test)".to_string());
        }
        let block = 8;
        if width < 2 * block || height < 2 * block {
            return Ok(None);
        }
        let device = &context.device;
        let mut sizes = vec![[width.div_ceil(2), height.div_ceil(2)]];
        for l in 1..color_noise::LEVELS {
            let [w, h] = sizes[l - 1];
            sizes.push([w.div_ceil(2), h.div_ceil(2)]);
        }
        let rgba = wgpu::TextureFormat::Rgba32Float;
        let levels: Vec<wgpu::TextureView> = sizes
            .iter()
            .map(|size| empty_view(context, "Chroma pyramid level", *size, rgba))
            .collect();
        let means: Vec<wgpu::TextureView> = sizes
            .iter()
            .map(|size| empty_view(context, "Chroma pyramid linear means", *size, rgba))
            .collect();
        let mut encoder = device.create_command_encoder(&Default::default());
        let mut params = PyramidParams {
            fine_size: [width, height],
            out_size: sizes[0],
            is_raw: u32::from(is_raw),
            ..Default::default()
        };
        pyramid_pass(
            context,
            &mut encoder,
            &pipelines.first_level,
            Some(&params),
            &[
                (0, texture_view(input)),
                (4, texture_view(&levels[0])),
                (5, texture_view(&means[0])),
            ],
            sizes[0],
            8,
        );
        submit_and_wait(
            context,
            "colour noise pyramid level 1",
            u64::from(width) * u64::from(height),
            encoder,
        )?;
        let mut encoder = device.create_command_encoder(&Default::default());
        for l in 1..color_noise::LEVELS {
            params.fine_size = sizes[l - 1];
            params.out_size = sizes[l];
            pyramid_pass(
                context,
                &mut encoder,
                &pipelines.reduce_level,
                Some(&params),
                &[
                    (0, texture_view(&levels[l - 1])),
                    (2, texture_view(&means[l - 1])),
                    (4, texture_view(&levels[l])),
                    (5, texture_view(&means[l])),
                ],
                sizes[l],
                16,
            );
        }
        submit_and_wait(
            context,
            "colour noise pyramid levels",
            u64::from(width) * u64::from(height),
            encoder,
        )?;
        let mut encoder = device.create_command_encoder(&Default::default());
        // The measured blocks of each level's detail, one storage buffer
        // (each level's run aligned for its binding offset).
        let align = (context.limits.min_storage_buffer_offset_alignment as u64).max(16);
        let grids: Vec<(usize, usize, usize)> = (0..color_noise::LEVELS)
            .map(|l| {
                let [w, h] = if l == 0 {
                    [width, height]
                } else {
                    sizes[l - 1]
                };
                color_noise::measured_blocks(w as usize, h as usize)
            })
            .collect();
        let mut offsets = Vec::with_capacity(color_noise::LEVELS);
        let mut total = 0u64;
        for &(_, sw, sh) in &grids {
            offsets.push(total);
            total += ((sw * sh).max(1) as u64 * 16).div_ceil(align) * align;
        }
        let blocks = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Chroma pyramid blocks"),
            size: total,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        for (l, &(stride, sw, sh)) in grids.iter().enumerate() {
            if sw * sh == 0 {
                continue;
            }
            let params = PyramidParams {
                stride: stride as u32,
                blocks: [sw as u32, sh as u32],
                from_source: u32::from(l == 0),
                is_raw: u32::from(is_raw),
                ..Default::default()
            };
            let fine = if l == 0 { input } else { &levels[l - 1] };
            pyramid_pass(
                context,
                &mut encoder,
                &pipelines.block_stats,
                Some(&params),
                &[
                    (0, texture_view(fine)),
                    (1, texture_view(&levels[l])),
                    (
                        7,
                        wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: &blocks,
                            offset: offsets[l],
                            size: NonZero::new((sw * sh) as u64 * 16),
                        }),
                    ),
                ],
                [sw as u32, sh as u32],
                8,
            );
        }
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Chroma pyramid blocks readback"),
            size: total,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        encoder.copy_buffer_to_buffer(&blocks, 0, &readback, 0, total);
        gpu_submit::submit(
            &context.device,
            &context.queue,
            "colour noise measurement",
            u64::from(width) * u64::from(height),
            Some(encoder.finish()),
        );
        let (tx, mapped) = std::sync::mpsc::channel();
        readback
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = tx.send(result);
            });
        wait_without_blocking(&context.device, &context.queue, &mapped)?
            .map_err(|e| e.to_string())?;
        let measured = {
            let data = readback
                .slice(..)
                .get_mapped_range()
                .map_err(|e| e.to_string())?;
            let values: &[[f32; 4]] = bytemuck::cast_slice(&data);
            let per_level: [Vec<[f32; 4]>; color_noise::LEVELS] = std::array::from_fn(|l| {
                let (_, sw, sh) = grids[l];
                let start = (offsets[l] / 16) as usize;
                values[start..start + sw * sh].to_vec()
            });
            color_noise::NoiseMeasurement::from_blocks(&per_level)
        };
        readback.unmap();
        Ok(Some(Self {
            levels,
            sizes,
            measured,
            given: false,
        }))
    }

    /// Each coarse level's prepared detail, local energy, chroma-edge ratio
    /// and luminance-following part for `tuning` (as
    /// `ChromaPyramid::prepared`), and textures for its rebuilt levels.
    fn reconstruction(
        &self,
        context: &GpuContext,
        pipelines: &ChromaPipelines,
        tuning: &color_noise::Tuning,
    ) -> Result<ChromaReconstruction, String> {
        let rgba = wgpu::TextureFormat::Rgba32Float;
        let mut levels = Vec::new();
        let mut follow = Vec::new();
        let mut rebuilt = Vec::new();
        // One level at a time, each its own submission.
        for l in 1..color_noise::LEVELS {
            let mut encoder = context.device.create_command_encoder(&Default::default());
            let size = self.sizes[l - 1];
            let gradient = self.coherent_gradient(context, pipelines, &mut encoder, l);
            let prepared = empty_view(context, "Chroma prepared level", size, rgba);
            let following = empty_view(context, "Chroma luminance-following detail", size, rgba);
            self.prepare_level(
                context,
                pipelines,
                &mut encoder,
                tuning,
                (l, &gradient),
                (&prepared, &following),
                [0, size[1]],
            );
            levels.push(prepared);
            follow.push(following);
            rebuilt.push(empty_view(context, "Chroma rebuilt level", size, rgba));
            submit_and_wait(context, "colour noise level preparation", 0, encoder)?;
        }
        Ok(ChromaReconstruction {
            levels,
            follow,
            rebuilt,
            coarsest: self.levels[color_noise::LEVELS - 1].clone(),
            originals: self.levels[1..].to_vec(),
            tuning: *tuning,
            level1: self.levels[0].clone(),
        })
    }

    /// Encodes the coherent gradient of level `l` + 1, which preparing
    /// level `l` reads.
    fn coherent_gradient(
        &self,
        context: &GpuContext,
        pipelines: &ChromaPipelines,
        encoder: &mut wgpu::CommandEncoder,
        l: usize,
    ) -> wgpu::TextureView {
        let gradient = empty_view(
            context,
            "Chroma coherent gradient",
            self.sizes[l],
            wgpu::TextureFormat::R32Float,
        );
        pyramid_pass(
            context,
            encoder,
            &pipelines.coherent_gradient,
            None,
            &[
                (0, texture_view(&self.levels[l])),
                (6, texture_view(&gradient)),
            ],
            self.sizes[l],
            16,
        );
        gradient
    }

    /// Encodes the preparation of level `l` (detail, local energy,
    /// chroma-edge ratio and luminance-following part) for `tuning`, from
    /// the coherent `gradient` of the level below, for its `rows` [first,
    /// count] (the first a multiple of 16) into `prepared` and `following`,
    /// which hold those rows from their origin.
    #[allow(clippy::too_many_arguments)]
    fn prepare_level(
        &self,
        context: &GpuContext,
        pipelines: &ChromaPipelines,
        encoder: &mut wgpu::CommandEncoder,
        tuning: &color_noise::Tuning,
        (l, gradient): (usize, &wgpu::TextureView),
        (prepared, following): (&wgpu::TextureView, &wgpu::TextureView),
        [first_row, rows]: [u32; 2],
    ) {
        let noise = tuning.level_noise(&self.measured.noise);
        let luma_noise = self.measured.luma_noise;
        let params = PyramidParams {
            luma2: (tuning.luma_guard * luma_noise[l]).powi(2),
            edge2: (tuning.edge_guard * noise[l]).powi(2),
            steepness: tuning.steepness,
            regular: 25.0 * luma_noise[l].powi(2),
            offset: [0, first_row],
            profile: self.measured.profile,
            ..Default::default()
        };
        pyramid_pass(
            context,
            encoder,
            &pipelines.prepare_level,
            Some(&params),
            &[
                (0, texture_view(&self.levels[l - 1])),
                (1, texture_view(&self.levels[l])),
                (2, texture_view(gradient)),
                (4, texture_view(prepared)),
                (5, texture_view(following)),
            ],
            [self.sizes[l - 1][0], rows],
            16,
        );
    }

    /// The coarsest level smoothed by `sigma` samples (`ChromaPyramid::coarsest`);
    /// `None` where it stays as it is.
    fn coarsest(
        &self,
        context: &GpuContext,
        pipelines: &ChromaPipelines,
        sigma: f32,
        tuning: &color_noise::Tuning,
    ) -> Option<wgpu::TextureView> {
        let range =
            tuning.base_range * tuning.level_noise(&self.measured.noise)[color_noise::LEVELS - 1];
        if sigma <= 0.0 || range <= 0.0 {
            return None;
        }
        let size = self.sizes[color_noise::LEVELS - 1];
        let smoothed = empty_view(
            context,
            "Chroma level 5 (smoothed)",
            size,
            wgpu::TextureFormat::Rgba32Float,
        );
        let params = PyramidParams {
            radius: (2.0 * sigma).ceil() as i32,
            inv_s: 1.0 / (2.0 * sigma * sigma),
            inv_r: 1.0 / (2.0 * range * range),
            ..Default::default()
        };
        let mut encoder = context.device.create_command_encoder(&Default::default());
        pyramid_pass(
            context,
            &mut encoder,
            &pipelines.smooth_coarsest,
            Some(&params),
            &[
                (0, texture_view(&self.levels[color_noise::LEVELS - 1])),
                (4, texture_view(&smoothed)),
            ],
            size,
            16,
        );
        gpu_submit::submit(
            &context.device,
            &context.queue,
            "colour noise coarsest level",
            0,
            Some(encoder.finish()),
        );
        Some(smoothed)
    }
}

/// The pyramid a reconstruction is rebuilt from: built on the CPU
/// (versions 2–10) or on the GPU (version 11).
#[derive(Clone, Copy)]
enum PyramidRef<'a> {
    Cpu(&'a ChromaPyramid),
    Gpu(&'a GpuPyramid),
}

impl PyramidRef<'_> {
    fn noise(&self) -> [f32; color_noise::LEVELS] {
        match self {
            Self::Cpu(pyramid) => pyramid.noise,
            Self::Gpu(pyramid) => pyramid.measured.noise,
        }
    }

    fn profile(&self) -> [f32; color_noise::PROFILE_BINS] {
        match self {
            Self::Cpu(pyramid) => pyramid.profile,
            Self::Gpu(pyramid) => pyramid.measured.profile,
        }
    }

    /// Width and height of level `l` + 1.
    fn size(&self, l: usize) -> [u32; 2] {
        match self {
            Self::Cpu(pyramid) => [
                pyramid.levels[l].width.max(1) as u32,
                pyramid.levels[l].height.max(1) as u32,
            ],
            Self::Gpu(pyramid) => pyramid.sizes[l],
        }
    }
}

/// The recipe's colour noise settings, or None (and the cross-bilateral
/// filter) when the multi-scale filter does not apply.
fn color_noise_settings(
    global: &mut crate::image_processing::GlobalAdjustments,
) -> Option<color_noise::Settings> {
    if global.color_noise[0] <= 0.0 {
        return None;
    }
    let settings = color_noise::Settings {
        amount: global.color_noise_reduction,
        detail: global.noise_detail[2],
        smoothness: global.noise_detail[3],
    };
    if settings.amount <= 0.0 {
        global.color_noise[0] = 0.0;
        return None;
    }
    Some(settings)
}

/// Whether the recipe's luminance noise reduction uses the photo's
/// luminance noise by brightness: recipes of the multi-scale colour noise
/// reduction (`colorNoiseVersion` 2, also at Color 0) with luminance noise
/// reduction; earlier recipes render as before.
fn luma_profile_wanted(global: &crate::image_processing::GlobalAdjustments) -> bool {
    global.color_noise[0] > 0.0 && global.luma_noise_reduction > 0.0
}

/// Sets the luminance noise profile (`ChromaPyramid::luma_profile`) in the
/// uniforms.
fn set_luma_profile(
    global: &mut crate::image_processing::GlobalAdjustments,
    pyramid: &ChromaPyramid,
) {
    let p = pyramid.luma_profile;
    global.luma_noise_profile = [[p[0], p[1], p[2], p[3]], [p[4], p[5], p[6], p[7]]];
}

/// The colour noise version of a recipe's uniforms (`color_noise` x =
/// version − 1, set by `image_processing`) and its filter constants; read
/// before `color_noise_settings` may clear x.
pub fn color_noise_tuning(
    global: &crate::image_processing::GlobalAdjustments,
) -> (u64, color_noise::Tuning) {
    let version = global.color_noise[0].round().max(0.0) as u64 + 1;
    (version, color_noise::Tuning::for_version(version))
}

/// The thresholds for `settings`, set in the uniforms, the coarsest
/// level's smoothing (`Tuning::base_sigma`) and their key.
fn color_noise_thresholds(
    global: &mut crate::image_processing::GlobalAdjustments,
    settings: color_noise::Settings,
    measured: &[f32; color_noise::LEVELS],
    (version, tuning): &(u64, color_noise::Tuning),
) -> ([f32; color_noise::LEVELS], f32, ChromaKey) {
    let noise = tuning.level_noise(measured);
    let thresholds = tuning.thresholds(settings, &noise);
    let base_sigma = tuning.base_sigma(settings);
    let mut key: ChromaKey = [0; color_noise::LEVELS + 2];
    for (k, t) in key.iter_mut().zip(thresholds) {
        *k = t.to_bits();
    }
    key[color_noise::LEVELS] = tuning.steepness.to_bits();
    key[color_noise::LEVELS + 1] = *version as u32;
    global.color_noise[1] = thresholds[0];
    global.color_noise[2] = tuning.steepness;
    global.color_noise[3] = tuning.finest_edge2(&thresholds, &noise);
    global.color_noise_aware2 = tuning.finest_aware2(&thresholds, &noise);
    global.color_noise_aware_far = tuning.aware_far;
    (global.color_noise_guide, global.color_noise_guide_k2) = tuning.finest_guide_code();
    global.color_noise_speck = tuning.speck_strength(&thresholds, &noise);
    (thresholds, base_sigma, key)
}

impl ChromaGpu {
    /// Textures for an input texture holding `source` of a `width` x
    /// `height` photo, with level 1 and `rebuilt` (or level 1 again) for
    /// the level-1 `window`; computes the finest level's energy.
    #[allow(clippy::too_many_arguments)]
    fn new(
        context: &GpuContext,
        pipelines: &ChromaPipelines,
        input: &wgpu::TextureView,
        source: Roi,
        width: u32,
        height: u32,
        is_raw: bool,
        pyramid: &ChromaPyramid,
        rebuilt: Option<&color_noise::Plane>,
        window: [u32; 4],
    ) -> Self {
        let level1 = &pyramid.levels[0];
        let texels = pack_chroma(level1, rebuilt.unwrap_or(level1), window);
        let packed = float_texture(
            context,
            "Chroma level 1",
            window[2] as usize,
            window[3] as usize,
            wgpu::TextureFormat::Rgba16Float,
            Some(bytemuck::cast_slice(&texels)),
        );
        let packed_view = packed.create_view(&Default::default());
        let chroma = Self {
            key: None,
            window,
            packed,
            packed_view,
            energy_view: empty_view(
                context,
                "Chroma finest energy",
                [source.width, source.height],
                wgpu::TextureFormat::R32Float,
            ),
            reconstruction: None,
            gpu: false,
        };
        chroma.compute_energy(
            context,
            pipelines,
            input,
            source,
            [width, height],
            is_raw,
            [level1.width as u32, level1.height as u32],
            pyramid.profile,
        );
        chroma
    }

    /// Textures for the whole-photo input texture `input` of a `width` x
    /// `height` photo from its GPU pyramid ([`GpuPyramid`], version 11):
    /// level 1 packed and the finest level's energy.
    fn from_gpu_pyramid(
        context: &GpuContext,
        pipelines: &ChromaPipelines,
        input: &wgpu::TextureView,
        width: u32,
        height: u32,
        is_raw: bool,
        pyramid: &GpuPyramid,
    ) -> Result<Self, String> {
        let mut chroma = Self::packed_from_gpu_pyramid(context, pipelines, pyramid);
        chroma.compute_finest_energy(
            context,
            pipelines,
            input,
            [width, height],
            is_raw,
            pyramid.measured.profile,
        )?;
        Ok(chroma)
    }

    /// [`Self::from_gpu_pyramid`] without the finest level's energy (a
    /// placeholder until [`Self::compute_finest_energy`] allocates and
    /// computes it, so that a caller can free other textures first).
    fn packed_from_gpu_pyramid(
        context: &GpuContext,
        pipelines: &ChromaPipelines,
        pyramid: &GpuPyramid,
    ) -> Self {
        let [lw, lh] = pyramid.sizes[0];
        let packed = float_texture(
            context,
            "Chroma level 1",
            lw as usize,
            lh as usize,
            wgpu::TextureFormat::Rgba16Float,
            None,
        );
        let packed_view = packed.create_view(&Default::default());
        let chroma = Self {
            key: None,
            window: [0, 0, lw, lh],
            packed,
            packed_view,
            energy_view: empty_view(
                context,
                "Chroma finest energy (placeholder)",
                [1, 1],
                wgpu::TextureFormat::R32Float,
            ),
            reconstruction: None,
            gpu: true,
        };
        let mut encoder = context.device.create_command_encoder(&Default::default());
        chroma.encode_pack(
            context,
            pipelines,
            &mut encoder,
            &pyramid.levels[0],
            &pyramid.levels[0],
        );
        gpu_submit::submit(
            &context.device,
            &context.queue,
            "colour noise pack",
            0,
            Some(encoder.finish()),
        );
        chroma
    }

    /// The finest level's local energy of the whole-photo `input` of a
    /// `width` x `height` photo from the packed level 1 (xy), with the
    /// pyramid's measured noise `profile`.
    fn compute_finest_energy(
        &mut self,
        context: &GpuContext,
        pipelines: &ChromaPipelines,
        input: &wgpu::TextureView,
        [width, height]: [u32; 2],
        is_raw: bool,
        profile: [f32; color_noise::PROFILE_BINS],
    ) -> Result<(), String> {
        self.energy_view = empty_view(
            context,
            "Chroma finest energy",
            [width, height],
            wgpu::TextureFormat::R32Float,
        );
        let chroma = &*self;
        let mut encoder = context.device.create_command_encoder(&Default::default());
        // In bands of whole workgroup rows, one submission each.
        let band = (ENERGY_BAND_PIXELS / width.max(1)).max(16) / 16 * 16;
        let mut top = 0;
        while top < height {
            let rows = band.min(height - top);
            let params = PyramidParams {
                fine_size: [width, height],
                is_raw: u32::from(is_raw),
                offset: [0, top],
                profile,
                ..Default::default()
            };
            pyramid_pass(
                context,
                &mut encoder,
                &pipelines.finest_energy,
                Some(&params),
                &[
                    (0, texture_view(input)),
                    (1, texture_view(&chroma.packed_view)),
                    (6, texture_view(&chroma.energy_view)),
                ],
                [width, rows],
                16,
            );
            top += rows;
            let stage = std::mem::replace(
                &mut encoder,
                context.device.create_command_encoder(&Default::default()),
            );
            submit_and_wait(context, "colour noise rebuild stage", 0, stage)?;
        }
        drop(encoder);
        Ok(())
    }

    /// The finest level's local energy (color_noise.wgsl `finest_energy`)
    /// from `input` (holding `source` of a photo of `size`) and the packed
    /// level 1 (of `level_size`).
    #[allow(clippy::too_many_arguments)]
    fn compute_energy(
        &self,
        context: &GpuContext,
        pipelines: &ChromaPipelines,
        input: &wgpu::TextureView,
        source: Roi,
        size: [u32; 2],
        is_raw: bool,
        level_size: [u32; 2],
        profile: [f32; color_noise::PROFILE_BINS],
    ) {
        let params = ColorNoiseParams {
            source: [source.x, source.y, size[0], size[1]],
            level: [self.window[0], self.window[1], level_size[0], level_size[1]],
            is_raw: u32::from(is_raw),
            threshold2: 0.0,
            steepness: 0.0,
            edge2: 0.0,
            aware_inv2: 0.0,
            aware_far: 0.0,
            guide: 0.0,
            _pad: 0.0,
            profile,
        };
        let packed_view = &self.packed_view;
        let energy_view = &self.energy_view;
        let device = &context.device;
        let buffer = create_buffer_init(
            device,
            &wgpu::util::BufferInitDescriptor {
                label: Some("Colour noise params"),
                contents: bytemuck::bytes_of(&params),
                usage: wgpu::BufferUsages::UNIFORM,
            },
        );
        let group0 = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Chroma energy BG0"),
            layout: &pipelines.energy.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(input),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(packed_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: buffer.as_entire_binding(),
                },
            ],
        });
        let group1 = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Chroma energy BG1"),
            layout: &pipelines.energy.get_bind_group_layout(1),
            entries: &[wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(energy_view),
            }],
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&pipelines.energy);
            pass.set_bind_group(0, &group0, &[]);
            pass.set_bind_group(1, &group1, &[]);
            pass.dispatch_workgroups(source.width.div_ceil(16), source.height.div_ceil(16), 1);
        }
        gpu_submit::submit(
            &context.device,
            &context.queue,
            "colour noise energy",
            u64::from(source.width) * u64::from(source.height),
            Some(encoder.finish()),
        );
    }

    /// Rebuilds level 1 for `thresholds` on the CPU.
    fn rebuild_on_cpu(
        &mut self,
        context: &GpuContext,
        pyramid: &ChromaPyramid,
        thresholds: &[f32; color_noise::LEVELS],
        base_sigma: f32,
        tuning: &color_noise::Tuning,
    ) {
        let rebuilt = pyramid.reconstruct(thresholds, base_sigma, tuning);
        let texels = pack_chroma(&pyramid.levels[0], &rebuilt, self.window);
        write_whole_texture(context, &self.packed, bytemuck::cast_slice(&texels));
    }

    /// Rebuilds level 1 for `thresholds` on the GPU (whole photos only),
    /// from the coarse levels prepared on the CPU (`ChromaPyramid::prepared`)
    /// or on the GPU ([`GpuPyramid::reconstruction`]).
    fn rebuild_on_gpu(
        &mut self,
        context: &GpuContext,
        pipelines: &ChromaPipelines,
        pyramid: PyramidRef,
        thresholds: &[f32; color_noise::LEVELS],
        base_sigma: f32,
        tuning: &color_noise::Tuning,
    ) -> Result<(), String> {
        let device = &context.device;
        if self
            .reconstruction
            .as_ref()
            .is_some_and(|r| r.tuning != *tuning)
        {
            self.reconstruction = None;
        }
        if self.reconstruction.is_none() {
            self.reconstruction = Some(match pyramid {
                PyramidRef::Cpu(pyramid) => cpu_reconstruction(context, pyramid, tuning),
                PyramidRef::Gpu(pyramid) => pyramid.reconstruction(context, pipelines, tuning)?,
            });
        }
        let Some(reconstruction) = self.reconstruction.as_mut() else {
            unreachable!("set above");
        };
        let noise = tuning.level_noise(&pyramid.noise());
        let prepared_guide: Vec<bool> = match pyramid {
            PyramidRef::Cpu(pyramid) => pyramid
                .prepared(tuning)
                .levels
                .iter()
                .map(|level| !level.guide.is_empty())
                .collect(),
            PyramidRef::Gpu(_) => vec![false; color_noise::LEVELS - 1],
        };
        let smoothed = match pyramid {
            PyramidRef::Cpu(pyramid) => (base_sigma > 0.0).then(|| {
                chroma_plane_texture(
                    context,
                    &pyramid.coarsest(base_sigma, tuning),
                    "Chroma level 5 (smoothed)",
                )
            }),
            PyramidRef::Gpu(pyramid) => pyramid.coarsest(context, pipelines, base_sigma, tuning),
        };
        let mut encoder = device.create_command_encoder(&Default::default());
        for l in (1..color_noise::LEVELS).rev() {
            let params = ColorNoiseParams {
                guide: if prepared_guide[l - 1] { 1.0 } else { 0.0 },
                ..reconstruct_params(l, thresholds, &noise, tuning, pyramid.profile())
            };
            let coarser = if l == color_noise::LEVELS - 1 {
                smoothed.as_ref().unwrap_or(&reconstruction.coarsest)
            } else {
                &reconstruction.rebuilt[l]
            };
            encode_reconstruct(
                context,
                pipelines,
                &mut encoder,
                &params,
                ReconstructViews {
                    prepared: &reconstruction.levels[l - 1],
                    follow: &reconstruction.follow[l - 1],
                    coarser,
                    coarser_original: &reconstruction.originals[l - 1],
                    original: if l == 1 {
                        &reconstruction.level1
                    } else {
                        &reconstruction.originals[l - 2]
                    },
                    rebuilt: &reconstruction.rebuilt[l - 1],
                },
                pyramid.size(l - 1),
            );
        }
        let (level1, rebuilt) = (
            reconstruction.level1.clone(),
            reconstruction.rebuilt[0].clone(),
        );
        self.encode_pack(context, pipelines, &mut encoder, &level1, &rebuilt);
        gpu_submit::submit(
            &context.device,
            &context.queue,
            "colour noise rebuild",
            0,
            Some(encoder.finish()),
        );
        Ok(())
    }

    /// Rebuilds level 1 of an export from its GPU pyramid (version 11) for
    /// `thresholds` and packs it, as [`Self::rebuild_on_gpu`] does from
    /// [`GpuPyramid::reconstruction`], but keeps nothing: each coarse level's
    /// textures are freed once the finer level is rebuilt, and level 1 is
    /// prepared, rebuilt and packed in bands of rows, so its prepared,
    /// luminance-following and rebuilt textures (about 12 bytes per photo
    /// pixel whole) exist one band at a time. Every texel comes from the
    /// same passes and inputs as there (notes:
    /// benchmark-results/mem12-2026-11-17).
    fn rebuild_export_on_gpu(
        &mut self,
        context: &GpuContext,
        pipelines: &ChromaPipelines,
        pyramid: &GpuPyramid,
        thresholds: &[f32; color_noise::LEVELS],
        base_sigma: f32,
        tuning: &color_noise::Tuning,
    ) -> Result<(), String> {
        let rgba = wgpu::TextureFormat::Rgba32Float;
        let noise = tuning.level_noise(&pyramid.measured.noise);
        let profile = pyramid.measured.profile;
        let levels = &pyramid.levels;
        let mut coarser = pyramid
            .coarsest(context, pipelines, base_sigma, tuning)
            .unwrap_or_else(|| levels[color_noise::LEVELS - 1].clone());
        for l in (2..color_noise::LEVELS).rev() {
            let size = pyramid.sizes[l - 1];
            let mut encoder = context.device.create_command_encoder(&Default::default());
            let gradient = pyramid.coherent_gradient(context, pipelines, &mut encoder, l);
            let prepared = empty_view(context, "Chroma prepared level", size, rgba);
            let following = empty_view(context, "Chroma luminance-following detail", size, rgba);
            pyramid.prepare_level(
                context,
                pipelines,
                &mut encoder,
                tuning,
                (l, &gradient),
                (&prepared, &following),
                [0, size[1]],
            );
            let rebuilt = empty_view(context, "Chroma rebuilt level", size, rgba);
            encode_reconstruct(
                context,
                pipelines,
                &mut encoder,
                &reconstruct_params(l, thresholds, &noise, tuning, profile),
                ReconstructViews {
                    prepared: &prepared,
                    follow: &following,
                    coarser: &coarser,
                    coarser_original: &levels[l],
                    original: &levels[l - 1],
                    rebuilt: &rebuilt,
                },
                size,
            );
            submit_and_wait(context, "colour noise export preparation", 0, encoder)?;
            coarser = rebuilt;
        }
        let [width, height] = pyramid.sizes[0];
        let band_rows = (REBUILD_BAND_TEXELS / width.max(1)).max(16) / 16 * 16;
        let band = [width, band_rows.min(height)];
        let prepared = empty_view(context, "Chroma prepared level 1 (band)", band, rgba);
        let following = empty_view(context, "Chroma following level 1 (band)", band, rgba);
        let rebuilt = empty_view(context, "Chroma rebuilt level 1 (band)", band, rgba);
        let mut encoder = context.device.create_command_encoder(&Default::default());
        let gradient = pyramid.coherent_gradient(context, pipelines, &mut encoder, 1);
        let mut first_row = 0;
        while first_row < height {
            let rows = band[1].min(height - first_row);
            pyramid.prepare_level(
                context,
                pipelines,
                &mut encoder,
                tuning,
                (1, &gradient),
                (&prepared, &following),
                [first_row, rows],
            );
            let params = ColorNoiseParams {
                level: [0, first_row, 0, 0],
                ..reconstruct_params(1, thresholds, &noise, tuning, profile)
            };
            encode_reconstruct(
                context,
                pipelines,
                &mut encoder,
                &params,
                ReconstructViews {
                    prepared: &prepared,
                    follow: &following,
                    coarser: &coarser,
                    coarser_original: &levels[1],
                    original: &levels[0],
                    rebuilt: &rebuilt,
                },
                [width, rows],
            );
            self.encode_pack_band(
                context,
                pipelines,
                &mut encoder,
                &levels[0],
                &rebuilt,
                &params,
                rows,
            );
            first_row += rows;
            let stage = std::mem::replace(
                &mut encoder,
                context.device.create_command_encoder(&Default::default()),
            );
            submit_and_wait(context, "colour noise export rebuild stage", 0, stage)?;
        }
        Ok(())
    }

    /// Packs `rows` rows of level 1 from `params.level`'s row on, their
    /// reconstruction in `rebuilt` from its origin (color_noise.wgsl
    /// `pack_band`).
    #[allow(clippy::too_many_arguments)]
    fn encode_pack_band(
        &self,
        context: &GpuContext,
        pipelines: &ChromaPipelines,
        encoder: &mut wgpu::CommandEncoder,
        level1: &wgpu::TextureView,
        rebuilt: &wgpu::TextureView,
        params: &ColorNoiseParams,
        rows: u32,
    ) {
        let device = &context.device;
        let buffer = create_buffer_init(
            device,
            &wgpu::util::BufferInitDescriptor {
                label: Some("Colour noise band params"),
                contents: bytemuck::bytes_of(params),
                usage: wgpu::BufferUsages::UNIFORM,
            },
        );
        let group0 = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Chroma pack band BG0"),
            layout: &pipelines.pack_band.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(level1),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(rebuilt),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: buffer.as_entire_binding(),
                },
            ],
        });
        let packed_storage = self.packed.create_view(&Default::default());
        let group1 = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Chroma pack band BG1"),
            layout: &pipelines.pack_band.get_bind_group_layout(1),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&packed_storage),
            }],
        });
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipelines.pack_band);
        pass.set_bind_group(0, &group0, &[]);
        pass.set_bind_group(1, &group1, &[]);
        pass.dispatch_workgroups(self.packed.size().width.div_ceil(16), rows.div_ceil(16), 1);
    }

    /// Packs `level1` (xy) and its reconstruction `rebuilt` (xy) into the
    /// texture the renderer reads (color_noise.wgsl `pack_finest`).
    fn encode_pack(
        &self,
        context: &GpuContext,
        pipelines: &ChromaPipelines,
        encoder: &mut wgpu::CommandEncoder,
        level1: &wgpu::TextureView,
        rebuilt: &wgpu::TextureView,
    ) {
        let device = &context.device;
        let group0 = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Chroma pack BG0"),
            layout: &pipelines.pack.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(level1),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(rebuilt),
                },
            ],
        });
        let packed_storage = self.packed.create_view(&Default::default());
        let group1 = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Chroma pack BG1"),
            layout: &pipelines.pack.get_bind_group_layout(1),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&packed_storage),
            }],
        });
        {
            let size = self.packed.size();
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&pipelines.pack);
            pass.set_bind_group(0, &group0, &[]);
            pass.set_bind_group(1, &group1, &[]);
            pass.dispatch_workgroups(size.width.div_ceil(16), size.height.div_ceil(16), 1);
        }
    }
}

/// The prepared levels of a CPU pyramid as textures, and textures for its
/// rebuilt levels ([`ChromaGpu::rebuild_on_gpu`]).
fn cpu_reconstruction(
    context: &GpuContext,
    pyramid: &ChromaPyramid,
    tuning: &color_noise::Tuning,
) -> ChromaReconstruction {
    let prepared = pyramid.prepared(tuning);
    let rgba = |data: Vec<[f32; 4]>, width: usize, height: usize, label: &str| {
        float_texture(
            context,
            label,
            width,
            height,
            wgpu::TextureFormat::Rgba32Float,
            Some(bytemuck::cast_slice(&data)),
        )
        .create_view(&Default::default())
    };
    let levels = prepared
        .levels
        .iter()
        .map(|level| {
            let data = (0..level.width * level.height)
                .map(|i| {
                    let d = level.detail[i];
                    [d[0], d[1], level.size2[i], level.edge[i]]
                })
                .collect();
            rgba(data, level.width, level.height, "Chroma prepared level")
        })
        .collect();
    let follow = prepared
        .levels
        .iter()
        .map(|level| {
            // The aware expansion's guide, where the tuning has one.
            let data = level
                .follow
                .iter()
                .enumerate()
                .map(|(i, f)| match level.guide.get(i) {
                    Some(g) => [f[0], f[1], g[0], g[1]],
                    None => [f[0], f[1], 0.0, 0.0],
                })
                .collect();
            rgba(
                data,
                level.width,
                level.height,
                "Chroma luminance-following detail",
            )
        })
        .collect();
    let rebuilt = prepared
        .levels
        .iter()
        .map(|level| {
            float_texture(
                context,
                "Chroma rebuilt level",
                level.width,
                level.height,
                wgpu::TextureFormat::Rgba32Float,
                None,
            )
            .create_view(&Default::default())
        })
        .collect();
    let originals = pyramid.levels[1..]
        .iter()
        .map(|level| chroma_plane_texture(context, level, "Chroma level (unfiltered)"))
        .collect();
    ChromaReconstruction {
        levels,
        follow,
        rebuilt,
        coarsest: chroma_plane_texture(
            context,
            &pyramid.levels[color_noise::LEVELS - 1],
            "Chroma level 5",
        ),
        originals,
        level1: chroma_plane_texture(context, &pyramid.levels[0], "Chroma level 1 (f32)"),
        tuning: *tuning,
    }
}

/// The uniforms of rebuilding level `l` (color_noise.wgsl
/// `reconstruct_level`) for `thresholds`, with the plain guide.
fn reconstruct_params(
    l: usize,
    thresholds: &[f32; color_noise::LEVELS],
    noise: &[f32; color_noise::LEVELS],
    tuning: &color_noise::Tuning,
    profile: [f32; color_noise::PROFILE_BINS],
) -> ColorNoiseParams {
    ColorNoiseParams {
        source: [0; 4],
        level: [0; 4],
        is_raw: 0,
        threshold2: thresholds[l] * thresholds[l],
        steepness: tuning.steepness,
        edge2: tuning.edge_scale2(l, thresholds[l], noise),
        aware_inv2: tuning.aware_inv2(l, thresholds, noise),
        aware_far: tuning.aware_far,
        guide: 0.0,
        _pad: 0.0,
        profile,
    }
}

/// What rebuilding a level reads and writes (color_noise.wgsl
/// `reconstruct_level`).
struct ReconstructViews<'a> {
    /// The prepared level and its luminance-following part (of a band of
    /// rows when `params.level` gives its origin).
    prepared: &'a wgpu::TextureView,
    follow: &'a wgpu::TextureView,
    /// The coarser level rebuilt (or the coarsest, maybe smoothed) and as
    /// it is.
    coarser: &'a wgpu::TextureView,
    coarser_original: &'a wgpu::TextureView,
    /// The level itself as it is (whole).
    original: &'a wgpu::TextureView,
    /// The level rebuilt (the band's rows when `prepared` holds a band).
    rebuilt: &'a wgpu::TextureView,
}

/// Encodes rebuilding a level over `size` (its prepared texture's).
fn encode_reconstruct(
    context: &GpuContext,
    pipelines: &ChromaPipelines,
    encoder: &mut wgpu::CommandEncoder,
    params: &ColorNoiseParams,
    views: ReconstructViews,
    [size, rows]: [u32; 2],
) {
    let device = &context.device;
    let buffer = create_buffer_init(
        device,
        &wgpu::util::BufferInitDescriptor {
            label: Some("Colour noise level params"),
            contents: bytemuck::bytes_of(params),
            usage: wgpu::BufferUsages::UNIFORM,
        },
    );
    let view = wgpu::BindingResource::TextureView;
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("Chroma reconstruct BG"),
        layout: &pipelines.reconstruct.get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: view(views.prepared),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: view(views.coarser),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: view(views.rebuilt),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: view(views.follow),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: view(views.coarser_original),
            },
            wgpu::BindGroupEntry {
                binding: 6,
                resource: view(views.original),
            },
        ],
    });
    let mut pass = encoder.begin_compute_pass(&Default::default());
    pass.set_pipeline(&pipelines.reconstruct);
    pass.set_bind_group(0, &group, &[]);
    pass.dispatch_workgroups(size.div_ceil(16), rows.div_ceil(16), 1);
}

/// Level-1 texels per band of an export's level-1 rebuild
/// ([`ChromaGpu::rebuild_export_on_gpu`]): 16 MB per Rgba32Float texture.
const REBUILD_BAND_TEXELS: u32 = 1 << 20;

/// Level 1 of the colour noise pyramid rebuilt on the CPU for a set of
/// thresholds, packed as [`ChromaGpu::rebuild_on_cpu`] writes it.
struct RebuiltChroma {
    key: ChromaKey,
    texels: Vec<f16>,
}

/// The CPU reconstruction an export render of `cache` needs
/// ([`prepare_color_noise`], not interactive), done before the render takes
/// the GPU processor: it took about a quarter of an export's turn there,
/// which the Develop view and the other photos waited for (notes:
/// parity-gaps/G44). `None` when the render needs none or already has it.
fn rebuild_color_noise_ahead(
    cache: &GpuImageCache,
    adjustments: &crate::image_processing::PreparedAdjustments,
) -> Option<RebuiltChroma> {
    // As `prepare_color_noise`, on a copy of the uniforms.
    let mut global = adjustments.uniforms.global;
    let luma_profile = luma_profile_wanted(&global);
    let versioned = color_noise_tuning(&global);
    if versioned.1.gpu_pyramid {
        return None;
    }
    let settings = color_noise_settings(&mut global)?;
    let pyramid = cache.chroma.as_ref()?;
    // A region's pyramid takes the whole photograph's measurement
    // (`prepare_color_noise`), not yet applied to the cached one.
    let given = adjustments.color_noise_measurement.as_deref().copied();
    if given.is_some_and(|m| m != pyramid.measurement()) {
        return None;
    }
    if luma_profile {
        set_luma_profile(&mut global, pyramid);
    }
    let (thresholds, base_sigma, key) =
        color_noise_thresholds(&mut global, settings, &pyramid.noise, &versioned);
    if cache
        .chroma_gpu
        .as_ref()
        .is_some_and(|chroma| chroma.key == Some(key))
    {
        return None;
    }
    #[cfg(feature = "performance-profiling")]
    let _stage = crate::performance::PerformanceStage::new("color_noise_reconstruct");
    let level1 = &pyramid.levels[0];
    let rebuilt = pyramid.reconstruct(&thresholds, base_sigma, &versioned.1);
    let window = [0, 0, level1.width as u32, level1.height as u32];
    Some(RebuiltChroma {
        key,
        texels: pack_chroma(level1, &rebuilt, window),
    })
}

/// Readies the multi-scale colour noise reduction of a whole-photo render:
/// builds the source's chroma pyramid if needed (from `source`, the CPU
/// pixels of the uploaded texture), rebuilds level 1 for the recipe's
/// thresholds (on the GPU for display frames of sources up to
/// [`GPU_RECONSTRUCTION_MAX_PIXELS`], else on the CPU) and sets the finest
/// threshold in the uniforms. Without a pyramid, or at Color 0, the recipe
/// falls back to the cross-bilateral filter (masks with colour noise
/// reduction use it too). `rebuilt` is level 1 rebuilt ahead
/// ([`rebuild_color_noise_ahead`]), used when it is for these thresholds.
fn prepare_color_noise(
    context: &GpuContext,
    processor: &GpuProcessor,
    cache: &mut GpuImageCache,
    source: Option<&DynamicImage>,
    adjustments: &mut crate::image_processing::PreparedAdjustments,
    interactive: bool,
    rebuilt: Option<RebuiltChroma>,
) -> Result<Option<(wgpu::TextureView, wgpu::TextureView)>, String> {
    let given = adjustments.color_noise_measurement.as_deref().copied();
    let global = &mut adjustments.uniforms.global;
    let luma_profile = luma_profile_wanted(global);
    let versioned = color_noise_tuning(global);
    let settings = color_noise_settings(global);
    if settings.is_none() && !luma_profile {
        return Ok(None);
    }
    if versioned.1.gpu_pyramid {
        return prepare_color_noise_on_gpu(
            context,
            processor,
            cache,
            adjustments,
            interactive,
            (settings, luma_profile),
            versioned,
        );
    }
    // Level 1 and its energy of the GPU pyramid (version 11) are not the
    // CPU pyramid's.
    if cache.chroma_gpu.as_ref().is_some_and(|chroma| chroma.gpu) {
        cache.chroma_gpu = None;
    }
    // A pyramid built for another version's levels (square-root or linear
    // means, `Tuning::linear_means`) is built again while the source pixels
    // exist; only its chroma differs, so without them it still serves.
    if source.is_some()
        && cache
            .chroma
            .as_ref()
            .is_some_and(|p| p.linear_means != versioned.1.linear_means)
    {
        cache.chroma = None;
        cache.chroma_gpu = None;
    }
    if cache.chroma.is_none() {
        #[cfg(feature = "performance-profiling")]
        let _stage = crate::performance::PerformanceStage::new("color_noise_pyramid");
        cache.chroma = source
            .and_then(|image| {
                ChromaPyramid::build_for(image, global.is_raw_image != 0, &versioned.1)
            })
            .map(Arc::new);
        cache.chroma_given = None;
    }
    // A region of a photograph filters with the whole photograph's
    // measurement, so that it renders as those pixels of the whole do.
    if given != cache.chroma_given.as_deref().copied() {
        cache.chroma_gpu = None;
        match (given, cache.chroma.as_ref()) {
            (Some(given), Some(pyramid)) => {
                cache.chroma = Some(Arc::new(pyramid.with_measurement(&given)));
                cache.chroma_given = Some(Box::new(given));
            }
            (Some(_), None) => {}
            // Its own measurement again: built again from the source.
            (None, _) => {
                if source.is_some() {
                    cache.chroma = source
                        .and_then(|image| {
                            ChromaPyramid::build_for(image, global.is_raw_image != 0, &versioned.1)
                        })
                        .map(Arc::new);
                    cache.chroma_given = None;
                }
            }
        }
    }
    let Some(pyramid) = cache.chroma.clone() else {
        log::warn!("No chroma pyramid for the render source; colour noise reduction falls back");
        global.color_noise[0] = 0.0;
        return Ok(None);
    };
    if luma_profile {
        set_luma_profile(global, &pyramid);
    }
    let Some(settings) = settings else {
        return Ok(None);
    };
    let Some(pipelines) = processor.chroma_pipelines.as_ref() else {
        return Ok(None);
    };
    let (thresholds, base_sigma, key) =
        color_noise_thresholds(global, settings, &pyramid.noise, &versioned);
    let tuning = versioned.1;
    let level1 = &pyramid.levels[0];
    let window = [0, 0, level1.width as u32, level1.height as u32];
    global.color_noise_window = window;
    let on_gpu = interactive && level1.data.len() <= GPU_RECONSTRUCTION_MAX_PIXELS;
    let chroma = cache.chroma_gpu.get_or_insert_with(|| {
        Box::new(ChromaGpu::new(
            context,
            pipelines,
            &cache.texture_view,
            Roi {
                x: 0,
                y: 0,
                width: cache.width,
                height: cache.height,
            },
            cache.width,
            cache.height,
            global.is_raw_image != 0,
            &pyramid,
            None,
            window,
        ))
    });
    if chroma.key != Some(key) {
        #[cfg(feature = "performance-profiling")]
        let _stage = crate::performance::PerformanceStage::new("color_noise_reconstruct");
        if on_gpu {
            chroma.rebuild_on_gpu(
                context,
                pipelines,
                PyramidRef::Cpu(&pyramid),
                &thresholds,
                base_sigma,
                &tuning,
            )?;
        } else if let Some(rebuilt) = rebuilt.filter(|rebuilt| rebuilt.key == key) {
            write_whole_texture(
                context,
                &chroma.packed,
                bytemuck::cast_slice(&rebuilt.texels),
            );
        } else {
            chroma.rebuild_on_cpu(context, &pyramid, &thresholds, base_sigma, &tuning);
        }
        chroma.key = Some(key);
    }
    Ok(Some((
        chroma.packed_view.clone(),
        chroma.energy_view.clone(),
    )))
}

/// [`prepare_color_noise`] for version 11 (`Tuning::gpu_pyramid`): the
/// pyramid is built, measured and rebuilt on the GPU from the input texture,
/// for display frames and exports alike. Exports free the pyramid's levels
/// once level 1 is rebuilt. `luma_profile`: whether the luminance noise
/// reduction takes the photo's luminance noise profile (read before
/// `color_noise_settings` cleared the version at Color 0).
fn prepare_color_noise_on_gpu(
    context: &GpuContext,
    processor: &GpuProcessor,
    cache: &mut GpuImageCache,
    adjustments: &mut crate::image_processing::PreparedAdjustments,
    interactive: bool,
    (settings, luma_profile): (Option<color_noise::Settings>, bool),
    versioned: (u64, color_noise::Tuning),
) -> Result<Option<(wgpu::TextureView, wgpu::TextureView)>, String> {
    let given = adjustments.color_noise_measurement.as_deref().copied();
    let global = &mut adjustments.uniforms.global;
    let is_raw = global.is_raw_image != 0;
    if cache.chroma_gpu.as_ref().is_some_and(|chroma| !chroma.gpu) {
        cache.chroma_gpu = None;
    }
    let pipelines = processor.chroma_pipelines.as_ref();
    // Levels that filter with another photograph's measurement are measured
    // again from the source when their own is wanted.
    if given.is_none() && cache.chroma_levels.as_ref().is_some_and(|p| p.given) {
        cache.chroma_levels = None;
        cache.chroma_gpu = None;
    }
    if cache.chroma_levels.is_none()
        && let Some(pipelines) = pipelines
    {
        #[cfg(feature = "performance-profiling")]
        let _stage = crate::performance::PerformanceStage::new("color_noise_pyramid");
        // A failure fails the render: exporting with another filter than
        // the recipe's would go unnoticed.
        cache.chroma_levels = GpuPyramid::build(
            context,
            pipelines,
            &cache.texture_view,
            cache.width,
            cache.height,
            is_raw,
        )
        .inspect_err(|e| log::error!("Colour noise pyramid failed: {e}"))?
        .map(Box::new);
    }
    // A region of a photograph filters with the whole photograph's
    // measurement, so that it renders as those pixels of the whole do.
    if let (Some(given), Some(pyramid)) = (given, cache.chroma_levels.as_deref_mut())
        && pyramid.measured != given
    {
        pyramid.measured = given;
        pyramid.given = true;
        cache.chroma_gpu = None;
    }
    // Without its passes (they failed to compile with the processor, which
    // logged it) or for photos too small to filter, as without a pyramid on
    // the CPU.
    let (Some(pipelines), Some(pyramid)) = (pipelines, cache.chroma_levels.as_deref()) else {
        log::warn!("No chroma pyramid for the render source; colour noise reduction falls back");
        global.color_noise[0] = 0.0;
        return Ok(None);
    };
    if luma_profile {
        let p = pyramid.measured.luma_profile;
        global.luma_noise_profile = [[p[0], p[1], p[2], p[3]], [p[4], p[5], p[6], p[7]]];
    }
    let Some(settings) = settings else {
        if !interactive {
            cache.chroma_levels = None;
        }
        return Ok(None);
    };
    let (thresholds, base_sigma, key) =
        color_noise_thresholds(global, settings, &pyramid.measured.noise, &versioned);
    let [lw, lh] = pyramid.sizes[0];
    global.color_noise_window = [0, 0, lw, lh];
    if cache.chroma_gpu.is_none() {
        cache.chroma_gpu = Some(Box::new(ChromaGpu::from_gpu_pyramid(
            context,
            pipelines,
            &cache.texture_view,
            cache.width,
            cache.height,
            is_raw,
            pyramid,
        )?));
    }
    let Some(chroma) = cache.chroma_gpu.as_mut() else {
        unreachable!("set above");
    };
    if chroma.key != Some(key) {
        #[cfg(feature = "performance-profiling")]
        let _stage = crate::performance::PerformanceStage::new("color_noise_reconstruct");
        if interactive {
            chroma.rebuild_on_gpu(
                context,
                pipelines,
                PyramidRef::Gpu(pyramid),
                &thresholds,
                base_sigma,
                &versioned.1,
            )?;
        } else {
            chroma.rebuild_export_on_gpu(
                context,
                pipelines,
                pyramid,
                &thresholds,
                base_sigma,
                &versioned.1,
            )?;
        }
        chroma.key = Some(key);
    }
    let views = (chroma.packed_view.clone(), chroma.energy_view.clone());
    if !interactive {
        // An export renders once: the levels (about 1.3 times the input
        // texture's memory) are not kept beside the packed level 1.
        chroma.reconstruction = None;
        cache.chroma_levels = None;
        // Freed before the render allocates its output.
        free_dropped_resources(&context.device);
    }
    Ok(Some(views))
}

pub struct GpuProcessorState {
    pub processor: GpuProcessor,
    pub width: u32,
    pub height: u32,
}

/// Where a caller keeps its GPU processor (created on its first render).
pub type GpuProcessorSlot = ProcessorSlot<Option<GpuProcessorState>>;

pub struct AnalyticsJob {
    pub path: String,
    pub image: Arc<AnalyticsImage>,
    pub compute_waveform: bool,
    pub active_waveform_channel: Option<String>,
    /// From a drag's frame (`AnalyticsConfig::interactive`).
    pub interactive: bool,
    /// The clipping sides the render found (`analytics_output`).
    pub clipped: ClippedSides,
    /// The output space the image is encoded in (the shown one).
    pub space: OutputColorSpace,
    /// Soft-proof space active when this frame was rendered (`output_space[1]`),
    /// `None` when soft proofing is off.
    pub proof_space: Option<OutputColorSpace>,
    /// Whether the Soft Proof gamut warning (`output_space[2]`) was active when
    /// this frame was rendered.
    pub proof_warning: bool,
    /// True when the frame is the uncropped/unstraightened Crop-tool preview
    /// rather than the photo's final rendition.
    pub crop_edit: bool,
    /// The request's place in the order the frames asked for analytics
    /// (`AnalyticsConfig::generation`).
    pub generation: u64,
    /// The frame's layer masks (`AnalyticsConfig::layer_masks`).
    pub layer_masks: LayerMasks,
    /// Per layer, other renders' clipping marks under its mask
    /// (`AnalyticsConfig::also_clipped_layers`).
    pub also_clipped_layers: LayerClipMarks,
}

pub struct AnalyticsConfig {
    pub path: String,
    pub compute_waveform: bool,
    pub active_waveform_channel: Option<String>,
    /// Asked by a frame of a drag: the scopes then must not take the CPUs
    /// the next frames need.
    pub interactive: bool,
    pub sender: AnalyticsSink,
    /// Rises with each frame that asks for analytics: a job of an older
    /// request that arrives after a newer one's (the zoomed drag's
    /// full-frame scope render runs beside the frames) is dropped.
    pub generation: u64,
    /// Clipping found by other renders of the same frame, added to this
    /// render's (the zoomed drag's block extremes, [`render_scope_clip_marks`]).
    pub also_clipped: ClippedSides,
    /// The frame's layer masks by layer id, at the frame's size: the scopes
    /// can count one layer's pixels only (src-tauri `scope_view.rs`).
    pub layer_masks: LayerMasks,
    /// Per layer, the clipping marks other renders of the frame found under
    /// its mask (the zoomed drag's block extremes), for scopes limited to it.
    pub also_clipped_layers: LayerClipMarks,
    /// True when the frame is the uncropped/unstraightened Crop-tool preview.
    pub crop_edit: bool,
}

/// Where a render's analytics go.
pub enum AnalyticsSink {
    /// The scopes' worker (histogram, waveform, clipping marks).
    Scopes(LatestJobSender<AnalyticsJob>),
    /// Only the clipping marks, to the caller ([`render_scope_clip_marks`]).
    ClipMarks(std::sync::mpsc::Sender<ClipMarks>),
}

/// A render's clipping marks: their union and each pixel's (the alpha of
/// `analytics_output`, [`ClippedSides::from_marks`]), row-major at the
/// render's size, so a caller can find the marks under a layer's mask.
pub struct ClipMarks {
    pub all: ClippedSides,
    pub per_pixel: Vec<u8>,
}

impl From<LatestJobSender<AnalyticsJob>> for AnalyticsSink {
    fn from(sender: LatestJobSender<AnalyticsJob>) -> Self {
        Self::Scopes(sender)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RenderOutputPrecision {
    #[default]
    EightBit,
    SixteenBit,
}

/// One output of an export render with several
/// ([`process_and_get_dynamic_images`]): its precision and output colour
/// space, as `GlobalAdjustments::output_space` and `output_matrix`.
#[derive(Clone, Copy, Debug)]
pub struct RenderOutput {
    pub precision: RenderOutputPrecision,
    pub output_space: [u32; 4],
    pub output_matrix: crate::image_processing::GpuMat3,
}

/// Where a render's tiles go: the output tile read back for one output and,
/// for deferred outputs, the encode pass that fills it.
struct TileTarget<'a, 's> {
    texture: &'a wgpu::Texture,
    bytes_per_pixel: u32,
    /// The whole output, or with `stream` one band of rows (a tile's height).
    pixels: RenderedPixels,
    pending: Option<(PendingReadback, TilePlacement)>,
    encode: Option<(&'a wgpu::ComputePipeline, wgpu::BindGroup, RenderOutput)>,
    stream: Option<RowStream<'s>>,
    /// The output row `pixels` starts at when streamed.
    band_start: u32,
}

impl TileTarget<'_, '_> {
    /// Copies a read-back tile into the output pixels and, when streamed,
    /// hands the band of rows on once its last tile is in (tiles are read
    /// back row by row, left to right).
    fn store(
        &mut self,
        tile: TilePlacement,
        out_width: u32,
        rows: &[u8],
        stride: usize,
    ) -> Result<(), String> {
        let Some(stream) = self.stream.as_mut() else {
            store_tile(&mut self.pixels, tile, out_width, rows, stride);
            return Ok(());
        };
        let in_band = TilePlacement {
            y: tile.y - self.band_start,
            ..tile
        };
        store_tile(&mut self.pixels, in_band, out_width, rows, stride);
        if tile.x + tile.width == out_width {
            stream(self.pixels.band(self.band_start, out_width, tile.height))?;
            self.band_start += tile.height;
        }
        Ok(())
    }
}

/// Rows of an export render, handed on as they are read back
/// ([`RowStream`]): `rows` rows of `width` RGBA pixels from `first_row` on.
pub struct RowBand<'a> {
    pub first_row: u32,
    pub width: u32,
    pub rows: u32,
    pub pixels: BandPixels<'a>,
}

/// RGBA samples of a [`RowBand`] at the render's precision.
pub enum BandPixels<'a> {
    U8(&'a [u8]),
    U16(&'a [u16]),
}

/// Receives an export render's rows top to bottom, in bands of a tile's
/// height, so that the render holds one band instead of the whole photo
/// (8 bytes a pixel at 16 bit; notes: benchmark-results/mem14-2026-11-17).
/// An error stops the render.
pub type RowStream<'a> = &'a mut dyn FnMut(RowBand<'_>) -> Result<(), String>;

/// Shader family for a CPU-readback render.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ReadbackShader<'a> {
    /// Exact export arithmetic.
    #[default]
    Export,
    /// The display variants (prepared layers, curve tables). Within one 8-bit
    /// level of exports in the tested cases, but much faster for many layers.
    /// For previews such as thumbnails, never for exports; 8-bit only.
    Display,
    /// Foreground browser previews: display arithmetic with retained mask,
    /// blur and detail intermediates. Background jobs must not evict these.
    Preview,
    /// Related foreground probes share the same pipeline selection.
    PreviewPinned(&'a PreviewPipelinePin),
    /// Native preview or thumbnail with a per-photo shader decision.
    Checked(&'a PreviewCheck),
}

/// A pinned preview read reached a replacement processor. The caller can
/// discard the incomplete pair and sample again.
pub const PREVIEW_PROCESSOR_CHANGED: &str = "The preview processor changed while sampling.";

/// Pipeline selection for one set of probes of the same preview recipe.
#[derive(Debug, Default)]
pub struct PreviewPipelinePin {
    selected: std::cell::OnceCell<(wgpu::BindGroupLayout, wgpu::ComputePipeline, bool)>,
}

impl PartialEq for PreviewPipelinePin {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}

impl Eq for PreviewPipelinePin {}

pub struct RenderRequest<'a> {
    pub adjustments: rawtonic_engine::image_processing::PreparedAdjustments,
    pub mask_bitmaps: &'a [Arc<MaskBitmap>],
    pub lut: Option<Arc<Lut>>,
    pub roi: Option<Roi>,
}

#[repr(C)]
#[derive(Debug, Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
pub struct DisplayTransform {
    pub rect: [f32; 4],
    pub clip: [f32; 4],
    pub window: [f32; 2],
    pub image_size: [f32; 2],
    pub texture_size: [f32; 2],
    pub pixelated: f32,
    /// Clockwise rotation of the image about the rect's centre, in radians
    /// (crop editing shows the straighten angle without re-rendering).
    pub rotation: f32,
    pub bg_primary: [f32; 4],
    pub bg_secondary: [f32; 4],
    /// Mask overlay colour (rgb) and opacity (a), all 0–1.
    pub overlay_color: [f32; 4],
    /// x: 0 no overlay, 1 coloured, 2 grayscale mask. Rest padding.
    pub overlay_mode: [f32; 4],
    /// Native region: origin in photo pixels, enabled, has a matching backdrop.
    pub region: [f32; 4],
    /// Screen area that may show the image (x, y, w, h); zero width = no
    /// limit beyond `rect`. Crop editing clips the rotated image to its box.
    pub box_rect: [f32; 4],
    /// Before/after split: x 1 while it shows, y the divider's screen coordinate
    /// (device pixels, the unit of `rect`), z 1 for top/bottom. Set by `render`.
    pub split: [f32; 4],
    /// Native region: the part of its texture that is rendered (x, y, w, h).
    pub region_shown: [f32; 4],
    /// The frame moved to the perspective asked for (`moved_frame::Moved`;
    /// columns, each padded). Set by `render`.
    pub to_photo: [[f32; 4]; 3],
    pub to_frame: [[f32; 4]; 3],
    /// x: 0 as developed, 1 moved. y, outside the photograph: 0 what the
    /// frame shows there, 1 the photograph's edge pixels, 2 the frame's
    /// colour at zw, 3 black.
    pub moved: [f32; 4],
}

impl DisplayTransform {
    fn set_moved(&mut self, moved: Option<Moved>) {
        let Some(moved) = moved else {
            self.moved = [0.0; 4];
            return;
        };
        let columns = |rows: [[f32; 3]; 3]| {
            std::array::from_fn(|c| [rows[0][c], rows[1][c], rows[2][c], 0.0])
        };
        self.to_photo = columns(moved.to_photo);
        self.to_frame = columns(moved.to_frame);
        let (outside, [x, y]) = match moved.outside {
            Fill::Frame => (0.0, [0.0; 2]),
            Fill::Edge => (1.0, [0.0; 2]),
            Fill::Developed(at) => (2.0, at),
            Fill::Unknown => (3.0, [0.0; 2]),
        };
        self.moved = [1.0, outside, x, y];
    }
}

/// The Crop panel's frame and the perspective asked for last. Apart from the
/// display's own lock, so that a frame waiting for its turn on screen takes
/// the newest value, not the one from before it waited.
static FOLLOWING: std::sync::Mutex<Following> = std::sync::Mutex::new(Following::new());

/// See [`Following`].
pub fn following() -> std::sync::MutexGuard<'static, Following> {
    FOLLOWING.lock().unwrap_or_else(|e| e.into_inner())
}

/// Where the webview places the image: `rect` for normal frames (crop and
/// rotation applied), `crop_rect` and `crop_rotation` for crop-editing
/// frames (uncropped, unrotated). Each frame says which one it needs, so
/// the switch happens with the frame that needs it.
#[derive(Debug, Copy, Clone, Default, PartialEq)]
pub struct DisplayGeometry {
    pub rect: [f32; 4],
    pub crop_rect: [f32; 4],
    pub crop_rotation: f32,
    /// While cropping: where the crop selection is on screen (within
    /// `crop_rect`), i.e. where the cropped photograph's pixels are drawn
    /// in the crop-editing frame.
    pub crop_selection: Option<[f32; 4]>,
}

/// Where the live frame shows the photograph as developed (cropped and
/// turned, as its cached thumbnail shows it), window device px: the normal
/// frame's rect, or in the crop-editing frame the crop selection.
#[derive(Debug, Copy, Clone, PartialEq)]
pub struct PrimaryPlacement {
    pub rect: [f32; 4],
    /// The crop selection (the Crop tool is open), not the frame's rect.
    pub in_selection: bool,
}

impl PrimaryPlacement {
    /// The same kind of place in `geometry` (the webview moved the frame
    /// or the crop selection): None when it has none.
    pub fn on(&self, geometry: &DisplayGeometry) -> Option<Self> {
        primary_placement_of(geometry, self.in_selection)
    }
}

/// Where a frame placed by `geometry` shows the photograph as developed:
/// the normal frame's rect; in the crop-editing frame (`uncropped`) the
/// crop selection within the uncropped photograph (G74 DVL6: with the Crop
/// tool open the primary was blank after a lost device). None without one.
pub fn primary_placement_of(
    geometry: &DisplayGeometry,
    uncropped: bool,
) -> Option<PrimaryPlacement> {
    if uncropped {
        geometry.crop_selection
    } else {
        Some(geometry.rect)
    }
    .filter(|rect| rect[2] > 0.0 && rect[3] > 0.0)
    .map(|rect| PrimaryPlacement {
        rect,
        in_selection: uncropped,
    })
}

impl DisplayGeometry {
    /// Rect, rotation and clip box for a frame (see `DisplayTransform`).
    pub fn placement(&self, uncropped: bool) -> ([f32; 4], f32, [f32; 4]) {
        if uncropped {
            (self.crop_rect, self.crop_rotation, self.crop_rect)
        } else {
            (self.rect, 0.0, [0.0; 4])
        }
    }
}

/// The active mask layer drawn over the developed image, as Capture One shows
/// a mask while it is edited. The mask is at the displayed preview's size, so
/// it follows zoom and pan with the image and never crosses IPC.
#[derive(Clone)]
pub struct DisplayMaskOverlay {
    pub mask: Arc<MaskBitmap>,
    pub style: crate::mask_generation::OverlayStyle,
}

struct OverlayTexture {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    mask: Arc<MaskBitmap>,
}

/// The split view's unedited render (the "before" side), kept on the GPU.
/// It is drawn only beside frames of the same photograph and framing
/// (`frame_key`), so a crop or the next photograph never shows a stale or
/// stretched before.
struct SplitBefore {
    bind_group: wgpu::BindGroup,
    /// What was rendered (source, recipe, resolution); a request with the
    /// same key needs no new render.
    render_key: u64,
    frame_key: u64,
}

/// Whether the split shows: a divider is set, the frame on screen is not the
/// uncropped crop-editing frame and the before belongs to its framing.
pub fn split_shows(
    split_x: Option<f32>,
    frame_uncropped: bool,
    before_frame_key: Option<u64>,
    frame_key: u64,
) -> bool {
    split_x.is_some() && !frame_uncropped && before_frame_key == Some(frame_key)
}

/// The display shader's `split` uniform: x the before is shown, y the
/// divider, z top/bottom, w the side-by-side pane offset. Side by side keeps
/// its before pane (the background while its before is on its way, so the
/// after never reaches into it at a zoom) whether or not the before shows.
pub fn split_uniform(
    before_shows: bool,
    split_x: Option<f32>,
    vertical: bool,
    side_by_side_offset: f32,
) -> [f32; 4] {
    let side_by_side = split_x.is_some() && side_by_side_offset > 0.0;
    [
        if before_shows { 1.0 } else { 0.0 },
        split_x.unwrap_or(0.0),
        if vertical && !side_by_side { 1.0 } else { 0.0 },
        if side_by_side {
            side_by_side_offset
        } else {
            0.0
        },
    ]
}

/// The display's render pipeline (display.wgsl) for a `format` target and
/// its three bind group layouts: frame (transform, image, sampler, mask
/// overlay), the split view's before and the monitor transform.
pub(crate) fn display_pipeline(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
) -> Result<
    (
        wgpu::RenderPipeline,
        wgpu::BindGroupLayout,
        wgpu::BindGroupLayout,
        wgpu::BindGroupLayout,
    ),
    String,
> {
    // The display's own small shader never waits for the compile limit
    // (`checked`): the main window is set up on the UI thread, which must
    // not wait behind a processing compile (G76: a Radeon 680M's 70 s
    // compile kept the window hidden and "Not Responding").
    let shader = checked(device, "shader 'Display Shader'", || {
        device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Display Shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/display.wgsl").into()),
        })
    })?;

    let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("Display BGL"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                count: None,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                count: None,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
            },
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::FRAGMENT,
                count: None,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            },
            wgpu::BindGroupLayoutEntry {
                binding: 3,
                visibility: wgpu::ShaderStages::FRAGMENT,
                count: None,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
            },
            wgpu::BindGroupLayoutEntry {
                binding: 4,
                visibility: wgpu::ShaderStages::FRAGMENT,
                count: None,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
            },
        ],
    });

    let split_bind_group_layout =
        device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Display Split BGL"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                count: None,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
            }],
        });

    let monitor_bind_group_layout = monitor_transform::bind_group_layout(device);

    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("Display Pipeline Layout"),
        bind_group_layouts: &[
            Some(&bind_group_layout),
            Some(&split_bind_group_layout),
            Some(&monitor_bind_group_layout),
        ],
        immediate_size: 0,
    });

    let pipeline = checked(device, "pipeline 'Display Pipeline'", || {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Display Pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleStrip,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: NonZero::new(0),
            cache: None,
        })
    })?;
    Ok((
        pipeline,
        bind_group_layout,
        split_bind_group_layout,
        monitor_bind_group_layout,
    ))
}

pub struct WgpuDisplay {
    pub surface: wgpu::Surface<'static>,
    pub config: wgpu::SurfaceConfiguration,
    pub pipeline: wgpu::RenderPipeline,
    pub bind_group_layout: wgpu::BindGroupLayout,
    pub sampler: wgpu::Sampler,
    pub transform_buffer: wgpu::Buffer,
    pub latest_transform: DisplayTransform,
    pub current_bind_group: Option<wgpu::BindGroup>,
    /// Set by each preview job before it presents; `None` hides the overlay.
    pub overlay: Option<DisplayMaskOverlay>,
    overlay_texture: Option<OverlayTexture>,
    /// Bound while there is no overlay (the layout always has a mask texture).
    empty_overlay_view: wgpu::TextureView,
    pub geometry: DisplayGeometry,
    /// While the next photograph opens, the old frame stays on screen with
    /// its placement; the new photograph's placement waits here and is taken
    /// with its first frame, so the viewer never shows a gap or a stretched
    /// frame between them.
    pub pending_geometry: Option<DisplayGeometry>,
    /// The photograph `pending_geometry` was sent for (None: the next frame
    /// of any photograph takes it).
    pub pending_for: Option<String>,
    /// The zoom animation under way and its number (`start_zoom`).
    zoom: Option<(u64, ZoomMotion)>,
    zooms_started: u64,
    /// The viewer's area (device pixels) while it shows the photograph to
    /// fit, so a native activation can place the next one exactly as the
    /// webview does (contain, centred); None while zoomed or cropping.
    pub viewport: Option<[f32; 4]>,
    /// Set by each preview job before it renders: whether its frame is the
    /// uncropped crop-editing frame. Applied when that frame is presented.
    pub next_frame_uncropped: bool,
    frame_uncropped: bool,
    /// The same for the frame's perspective (None: not the Crop panel's).
    pub next_frame: Option<DevelopedFrame>,
    /// The frame and where the last draw moved it.
    drawn: Option<(u64, Option<Moved>)>,
    /// Counts frames bound for presentation (profiling joins a preview job's
    /// frame to the present that shows it).
    frame_serial: u64,
    /// The last draw found no drawable (macOS: the window counted as
    /// occluded, as during the full screen animation), so the screen still
    /// shows an earlier placement: drawn again when the window is visible
    /// (`redraw_missed`, FSZ2).
    missed_present: bool,
    /// The before/after divider's screen coordinate (device pixels); `None` = no split.
    pub split_x: Option<f32>,
    pub split_vertical: bool,
    /// Side by side (> 0): `split_x` is the left edge of the after pane and
    /// the before pane, this many device pixels to its left, shows the whole
    /// before placed like the after (same zoom and pan). 0: the overlaid split.
    pub split_offset: f32,
    /// Set by each preview job before it renders: the photograph and framing
    /// of its frame (see `SplitBefore::frame_key`). Applied when presented.
    pub next_frame_split_key: u64,
    frame_split_key: u64,
    split_before: Option<SplitBefore>,
    split_bind_group_layout: wgpu::BindGroupLayout,
    /// Bound while there is no before (the layout always has a texture).
    empty_split_bind_group: wgpu::BindGroup,
    /// The photograph of the bound frame and its texture (multi view: the
    /// live frame is drawn only in its own cell, and stays as that cell's
    /// frame when another photograph becomes the primary).
    frame_path: Option<String>,
    frame_texture: Option<(wgpu::Texture, u32, u32)>,
    /// The photograph whose still (thumbnail) is shown, until another one is
    /// asked for or its developed frame arrives: no developed frame of
    /// another photograph (one still in flight) replaces it.
    still_of: Option<String>,
    /// The photograph asked for last (`release_still_for`): only its
    /// developed frames are bound, so a late frame of a photograph stepped
    /// past never shows (ASPF2). None until one is asked for.
    asked_for: Option<String>,
    /// The viewer's area (device pixels, the proof margin left out) at any
    /// zoom: where the camera preview fits.
    pub viewer_area: Option<[f32; 4]>,
    /// The camera preview drawn in place of the live frame (camera_cover.rs).
    camera_cover: Option<camera_cover::CameraCover>,
    /// Other photographs shown beside the live one (multi_view.rs).
    multi: MultiView,
    /// The monitor profile's transform applied as frames are drawn
    /// (monitor_transform.rs); none until the window's profile is known.
    monitor_layout: wgpu::BindGroupLayout,
    monitor: monitor_transform::MonitorBinding,
}

/// Whether a developed frame of `frame` replaces what is shown while a
/// still of `still_of` is: only a frame of that photograph (one of the
/// photograph left, still in flight, never covers it).
pub fn frame_shows(still_of: Option<&str>, frame: Option<&str>) -> bool {
    match (still_of, frame) {
        (Some(still), Some(frame)) => still == frame,
        _ => true,
    }
}

/// Whether a developed frame of `frame` is bound to the display: only a
/// frame of the photograph asked for last (`asked`), and while a still of
/// `still_of` is shown only that photograph's (`frame_shows`). A frame of a
/// photograph stepped past, rendered before the step and finished after it,
/// keeps the frame shown in place (ASPF2: stepping at 80 ms showed one late
/// frame of the previous photograph). A frame or request of no known
/// photograph binds as before.
pub fn frame_binds(asked: Option<&str>, still_of: Option<&str>, frame: Option<&str>) -> bool {
    let of_asked = match (asked, frame) {
        (Some(asked), Some(frame)) => asked == frame,
        _ => true,
    };
    of_asked && frame_shows(still_of, frame)
}

/// The still that holds back other frames once `asked` is asked for: its
/// own, else none.
pub fn still_after_asking(still_of: Option<String>, asked: &str) -> Option<String> {
    still_of.filter(|still| still == asked)
}

/// The texture of a still frame: bound like a developed frame, and copied
/// like one when the multi view keeps the frame shown as a cell's
/// (`MultiView::adopt_live_frame`).
pub fn still_texture_descriptor(size: wgpu::Extent3d) -> wgpu::TextureDescriptor<'static> {
    wgpu::TextureDescriptor {
        label: Some("Display Still"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    }
}

/// Re-encodes sRGB pixels (a cached thumbnail) in place for a display whose
/// frames are encoded in `space` (`GpuContext::display_space`), so a still
/// shows the colours the developed frame will.
pub fn srgb_to_display(
    space: rawtonic_engine::output_color_space::OutputColorSpace,
    image: &mut image::RgbaImage,
) {
    encoded_to_display(
        rawtonic_engine::output_color_space::OutputColorSpace::Srgb,
        space,
        image,
    );
}

/// Re-encodes pixels encoded in `source` (a camera JPEG in sRGB or Adobe
/// RGB) in place for a display whose frames are encoded in `space`;
/// colours outside the display's gamut are clipped. Alpha is kept.
pub fn encoded_to_display(
    source: rawtonic_engine::output_color_space::OutputColorSpace,
    space: rawtonic_engine::output_color_space::OutputColorSpace,
    image: &mut image::RgbaImage,
) {
    use rawtonic_engine::output_color_space::{OutputColorSpace, multiply};
    if source == space {
        return;
    }
    let decode = source.transfer();
    let linear: [f32; 256] = std::array::from_fn(|v| decode.to_linear(v as f64 / 255.0) as f32);
    const STEPS: usize = 4096;
    let transfer = space.transfer();
    let encode: Vec<u8> = (0..=STEPS)
        .map(|i| (transfer.from_linear(i as f64 / STEPS as f64) * 255.0).round() as u8)
        .collect();
    let m = match source {
        OutputColorSpace::Srgb => space.from_linear_srgb(),
        _ => multiply(&space.from_linear_srgb(), &source.to_linear_srgb()),
    };
    let m: [[f32; 3]; 3] = std::array::from_fn(|r| std::array::from_fn(|c| m[r][c] as f32));
    for pixel in image.pixels_mut() {
        let rgb = [0, 1, 2].map(|c| linear[pixel[c] as usize]);
        for (r, row) in m.iter().enumerate() {
            let v = (row[0] * rgb[0] + row[1] * rgb[1] + row[2] * rgb[2]).clamp(0.0, 1.0);
            pixel[r] = encode[(v * STEPS as f32).round() as usize];
        }
    }
}

/// Where a photograph of `width` × `height` (as shown: cropped and turned)
/// sits in the viewer's `viewport` at fit: contained and centred, as the
/// webview's `useImageRenderSize` places it.
pub fn fit_placement(viewport: [f32; 4], width: f32, height: f32) -> [f32; 4] {
    let [x, y, w, h] = viewport;
    let (fit_w, fit_h) = if width / height > w / h {
        (w, w * height / width)
    } else {
        (h * width / height, h)
    };
    [x + (w - fit_w) / 2.0, y + (h - fit_h) / 2.0, fit_w, fit_h]
}

/// Whether a frame of the photograph `frame` takes the placement waiting for
/// `owner`: a frame of that photograph, or either unknown.
pub fn pending_taken_by(owner: Option<&str>, frame: Option<&str>) -> bool {
    match (owner, frame) {
        (Some(owner), Some(frame)) => owner == frame,
        _ => true,
    }
}

/// Where a frame of `image` (width, height) is drawn when the placement
/// `rect` has another shape: None when its shape fits (within rounding), else
/// the frame fitted to `viewport` (the viewer at fit) or, zoomed, contained
/// and centred in `rect`. A placement and a frame of different photographs
/// (one stepped to and one still on screen, or the reverse) can meet for a
/// moment; the display never stretches a frame into the other's shape (ASPF1).
/// A hidden placement (far off screen) stays as it is.
pub fn unstretched_rect(
    rect: [f32; 4],
    image: [f32; 2],
    viewport: Option<[f32; 4]>,
) -> Option<[f32; 4]> {
    let [x, _, w, h] = rect;
    let [iw, ih] = image;
    if x < -1.0e5 || w <= 1.0 || h <= 1.0 || iw <= 0.0 || ih <= 0.0 {
        return None;
    }
    let fitted = fit_placement(rect, iw, ih);
    // Rounding of the frame's size or of the webview's crop is not a
    // different shape: tolerate 2 % of the side that falls short, and two
    // device pixels.
    let short = |gap: f32, side: f32| gap > 2.0 && gap > 0.02 * side;
    if !short(w - fitted[2], w) && !short(h - fitted[3], h) {
        return None;
    }
    Some(match viewport {
        Some(viewport) if viewport[2] > 1.0 && viewport[3] > 1.0 => fit_placement(viewport, iw, ih),
        _ => fitted,
    })
}

/// Why the window gave a draw no drawable, when that draw is to be repeated
/// once the window is visible (`WgpuDisplay::redraw_missed`): occluded
/// (wgpu's macOS answer while the window is not visible, as for the whole
/// full screen animation), timed out or refused. None when a drawable came
/// or the surface is configured again on the spot (outdated, lost).
pub fn missed_draw_reason(acquired: &wgpu::CurrentSurfaceTexture) -> Option<&'static str> {
    match acquired {
        wgpu::CurrentSurfaceTexture::Success(_)
        | wgpu::CurrentSurfaceTexture::Suboptimal(_)
        | wgpu::CurrentSurfaceTexture::Outdated
        | wgpu::CurrentSurfaceTexture::Lost => None,
        wgpu::CurrentSurfaceTexture::Occluded => Some("occluded"),
        wgpu::CurrentSurfaceTexture::Timeout => Some("timeout"),
        wgpu::CurrentSurfaceTexture::Validation => Some("validation"),
    }
}

/// The split divider's screen x once the photograph moved from `old` to
/// `new` (x, y, w, h): the same point of the photograph.
pub fn split_x_resized(x: f32, old: [f32; 4], new: [f32; 4]) -> f32 {
    if old == new || old[2] <= 0.0 {
        return x;
    }
    new[0] + (x - old[0]) * new[2] / old[2]
}

/// The display's placement in a window of `window` device pixels.
#[derive(Debug, Copy, Clone, PartialEq)]
pub struct DisplayPlacement {
    pub window: [f32; 2],
    pub clip: [f32; 4],
    pub viewport: Option<[f32; 4]>,
    pub geometry: DisplayGeometry,
}

impl DisplayPlacement {
    /// The placement once the window is `width` × `height`, until the
    /// webview sends its own. The image keeps its size and place in device
    /// pixels (with the old window size it would be stretched over the new
    /// surface). A viewer filling the whole window at fit (the photo alone,
    /// F) grows with it and the image is fitted again, as the webview will
    /// place it, so entering or leaving full screen shows no frame of the
    /// wrong size.
    pub fn resized(self, width: u32, height: u32, uncropped: bool) -> Self {
        let (width, height) = (width.max(1) as f32, height.max(1) as f32);
        let [old_w, old_h] = self.window;
        let near = |a: f32, b: f32| (a - b).abs() <= 1.0;
        let fills_window = self.viewport.filter(|&[x, y, w, h]| {
            near(x, 0.0) && near(y, 0.0) && near(x + w, old_w) && near(y + h, old_h)
        });
        let [_, _, rect_w, rect_h] = self.geometry.rect;
        match fills_window {
            Some(_) if !uncropped && rect_w > 0.0 && rect_h > 0.0 => {
                let viewport = [0.0, 0.0, width, height];
                let rect = fit_placement(viewport, rect_w, rect_h);
                let [cx, cy, cw, ch] = self.clip;
                Self {
                    window: [width, height],
                    clip: [cx, cy, cw + width - old_w, ch + height - old_h],
                    viewport: Some(viewport),
                    geometry: DisplayGeometry {
                        rect,
                        crop_rect: rect,
                        crop_rotation: 0.0,
                        crop_selection: None,
                    },
                }
            }
            _ => Self {
                window: [width, height],
                ..self
            },
        }
    }
}

impl WgpuDisplay {
    /// Builds the display pipeline for a configured window surface.
    pub fn new(
        device: &wgpu::Device,
        surface: wgpu::Surface<'static>,
        config: wgpu::SurfaceConfiguration,
    ) -> Result<Self, String> {
        let (pipeline, bind_group_layout, split_bind_group_layout, monitor_layout) =
            display_pipeline(device, config.format)?;
        let monitor = monitor_transform::MonitorBinding::none(device, &monitor_layout);

        let transform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Transform Buffer"),
            size: std::mem::size_of::<DisplayTransform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Display Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let empty_split_view = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("Display Empty Before"),
                size: wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&wgpu::TextureViewDescriptor::default());
        let empty_split_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Display Empty Before"),
            layout: &split_bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&empty_split_view),
            }],
        });

        let page = [config.width as f32, config.height as f32];

        Ok(WgpuDisplay {
            surface,
            config,
            pipeline,
            bind_group_layout,
            transform_buffer,
            latest_transform: DisplayTransform {
                rect: [0.0, 0.0, 100.0, 100.0],
                clip: [0.0, 0.0, 10000.0, 10000.0],
                // The surface until the webview sends its page (no scaling).
                window: page,
                image_size: [100.0, 100.0],
                texture_size: [100.0, 100.0],
                pixelated: 0.0,
                rotation: 0.0,
                bg_primary: [24.0 / 255.0, 24.0 / 255.0, 24.0 / 255.0, 1.0],
                bg_secondary: [35.0 / 255.0, 35.0 / 255.0, 35.0 / 255.0, 1.0],
                overlay_color: [0.0; 4],
                overlay_mode: [0.0; 4],
                region: [0.0; 4],
                box_rect: [0.0; 4],
                split: [0.0; 4],
                region_shown: [0.0; 4],
                to_photo: [[0.0; 4]; 3],
                to_frame: [[0.0; 4]; 3],
                moved: [0.0; 4],
            },
            geometry: DisplayGeometry {
                rect: [0.0, 0.0, 100.0, 100.0],
                crop_rect: [0.0, 0.0, 100.0, 100.0],
                crop_rotation: 0.0,
                crop_selection: None,
            },
            pending_geometry: None,
            zoom: None,
            zooms_started: 0,
            pending_for: None,
            viewport: None,
            next_frame_uncropped: false,
            frame_uncropped: false,
            next_frame: None,
            drawn: None,
            frame_serial: 0,
            missed_present: false,
            split_x: None,
            split_vertical: false,
            split_offset: 0.0,
            next_frame_split_key: 0,
            frame_split_key: 0,
            split_before: None,
            split_bind_group_layout,
            empty_split_bind_group,
            frame_path: None,
            frame_texture: None,
            still_of: None,
            asked_for: None,
            viewer_area: None,
            camera_cover: None,
            multi: MultiView::default(),
            monitor_layout,
            monitor,
            sampler,
            current_bind_group: None,
            overlay: None,
            overlay_texture: None,
            empty_overlay_view: device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some("Display Empty Overlay"),
                    size: wgpu::Extent3d {
                        width: 1,
                        height: 1,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::R8Unorm,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                })
                .create_view(&wgpu::TextureViewDescriptor::default()),
        })
    }

    /// Write the placement for the frame on screen into the uniforms.
    /// A normal frame whose shape differs from its placement (a placement
    /// and a frame of different photographs) is fitted, never stretched
    /// (`unstretched_rect`); the crop-editing frame keeps the crop tool's box.
    pub fn apply_geometry(&mut self) {
        let t = &mut self.latest_transform;
        (t.rect, t.rotation, t.box_rect) = self.geometry.placement(self.frame_uncropped);
        if self.frame_uncropped {
            return;
        }
        if let Some(rect) = unstretched_rect(t.rect, t.image_size, self.viewport) {
            #[cfg(feature = "performance-profiling")]
            log::info!(
                "[PERF] {}",
                serde_json::json!({
                    "stage": "display_aspect_mismatch", "epoch_ms": crate::performance::epoch_ms(),
                    "frame": self.frame_serial,
                    "rect": t.rect, "image": t.image_size, "fitted": rect
                })
            );
            t.rect = rect;
        }
    }

    /// Starts a zoom animation from where the photograph is now to the
    /// placement `to`, drawn by `step_zoom` calls with the number returned.
    /// None: there is no photograph on screen to move from.
    pub fn start_zoom(
        &mut self,
        to: DisplayGeometry,
        duration: std::time::Duration,
        viewport: Option<[f32; 4]>,
        sharp_width: f32,
    ) -> Option<u64> {
        self.zoom = None;
        let shown = self.current_bind_group.is_some()
            && !self.frame_uncropped
            && self.geometry.rect[0] > -1.0e5;
        if !shown {
            return None;
        }
        self.zooms_started += 1;
        // Fit holds once the zoom has ended there (`resize`,
        // `unstretched_rect` fit the photograph into it).
        self.viewport = None;
        self.zoom = Some((
            self.zooms_started,
            ZoomMotion::new(
                self.geometry,
                to,
                Instant::now(),
                duration,
                viewport,
                sharp_width,
            ),
        ));
        Some(self.zooms_started)
    }

    /// Ends the zoom animation where it is: another placement follows.
    pub fn stop_zoom(&mut self) {
        self.zoom = None;
    }

    /// Draws the zoom under way at its end.
    pub fn finish_zoom(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        if let Some((serial, end)) = self.zoom.as_ref().map(|(n, motion)| (*n, motion.end())) {
            self.step_zoom(device, queue, serial, end);
        }
    }

    /// Draws zoom `serial` where it is at `now`. Whether it goes on (false
    /// also when another placement or zoom has replaced it).
    pub fn step_zoom(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        serial: u64,
        now: Instant,
    ) -> bool {
        let Some((_, motion)) = self.zoom.as_ref().filter(|(n, _)| *n == serial) else {
            return false;
        };
        let (geometry, ended) = motion.at(now);
        let sharp = motion.draws_sharp_pixels(&geometry);
        let viewport = motion.viewport;
        self.geometry = geometry;
        self.latest_transform.pixelated = if sharp { 1.0 } else { 0.0 };
        if ended {
            self.viewport = viewport;
            self.zoom = None;
        }
        self.apply_geometry();
        #[cfg(feature = "performance-profiling")]
        log::info!(
            "[PERF] {}",
            serde_json::json!({
                "stage": "display_zoom_step", "epoch_ms": crate::performance::epoch_ms(),
                "rect": self.latest_transform.rect, "ended": ended
            })
        );
        gpu_submit::display_moved();
        self.render(device, queue);
        !ended
    }

    /// Called when a new frame of the photograph `frame` is bound for
    /// presentation. A waiting placement is taken only by a frame of the
    /// photograph it was sent for: a late frame of the photograph left keeps
    /// that photograph's placement (ASPF1: a landscape frame finishing after
    /// the step to a portrait took the portrait's placement, stretched).
    pub fn present_frame_geometry(&mut self, frame: Option<&str>) {
        if pending_taken_by(self.pending_for.as_deref(), frame) {
            if let Some(geometry) = self.pending_geometry.take() {
                self.zoom = None;
                self.geometry = geometry;
            }
            self.pending_for = None;
        }
        self.frame_uncropped = self.next_frame_uncropped;
        following().bind(self.next_frame.take());
        self.frame_split_key = self.next_frame_split_key;
        self.apply_geometry();
    }

    /// The render key of the before kept for the split, if any.
    pub fn split_before_key(&self) -> Option<u64> {
        self.split_before.as_ref().map(|before| before.render_key)
    }

    /// Keep `image` (display-encoded RGBA, the unedited render of the frame
    /// `frame_key`) as the split's before side.
    pub fn set_split_before(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        image: &image::RgbaImage,
        render_key: u64,
        frame_key: u64,
    ) {
        let (width, height) = image.dimensions();
        if width == 0 || height == 0 {
            self.split_before = None;
            return;
        }
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Display Before"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            image.as_raw(),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4 * width),
                rows_per_image: Some(height),
            },
            size,
        );
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Display Before"),
            layout: &self.split_bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            }],
        });
        self.split_before = Some(SplitBefore {
            bind_group,
            render_key,
            frame_key,
        });
    }

    /// Drop the split's before (the split was turned off).
    pub fn clear_split_before(&mut self) {
        self.split_before = None;
    }

    /// Shows `image` (display-encoded RGBA, see [`srgb_to_display`]) as the
    /// frame of the photograph at `path`, placed at `rect` (device pixels),
    /// while its developed frame is not ready: a real image of that
    /// photograph (its cached thumbnail), scaled by the display. The next
    /// developed frame replaces it as any frame does. Whether it is shown
    /// (not in the multi view).
    pub fn present_still(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        image: &image::RgbaImage,
        path: &str,
        rect: [f32; 4],
    ) -> bool {
        let (width, height) = image.dimensions();
        if width == 0 || height == 0 || self.multi.is_active() {
            return false;
        }
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let texture = device.create_texture(&still_texture_descriptor(size));
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            image.as_raw(),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4 * width),
                rows_per_image: Some(height),
            },
            size,
        );
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        // Its own placement, uncropped, no overlay or split before of
        // another frame; a placement the webview sent for the photograph
        // meanwhile still waits for its developed frame.
        self.overlay = None;
        self.latest_transform.overlay_mode = [0.0; 4];
        self.latest_transform.region = [0.0; 4];
        self.latest_transform.image_size = [width as f32, height as f32];
        self.latest_transform.texture_size = [width as f32, height as f32];
        self.geometry = DisplayGeometry {
            rect,
            crop_rect: rect,
            crop_rotation: 0.0,
            crop_selection: None,
        };
        self.frame_uncropped = false;
        following().bind(None);
        self.frame_split_key = 0;
        self.apply_geometry();
        queue.write_buffer(
            &self.transform_buffer,
            0,
            bytemuck::bytes_of(&self.latest_transform),
        );
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            layout: &self.bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.transform_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&self.empty_overlay_view),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&self.empty_overlay_view),
                },
            ],
            label: Some("Display Still"),
        });
        self.current_bind_group = Some(bind_group);
        self.frame_path = Some(path.to_string());
        self.still_of = Some(path.to_string());
        self.frame_texture = Some((texture, width, height));
        self.frame_serial += 1;
        self.render(device, queue);
        true
    }

    /// A photograph is asked for (`path`): a still of another one no longer
    /// holds back developed frames, and only frames of `path` are bound from
    /// now on (`frame_binds`).
    pub fn release_still_for(&mut self, path: &str) {
        self.still_of = still_after_asking(self.still_of.take(), path);
        if self.asked_for.as_deref() != Some(path) {
            following().stop();
        }
        self.asked_for = Some(path.to_string());
        // The camera preview shows one photograph only.
        if self.camera_cover_of().is_some_and(|shown| shown != path) {
            self.camera_cover = None;
        }
    }

    /// Shows `image` (display-encoded RGBA, the camera JPEG standing for a
    /// frame of `shown`) as the camera preview of `path` in place of the
    /// live frame, to fit the viewer area. Whether it is shown: not in the
    /// multi view, nor before the webview has placed the viewer.
    pub fn show_camera_cover(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        image: &image::RgbaImage,
        path: &str,
        shown: (u32, u32),
    ) -> bool {
        if self.multi.is_active() || self.viewer_area.is_none() {
            return false;
        }
        let cover =
            camera_cover::CameraCover::new(device, queue, &self.bindings(), path, image, shown);
        let Some(cover) = cover else {
            return false;
        };
        self.camera_cover = Some(cover);
        self.render(device, queue);
        true
    }

    /// Back to the live frame (bound underneath all along).
    pub fn hide_camera_cover(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        if self.camera_cover.take().is_some() {
            self.render(device, queue);
        }
    }

    /// Draws from now on through the monitor profile's transform `lut`
    /// (None: values as they are) and shows the frame again with it.
    pub fn set_monitor_transform(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        lut: Option<&rawtonic_display_profile::DisplayLut>,
    ) {
        if !self.monitor.converts() && lut.is_none() {
            return;
        }
        self.monitor =
            monitor_transform::MonitorBinding::new(device, queue, &self.monitor_layout, lut);
        self.render(device, queue);
    }

    /// The photograph whose camera preview is shown.
    pub fn camera_cover_of(&self) -> Option<&str> {
        self.camera_cover
            .as_ref()
            .map(camera_cover::CameraCover::path)
    }

    /// Whether a developed frame of `frame` (its identity's photograph) may
    /// replace what is shown (`frame_binds`, `Following::takes`).
    pub fn shows_frame_of(&self, frame: Option<&str>) -> bool {
        let next = self.next_frame.as_ref();
        let binds = frame_binds(self.asked_for.as_deref(), self.still_of.as_deref(), frame)
            && next.is_none_or(|next| following().takes(next));
        #[cfg(feature = "performance-profiling")]
        if !binds {
            log::info!(
                "[PERF] {}",
                serde_json::json!({
                    "stage": "display_frame_refused",
                    "still": self.still_of.is_some(),
                    "epoch_ms": crate::performance::epoch_ms()
                })
            );
        }
        binds
    }

    /// Whether the frame shown is a still of `path` (no developed frame of
    /// it yet), which a better still of it may replace.
    pub fn shows_still_of(&self, path: &str) -> bool {
        self.still_of.as_deref() == Some(path) && self.frame_path.as_deref() == Some(path)
    }

    /// The photograph whose frame is shown (developed or still).
    pub fn frame_path(&self) -> Option<&str> {
        self.frame_path.as_deref()
    }

    /// The split is single-view only: the multi view never shows it.
    fn split_active(&self) -> bool {
        !self.multi.is_active()
            && split_shows(
                self.split_x,
                self.frame_uncropped,
                self.split_before.as_ref().map(|before| before.frame_key),
                self.frame_split_key,
            )
    }

    /// Upload the overlay mask for a frame of `width` × `height` and set its
    /// uniforms; returns the view to bind. Only rows that changed since the
    /// last upload are written, so a brush move costs a few rows. A mask of
    /// another size than the frame is not drawn.
    pub fn prepare_overlay(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        width: u32,
        height: u32,
    ) -> wgpu::TextureView {
        use crate::mask_generation::OverlayStyle;
        let overlay = self
            .overlay
            .as_ref()
            .filter(|overlay| overlay.mask.dimensions() == (width, height));
        let Some(overlay) = overlay else {
            self.latest_transform.overlay_mode = [0.0; 4];
            return self.empty_overlay_view.clone();
        };
        let (color, mode) = match overlay.style {
            OverlayStyle::Colored { rgb, opacity } => (
                [
                    rgb[0] as f32 / 255.0,
                    rgb[1] as f32 / 255.0,
                    rgb[2] as f32 / 255.0,
                    opacity.min(100) as f32 / 100.0,
                ],
                1.0,
            ),
            OverlayStyle::Grayscale => ([0.0; 4], 2.0),
        };
        self.latest_transform.overlay_color = color;
        self.latest_transform.overlay_mode = [mode, 0.0, 0.0, 0.0];

        let mask = &overlay.mask;
        let write_rows = |texture: &wgpu::Texture, top: u32, rows: u32| {
            let start = top as usize * width as usize;
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x: 0, y: top, z: 0 },
                    aspect: wgpu::TextureAspect::All,
                },
                &mask.as_raw()[start..start + rows as usize * width as usize],
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(width),
                    rows_per_image: Some(rows),
                },
                wgpu::Extent3d {
                    width,
                    height: rows,
                    depth_or_array_layers: 1,
                },
            );
        };
        match &mut self.overlay_texture {
            Some(current) if current.mask.dimensions() == (width, height) => {
                if !Arc::ptr_eq(&current.mask, mask) {
                    if let Some((top, bottom)) = changed_rows(&current.mask, mask) {
                        write_rows(&current.texture, top, bottom - top);
                    }
                    current.mask = Arc::clone(mask);
                }
            }
            slot => {
                let texture = device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("Display Mask Overlay"),
                    size: wgpu::Extent3d {
                        width,
                        height,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::R8Unorm,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                    view_formats: &[],
                });
                write_rows(&texture, 0, height);
                let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
                *slot = Some(OverlayTexture {
                    texture,
                    view,
                    mask: Arc::clone(mask),
                });
            }
        }
        self.overlay_texture.as_ref().unwrap().view.clone()
    }

    /// The window is now `width` × `height` device pixels: reconfigures the
    /// surface and presents the current frame placed for that size (see
    /// `DisplayPlacement::resized`) until the webview sends its placement.
    /// The single view at fit is fitted again (a split divider keeps its
    /// place on the photograph); the multi view keeps its cells where they
    /// are (nothing stretched) until the webview packs the grid for the new
    /// size and sends the cells and the primary's placement.
    pub fn resize(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, width: u32, height: u32) {
        self.config.width = width.max(1);
        self.config.height = height.max(1);
        self.surface.configure(device, &self.config);
        self.zoom = None;
        let current = DisplayPlacement {
            window: self.latest_transform.window,
            clip: self.latest_transform.clip,
            viewport: self.viewport,
            geometry: self.geometry,
        };
        let placement = if self.multi.view_window().is_some() {
            // The surface changed, but the current editor geometry and
            // cell layout still belong to the pages they were sent with.
            current
        } else if self.multi.is_active() {
            DisplayPlacement {
                window: [self.config.width as f32, self.config.height as f32],
                ..current
            }
        } else {
            current.resized(width, height, self.frame_uncropped)
        };
        // Side by side, the divider is the panes' layout edge (the webview
        // sends it again for the new size), not a point of the photograph.
        let side_by_side = self.split_offset > 0.0;
        self.split_x = self.split_x.map(|x| {
            if side_by_side {
                return x;
            }
            let axis = |r: [f32; 4]| {
                if self.split_vertical {
                    [r[1], r[0], r[3], r[2]]
                } else {
                    r
                }
            };
            split_x_resized(
                x,
                axis(current.geometry.rect),
                axis(placement.geometry.rect),
            )
        });
        self.latest_transform.window = placement.window;
        self.latest_transform.clip = placement.clip;
        self.viewport = placement.viewport;
        self.geometry = placement.geometry;
        self.apply_geometry();
        queue.write_buffer(
            &self.transform_buffer,
            0,
            bytemuck::bytes_of(&self.latest_transform),
        );
        self.render(device, queue);
    }

    /// The window's scale factor changed and it is now `width` × `height`
    /// device pixels at the same size in points (moved to a display of
    /// another scale; a macOS window shown at factor 2 after it was made
    /// hidden at factor 1, DSHOTG4): reconfigures the surface and draws
    /// again. The placement stays as the webview sent it, in its own
    /// device pixels, which the draw scales onto the surface
    /// (`multi_view::page_to_target`): the layout in points has not
    /// changed, so the photograph stays where it is on screen until the
    /// webview places it at its new scale.
    pub fn rescale(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, width: u32, height: u32) {
        self.config.width = width.max(1);
        self.config.height = height.max(1);
        self.surface.configure(device, &self.config);
        self.render(device, queue);
    }

    /// Whether the bound frame is drawn: always in the single view; in the
    /// multi view only when it shows the primary photograph where the
    /// webview placed it (not the previous primary held while the next one's
    /// first frame is on its way, nor a frame the webview has hidden).
    /// Where the live frame of the multi view's primary shows the developed
    /// (cropped) photograph now (window device px), for its cached
    /// thumbnail on a new display after a lost device: None when no frame
    /// shows the primary (`primary_placement_of`).
    pub fn primary_placement(&self) -> Option<PrimaryPlacement> {
        (self.multi.is_active() && self.live_frame_shown())
            .then(|| primary_placement_of(&self.geometry, self.frame_uncropped))
            .flatten()
            .map(|mut placement| {
                placement.rect = self.rect_in_cell_page(placement.rect, self.multi.view_window());
                placement
            })
    }

    fn rect_in_cell_page(&self, rect: [f32; 4], cell_window: Option<[f32; 2]>) -> [f32; 4] {
        let editor_window = self.latest_transform.window;
        multi_view::between_pages(rect, editor_window, cell_window.unwrap_or(editor_window))
    }

    /// Moves the primary's stand-in after a lost device with the frame or
    /// crop selection it stands for (a pan, a crop drag): whether it moved.
    pub fn follow_primary_stand_in(&mut self) -> bool {
        let mut geometry = self.geometry;
        let window = self.multi.view_window();
        geometry.rect = self.rect_in_cell_page(geometry.rect, window);
        geometry.crop_selection = geometry
            .crop_selection
            .map(|rect| self.rect_in_cell_page(rect, window));
        self.multi.follow_stand_in(&geometry)
    }

    fn live_frame_shown(&self) -> bool {
        if !self.multi.is_active() {
            return true;
        }
        self.frame_path
            .as_deref()
            .is_some_and(|path| Some(path) == self.multi.primary())
            && self.latest_transform.rect[0] > -1.0e5
    }

    /// Draws again when the last draw found no drawable (`missed_present`):
    /// the window is visible again (macOS: the end of the full screen
    /// animation, during which the last placement — Fit for the new size —
    /// was dropped and the photograph stayed at an earlier size, FSZ2).
    /// Whether a frame went to the window server (false: nothing was
    /// missed, or the window still gave no drawable and the draw stays due).
    pub fn redraw_missed(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) -> bool {
        if !self.missed_present {
            return false;
        }
        self.render(device, queue);
        !self.missed_present
    }

    /// Draws the frame shown at the perspective asked for by now, unless it
    /// stands there. The drag's exact frames then keep their GPU queue short
    /// (`display_followed`), or this draw would wait behind them.
    pub fn follow(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        if self.frame_uncropped && self.drawn != Some((self.frame_serial, following().moved())) {
            gpu_submit::display_followed();
            self.render(device, queue);
        }
    }

    pub fn render(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        let multi = self.multi.is_active();
        if self.current_bind_group.is_none() && self.camera_cover.is_none() && !multi {
            return;
        }
        // A zoomed cell that just became the primary keeps its own frames at
        // its zoom until its live frame is placed there (multi_view).
        let held = multi && self.live_frame_shown() && {
            let placed = (!self.frame_uncropped && self.split_x.is_none())
                .then(|| self.rect_in_cell_page(self.geometry.rect, self.multi.view_window()));
            self.multi.holds_primary(placed, std::time::Instant::now())
        };
        #[cfg(feature = "performance-profiling")]
        let acquire_stage = crate::performance::PerformanceStage::new("display_acquire");
        let output = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(tex)
            | wgpu::CurrentSurfaceTexture::Suboptimal(tex) => tex,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                self.surface.configure(device, &self.config);
                match self.surface.get_current_texture() {
                    wgpu::CurrentSurfaceTexture::Success(tex)
                    | wgpu::CurrentSurfaceTexture::Suboptimal(tex) => tex,
                    _ => panic!("Failed to acquire surface texture"),
                }
            }
            skipped => {
                // Nothing reaches the screen, which keeps showing an earlier
                // placement: drawn again once the window is visible.
                let reason = missed_draw_reason(&skipped);
                self.missed_present = reason.is_some();
                #[cfg(feature = "performance-profiling")]
                log::info!(
                    "[PERF] {}",
                    serde_json::json!({
                        "stage": "display_present_missed", "epoch_ms": crate::performance::epoch_ms(),
                        "frame": self.frame_serial, "reason": reason
                    })
                );
                return;
            }
        };
        #[cfg(feature = "performance-profiling")]
        drop(acquire_stage);
        #[cfg(feature = "performance-profiling")]
        let _present_stage = crate::performance::PerformanceStage::new("display_submit_present");
        let view = output
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder =
            device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        // Cells and clips are in the webview's device pixels, drawn to the
        // same place on a surface of another scale (DSHOTG4).
        let size = [self.config.width, self.config.height];
        let page = if multi {
            // The multi view's cells carry the webview page they were
            // measured in: they are re-scaled with exactly that page, so a
            // cell message that follows the editor's placement (or precedes
            // it) during a move between displays of another scale shows the
            // cells in their own scale, not the editor's (DSHOTG follow-up).
            multi_view::cell_page(self.multi.view_window(), self.latest_transform.window, size)
        } else {
            multi_view::page_size(self.latest_transform.window, size)
        };
        // The multi view's gaps take the viewer's background, as the area
        // around a single photograph does.
        let clear = if multi {
            self.multi
                .prepare(queue, page, self.latest_transform.bg_secondary);
            self.latest_transform.bg_secondary
        } else {
            self.latest_transform.bg_primary
        };
        let clear = self.monitor.convert_clear(clear);
        // In the multi view the live frame covers exactly the primary's cell,
        // whatever clip the webview last sent (it follows the editor's
        // container a moment later when the primary changes).
        let mut transform = self.latest_transform;
        if let Some(cell) = self.multi.primary().and_then(|path| self.multi.cell(path)) {
            transform.clip = cell.area;
            if let Some(window) = self.multi.view_window() {
                transform.rect = self.rect_in_cell_page(transform.rect, Some(window));
                transform.box_rect = self.rect_in_cell_page(transform.box_rect, Some(window));
                transform.window = window;
            }
        }
        let split_active = self.split_active();
        transform.split = split_uniform(
            split_active,
            self.split_x.filter(|_| !multi),
            self.split_vertical,
            self.split_offset,
        );
        self.latest_transform.split = transform.split;
        let following = following();
        let moved = following.moved().filter(|_| self.frame_uncropped);
        #[cfg(feature = "performance-profiling")]
        let sliders = [following.frame_sliders(), following.shown_sliders()];
        drop(following);
        transform.set_moved(moved);
        queue.write_buffer(&self.transform_buffer, 0, bytemuck::bytes_of(&transform));
        let before = match (&self.split_before, split_active) {
            (Some(before), true) => &before.bind_group,
            _ => &self.empty_split_bind_group,
        };
        // The camera preview, in the single view, in place of the live frame.
        let cover = self
            .camera_cover
            .as_ref()
            .filter(|_| !multi)
            .zip(self.viewer_area);
        let primary = match cover {
            Some((cover, area)) => {
                cover.prepare(queue, &transform, area);
                Some(PrimaryDraw {
                    bind_group: cover.bind_group(),
                    before: &self.empty_split_bind_group,
                    clip: transform.clip,
                })
            }
            None => self
                .current_bind_group
                .as_ref()
                .filter(|_| !held && self.live_frame_shown())
                .map(|bind_group| PrimaryDraw {
                    bind_group,
                    before,
                    clip: transform.clip,
                }),
        };
        encode_display_pass(
            &mut encoder,
            &view,
            size,
            page,
            DisplayPass {
                pipeline: &self.pipeline,
                empty_before: &self.empty_split_bind_group,
                monitor: &self.monitor.bind_group,
            },
            clear,
            multi.then_some(&self.multi),
            primary,
        );
        gpu_submit::submit_at_once(device, queue, "display draw", 0, Some(encoder.finish()));
        queue.present(output);
        self.missed_present = false;
        self.drawn = Some((self.frame_serial, moved));
        // Handed to the window server, not yet on screen. Pointer
        // sessions in the webview log join these by wall-clock time.
        #[cfg(feature = "performance-profiling")]
        log::info!(
            "[PERF] {}",
            serde_json::json!({
                "stage": "display_present", "epoch_ms": crate::performance::epoch_ms(),
                "frame": self.frame_serial, "multi_view_cells": self.multi.cells().len(),
                // Vertical, Horizontal, Rotate of the frame, and as shown.
                "frame_sliders": sliders[0], "shown_sliders": sliders[1]
            })
        );
    }

    fn bindings(&self) -> DisplayBindings<'_> {
        DisplayBindings {
            layout: &self.bind_group_layout,
            sampler: &self.sampler,
            empty_overlay: &self.empty_overlay_view,
        }
    }

    /// The multi view shown now (empty: the single view).
    pub fn multi_view(&self) -> &MultiView {
        &self.multi
    }

    /// Shows `cells` beside each other with `primary` as the live photograph
    /// (no cells: back to the single view, releasing every cell texture),
    /// zoomed to `zooms` in the same step (None: as they are). When the
    /// primary changes, the old primary's live frame stays as its cell's
    /// frame, where it was on screen, until that cell is rendered. `window`
    /// is the webview page size the cells were measured in; the cells are
    /// re-scaled onto the surface with exactly it, independent of the
    /// editor's own placement (DSHOTG follow-up).
    pub fn set_multi_view(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        primary: Option<String>,
        cells: Vec<MultiViewCell>,
        zooms: Option<CellZooms>,
        window: Option<[f32; 2]>,
    ) {
        if cells.is_empty() {
            self.multi.clear();
            return;
        }
        self.camera_cover = None;
        let mut multi = std::mem::take(&mut self.multi);
        multi.set_view_window(window);
        // Where the live frame is drawn: its normal placement (not the
        // crop-editing frame, not a split).
        let placed = (!self.frame_uncropped && self.split_x.is_none())
            .then(|| self.rect_in_cell_page(self.geometry.rect, window));
        let live = match (self.frame_path.as_deref(), &self.frame_texture) {
            (Some(path), Some((texture, width, height))) => Some(multi_view::LiveFrame {
                path,
                texture,
                size: (*width, *height),
                placed,
                pixelated: self.latest_transform.pixelated > 0.5,
            }),
            _ => None,
        };
        multi.show(device, queue, &self.bindings(), primary, cells, zooms, live);
        self.multi = multi;
    }

    /// Places the live frame at fit in the primary's cell, where the
    /// webview's editor puts it a frame later (`fitInViewer` in the cell,
    /// no proof margin), so the layout's first present shows it there. Only
    /// when the frame is the primary's and was shown to fit (`viewport`):
    /// zoomed in, cropping, in a split or while the next photograph's
    /// placement waits, the webview places it as before. Whether it moved.
    pub fn place_primary_at_fit(&mut self) -> bool {
        let Some(area) = self
            .multi
            .primary()
            .filter(|path| self.frame_path.as_deref() == Some(*path))
            .and_then(|path| self.multi.cell(path))
            .map(|cell| cell.area)
        else {
            return false;
        };
        let [_, _, width, height] = self.geometry.rect;
        if self.viewport.is_none()
            || self.pending_geometry.is_some()
            || self.frame_uncropped
            || self.split_x.is_some()
            || width <= 0.0
            || height <= 0.0
            || area[2] <= 0.0
            || area[3] <= 0.0
        {
            return false;
        }
        // Keep the editor geometry in the editor's page, including when
        // the cell layout reaches us before the editor's new placement.
        let editor_window = self.latest_transform.window;
        let area = multi_view::between_pages(
            area,
            self.multi.view_window().unwrap_or(editor_window),
            editor_window,
        );
        let rect = fit_placement(area, width, height);
        self.zoom = None;
        self.geometry = DisplayGeometry {
            rect,
            crop_rect: rect,
            crop_rotation: 0.0,
            crop_selection: None,
        };
        self.viewport = Some(area);
        self.apply_geometry();
        true
    }

    /// Keeps a secondary cell's developed frame (display-encoded RGBA8): its
    /// whole photograph or, zoomed in, its visible region (`layer`).
    #[allow(clippy::too_many_arguments)]
    pub fn upload_cell(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        path: &str,
        key: u64,
        extent: CellExtent,
        layer: CellLayer,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) {
        let mut multi = std::mem::take(&mut self.multi);
        multi.upload(
            device,
            queue,
            &self.bindings(),
            path,
            key,
            extent,
            layer,
            width,
            height,
            rgba,
        );
        self.multi = multi;
    }

    /// Shows a cached image of `path`'s whole photograph (display-encoded
    /// RGBA8) in its cell until the cell's own render arrives; never over a
    /// texture the cell has (`MultiView::stand_in`). Whether it was kept.
    #[allow(clippy::too_many_arguments)]
    pub fn stand_in_cell(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        path: &str,
        width: u32,
        height: u32,
        rgba: &[u8],
        primary_placed: Option<PrimaryPlacement>,
        shown: impl FnOnce() -> Option<[f32; 2]>,
    ) -> bool {
        let mut multi = std::mem::take(&mut self.multi);
        let kept = multi.stand_in(
            device,
            queue,
            &self.bindings(),
            path,
            width,
            height,
            rgba,
            primary_placed,
            shown,
        );
        self.multi = multi;
        kept
    }

    /// Copies a developed whole photograph (`source`, its top left
    /// `width` × `height`) on the GPU as `path`'s cell frame, rendered for
    /// `key` and covering `extent` (the second window: the main window's
    /// live frame, see [`on_live_frame`]). False when `path` has no cell.
    #[allow(clippy::too_many_arguments)]
    pub fn copy_cell_frame(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        path: &str,
        source: &wgpu::Texture,
        size: (u32, u32),
        key: u64,
        extent: Option<CellExtent>,
    ) -> bool {
        let mut multi = std::mem::take(&mut self.multi);
        let copied = multi.copy_frame(
            device,
            queue,
            &self.bindings(),
            path,
            source,
            size,
            key,
            extent,
        );
        self.multi = multi;
        copied
    }

    /// Releases the zoomed region of `path`'s cell.
    pub fn remove_cell_region(&mut self, path: &str) {
        self.multi.remove_region(path);
    }

    /// Zooms every cell (Lightroom's locked zoom; None: fit).
    pub fn set_multi_view_zoom(&mut self, zoom: Option<CellZoom>) {
        self.multi.set_zoom(zoom);
    }

    /// Without the zoom lock: each secondary in `cells` at its own zoom, the
    /// others to fit; `shared` zooms all of them alike (the lock).
    pub fn set_multi_view_zooms(
        &mut self,
        shared: Option<CellZoom>,
        cells: std::collections::HashMap<String, CellZoom>,
    ) {
        self.multi.set_zooms(shared, cells);
    }
}

pub fn read_texture_data_roi(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    origin: wgpu::Origin3d,
    size: wgpu::Extent3d,
    bytes_per_pixel: u32,
) -> Result<Vec<u8>, String> {
    let pending =
        begin_texture_readback(device, queue, texture, origin, size, bytes_per_pixel, None);
    finish_texture_readback(device, queue, pending, None)
}

/// Readback buffers of preview sizes, kept for the next frame: otherwise
/// every drag draft allocates, maps and frees a buffer of its size (6 MB for
/// a 1.5 MP draft) in the driver.
#[derive(Default)]
struct ReadbackPool(Mutex<Vec<wgpu::Buffer>>);

/// Larger buffers (export tiles) are freed after use.
const POOLED_READBACK_MAX_BYTES: u64 = 16 << 20;
/// A tile in flight and the next one.
const POOLED_READBACKS: usize = 2;

impl ReadbackPool {
    fn take(&self, size: u64) -> Option<wgpu::Buffer> {
        let mut buffers = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let found = buffers.iter().position(|buffer| buffer.size() == size)?;
        Some(buffers.swap_remove(found))
    }

    fn keep(&self, buffer: wgpu::Buffer) {
        if buffer.size() > POOLED_READBACK_MAX_BYTES {
            return;
        }
        let mut buffers = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if buffers.len() >= POOLED_READBACKS {
            buffers.remove(0);
        }
        buffers.push(buffer);
    }
}

/// A texture region copied into a mappable buffer whose mapping has been
/// requested; `finish_texture_readback` waits for it.
struct PendingReadback {
    buffer: wgpu::Buffer,
    mapped: std::sync::mpsc::Receiver<Result<(), wgpu::BufferAsyncError>>,
    padded_bytes_per_row: u32,
    unpadded_bytes_per_row: u32,
    height: u32,
}

/// Submits the copy of a texture region and requests the mapping without
/// waiting, so the GPU can go on with the next submission meanwhile.
fn begin_texture_readback(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    origin: wgpu::Origin3d,
    size: wgpu::Extent3d,
    bytes_per_pixel: u32,
    pool: Option<&ReadbackPool>,
) -> PendingReadback {
    let unpadded_bytes_per_row = bytes_per_pixel * size.width;
    let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let padded_bytes_per_row = (unpadded_bytes_per_row + align - 1) & !(align - 1);
    let output_buffer_size = (padded_bytes_per_row * size.height) as u64;

    let buffer = pool
        .and_then(|pool| pool.take(output_buffer_size))
        .unwrap_or_else(|| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Readback Buffer"),
                size: output_buffer_size,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            })
        });

    let mut encoder =
        device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded_bytes_per_row),
                rows_per_image: Some(size.height),
            },
        },
        size,
    );

    gpu_submit::submit(device, queue, "readback copy", 0, Some(encoder.finish()));
    let (tx, mapped) = std::sync::mpsc::channel();
    buffer
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            let _ = tx.send(result);
        });
    PendingReadback {
        buffer,
        mapped,
        padded_bytes_per_row,
        unpadded_bytes_per_row,
        height: size.height,
    }
}

/// Waits for a readback started by `begin_texture_readback` and returns the
/// tightly packed rows.
fn finish_texture_readback(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    pending: PendingReadback,
    pool: Option<&ReadbackPool>,
) -> Result<Vec<u8>, String> {
    finish_texture_readback_with(device, queue, pending, pool, |mapped, padded, unpadded| {
        if padded == unpadded {
            mapped.to_vec()
        } else {
            let mut pixels = Vec::with_capacity(mapped.len() / padded * unpadded);
            for row in mapped.chunks_exact(padded) {
                pixels.extend_from_slice(&row[..unpadded]);
            }
            pixels
        }
    })
}

/// Waits for a readback and hands its mapped bytes (rows of the padded
/// length, then the unpadded length) to `consume`, without copying them.
fn finish_texture_readback_with<R>(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    pending: PendingReadback,
    pool: Option<&ReadbackPool>,
    consume: impl FnOnce(&[u8], usize, usize) -> R,
) -> Result<R, String> {
    let PendingReadback {
        buffer,
        mapped: rx,
        padded_bytes_per_row,
        unpadded_bytes_per_row,
        height,
    } = pending;
    #[cfg(feature = "performance-profiling")]
    let wait_stage = crate::performance::PerformanceStage::new("gpu_readback_wait");
    wait_without_blocking(device, queue, &rx)?.map_err(|e| e.to_string())?;
    #[cfg(feature = "performance-profiling")]
    drop(wait_stage);
    #[cfg(feature = "performance-profiling")]
    let _copy_stage = crate::performance::PerformanceStage::new("gpu_readback_copy");

    let buffer_slice = buffer.slice(..);
    let mapped = buffer_slice.get_mapped_range().map_err(|e| e.to_string())?;
    let rows = (padded_bytes_per_row * height) as usize;
    let pixels = consume(
        &mapped[..rows],
        padded_bytes_per_row as usize,
        unpadded_bytes_per_row as usize,
    );
    drop(mapped);
    buffer.unmap();
    if let Some(pool) = pool {
        pool.keep(buffer);
    }
    Ok(pixels)
}

/// Where a rendered tile goes in the output, relative to the output origin.
#[derive(Clone, Copy)]
struct TilePlacement {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

/// Copies a read-back tile (RGBA8 or RGBA32F rows) into the output pixels.
/// Copies a read-back tile (`rows` of `stride` bytes) into its place in the
/// output; 16-bit outputs come back as 32-bit floats.
fn store_tile(
    final_pixels: &mut RenderedPixels,
    tile: TilePlacement,
    out_width: u32,
    rows: &[u8],
    stride: usize,
) {
    let samples = tile.width as usize * 4;
    let rows = rows.chunks_exact(stride).take(tile.height as usize);
    let destination = |row: usize| {
        let start = ((tile.y as usize + row) * out_width as usize + tile.x as usize) * 4;
        start..start + samples
    };
    match final_pixels {
        RenderedPixels::U8(final_pixels) => {
            for (row, source) in rows.enumerate() {
                final_pixels[destination(row)].copy_from_slice(&source[..samples]);
            }
        }
        RenderedPixels::U16(final_pixels) => {
            for (row, source) in rows.enumerate() {
                for (sample, value) in final_pixels[destination(row)]
                    .iter_mut()
                    .zip(source.as_chunks::<4>().0)
                {
                    let value = f32::from_ne_bytes(*value);
                    *sample = if value.is_finite() {
                        (value.clamp(0.0, 1.0) * u16::MAX as f32).round() as u16
                    } else {
                        0
                    };
                }
            }
        }
    }
}

/// Converts the pixels of row `y` from column `x` on into the Rgba16Float
/// upload layout (`destination` holds 4 texels per pixel).
fn rgba_f16_row(img: &DynamicImage, x: u32, y: u32, destination: &mut [f16]) {
    let width = img.width() as usize;
    let first = y as usize * width + x as usize;
    let pixels = destination.len() / 4;
    // RAWs already contain linear RGB floats. Expanding them to an owned RGBA
    // float image first costs another 16 bytes per pixel (800 MB at 50 MP).
    // Convert directly into the upload payload, preserving the same f16 values.
    if let Some(rgb) = img.as_rgb32f() {
        let source = &rgb.as_raw()[first * 3..(first + pixels) * 3];
        for (rgba, rgb) in destination
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(source.as_chunks::<3>().0)
        {
            rgba[0] = f16::from_f32(rgb[0]);
            rgba[1] = f16::from_f32(rgb[1]);
            rgba[2] = f16::from_f32(rgb[2]);
            rgba[3] = f16::ONE;
        }
    } else if let Some(rgba) = img.as_rgba32f() {
        let source = &rgba.as_raw()[first * 4..(first + pixels) * 4];
        for (texel, value) in destination.iter_mut().zip(source) {
            *texel = f16::from_f32(*value);
        }
    } else {
        // Conversion is per pixel, so converting a copy of the row is exact.
        let source = img.crop_imm(x, y, pixels as u32, 1).to_rgba32f();
        for (texel, value) in destination.iter_mut().zip(source.as_raw()) {
            *texel = f16::from_f32(*value);
        }
    }
}

#[cfg(test)]
fn to_rgba_f16(img: &DynamicImage) -> Vec<f16> {
    let row_texels = (img.width() as usize * 4).max(1);
    let mut output = vec![f16::ZERO; img.width() as usize * 4 * img.height() as usize];
    for (y, row) in output.chunks_exact_mut(row_texels).enumerate() {
        rgba_f16_row(img, 0, y as u32, row);
    }
    output
}

/// Rows per input upload band; 256 rows of a 50 MP frame are 16 MB as f16.
const INPUT_UPLOAD_BAND_ROWS: u32 = 256;

/// Threads for CPU work under the GPU processor lock (input conversion,
/// the colour noise pyramid) of callers outside rayon (the
/// preview and multi view workers), apart from the global pool.
fn upload_pool() -> &'static rayon::ThreadPool {
    static POOL: std::sync::OnceLock<rayon::ThreadPool> = std::sync::OnceLock::new();
    POOL.get_or_init(|| {
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get().min(8));
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .thread_name(|i| format!("gpu-upload-{i}"))
            .start_handler(|_| mark_private_pool_thread())
            .build()
            .expect("GPU upload thread pool")
    })
}

/// Starts the pool foreground renders hand work to, if not yet started,
/// from the calling thread: its threads inherit the caller's scheduling
/// priority (Linux), so a lower-priority export thread must not be the one
/// to start it.
pub fn start_shared_pools() {
    upload_pool();
}

thread_local! {
    /// Set on the threads of a pool none of whose jobs waits for the GPU
    /// processor ([`mark_private_pool_thread`]).
    static PRIVATE_POOL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Marks the calling thread as one of a rayon pool none of whose jobs waits
/// for the GPU processor (the upload pool; an export worker's own pool, which
/// runs one photo at a time): its renders keep their parallel work in it. Call it from the
/// pool's start handler.
pub fn mark_private_pool_thread() {
    PRIVATE_POOL.set(true);
}

/// Whether the calling thread is a worker of a pool whose other jobs may wait
/// for the GPU processor (the global pool's thumbnail batches): while it
/// waits for work handed to another pool, it may run one of them, which
/// would then wait for a lock this thread holds.
fn in_shared_pool() -> bool {
    rayon::current_thread_index().is_some() && !PRIVATE_POOL.get()
}

/// Runs `work`, which holds the GPU processor lock and may use rayon (the
/// colour noise pyramid, a 16-bit mask's upload), in the upload pool: the
/// global pool's threads may all be waiting for that lock (thumbnail
/// batches), so its parallel work would never run. A worker of a shared pool
/// (a grid tile's) must not wait for it as rayon does, by running another
/// job of its pool: the next tile waits for the lock this one holds. So it
/// waits as a plain thread. An export worker's own pool runs `work` in
/// place, at the export's lower priority: in the upload pool the Develop
/// view's frames waited behind it (notes: parity-gaps/G44).
fn off_global_pool<R: Send>(work: impl FnOnce() -> R + Send) -> R {
    if in_shared_pool() {
        std::thread::scope(|scope| {
            scope
                .spawn(|| upload_pool().install(work))
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
        })
    } else if rayon::current_thread_index().is_some() {
        work()
    } else {
        upload_pool().install(work)
    }
}

/// The film grain tile's data. The first film grain render builds it while
/// holding the processor, and Rayon workers may be waiting for that
/// processor (thumbnail regeneration): `grain_tile` runs serially on the
/// calling thread (~0.1 s, once per process), so it neither waits for a pool
/// nor, called from a worker, steals a queued render that needs the
/// processor.
fn film_grain_tile_data(symmetric: bool) -> Vec<u32> {
    level_pairs(&if symmetric {
        rawtonic_engine::film_grain::symmetric_grain_tile()
    } else {
        rawtonic_engine::film_grain::grain_tile()
    })
}

/// The tile as the shader's `film_texel` reads it (G76/GRN1): per mip
/// (finest first) one plane per pair of neighbouring levels the shader
/// interpolates (plane `k0 + 1` holds levels `k0` and `k0 + 1` of every
/// texel, row by row; `k0 = -1` is the empty level, a zero half), instead
/// of the engine's texels of all levels side by side. A pixel and its
/// neighbours read one plane, which the caches keep: film grain cost 0.38
/// instead of 0.71 ms per megapixel of a display frame on Metal (M5 Pro;
/// `grain_frame_cost_probe`). Twice the words, the same halves, so every
/// value the shader reads is bit for bit the one it read before.
fn level_pairs(tile: &[u32]) -> Vec<u32> {
    use rawtonic_engine::film_grain::{LEVELS, mip_sides};
    let half =
        |texel: &[u32; LEVELS / 2], level: usize| (texel[level / 2] >> (16 * (level % 2))) & 0xffff;
    let mut out = Vec::with_capacity(tile.len() * 2);
    let mut start = 0;
    for side in mip_sides() {
        let mip = &tile[start..start + side * side * (LEVELS / 2)];
        start += mip.len();
        for pair in 0..LEVELS {
            out.extend(mip.as_chunks::<{ LEVELS / 2 }>().0.iter().map(|texel| {
                let lower = if pair == 0 { 0 } else { half(texel, pair - 1) };
                lower | (half(texel, pair) << 16)
            }));
        }
    }
    out
}

/// Creates the Rgba16Float input texture of `image` band by band.
///
/// Uploading in one call needs a full f16 copy and an equally large staging
/// buffer at the same time (8 bytes per pixel each, 400 MB apiece at 50 MP).
/// Here one converted band and at most two staged bands exist (16 MB each at
/// 50 MP). The texels are identical.
fn create_input_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    image: &DynamicImage,
    band_rows: u32,
) -> Result<wgpu::Texture, String> {
    let (width, height) = image.dimensions();
    create_window_texture(
        device,
        queue,
        image,
        Roi {
            x: 0,
            y: 0,
            width,
            height,
        },
        band_rows,
    )
}

/// An empty input texture (f16 RGBA) of a render's source.
fn input_texture(device: &wgpu::Device, width: u32, height: u32) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Input Texture"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba16Float,
        // Tests read the texels back.
        usage: wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_DST
            | if cfg!(test) {
                wgpu::TextureUsages::COPY_SRC
            } else {
                wgpu::TextureUsages::empty()
            },
        view_formats: &[],
    })
}

/// [`create_input_texture`] of `window` of `image` only.
fn create_window_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    image: &DynamicImage,
    window: Roi,
    band_rows: u32,
) -> Result<wgpu::Texture, String> {
    use rayon::prelude::*;

    let Roi {
        x: window_x,
        y: window_y,
        width,
        height,
    } = window;
    let texture = input_texture(device, width, height);
    let row_texels = width as usize * 4;
    let mut band = vec![f16::ZERO; row_texels * band_rows.min(height) as usize];
    let mut in_flight = None;
    for y in (0..height).step_by(band_rows as usize) {
        let rows = band_rows.min(height - y);
        let texels = &mut band[..row_texels * rows as usize];
        let convert = |texels: &mut [f16]| {
            texels
                .par_chunks_mut(row_texels)
                .enumerate()
                .for_each(|(row, texels)| {
                    rgba_f16_row(image, window_x, window_y + y + row as u32, texels)
                });
        };
        if in_shared_pool() {
            // A rayon worker (thumbnails, batch work) may hold the GPU
            // processor lock here: waiting for rayon jobs could run another
            // task of the pool on this thread that waits for the same lock.
            for (row, texels) in texels.chunks_mut(row_texels).enumerate() {
                rgba_f16_row(image, window_x, window_y + y + row as u32, texels);
            }
        } else if rayon::current_thread_index().is_some() {
            // An export worker's own pool (`off_global_pool`).
            convert(texels);
        } else {
            // Not the global pool: its threads may all be waiting for the
            // processor lock this caller holds (thumbnail batches), and the
            // conversion would never run.
            upload_pool().install(|| convert(texels));
        }
        // Copied into a staging buffer at once, so the band is reusable.
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d { x: 0, y, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            bytemuck::cast_slice(texels),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 8),
                rows_per_image: Some(rows),
            },
            wgpu::Extent3d {
                width,
                height: rows,
                depth_or_array_layers: 1,
            },
        );
        // A write stays staged until a submission executes it. Keep one band
        // in flight while the next one converts.
        queue.submit(std::iter::empty());
        let (tx, done) = std::sync::mpsc::channel();
        queue.on_submitted_work_done(move || {
            let _ = tx.send(());
        });
        if let Some(previous) = in_flight.replace(done) {
            wait_without_blocking(device, queue, &previous)
                .map_err(|e| format!("Failed while uploading the input texture: {e}"))?;
        }
    }
    Ok(texture)
}

#[repr(C)]
#[derive(Debug, Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
struct BlurParams {
    radius: u32,
    tile_offset_x: u32,
    tile_offset_y: u32,
    input_width: u32,
    input_height: u32,
    source_x: u32,
    source_y: u32,
    full_width: u32,
    full_height: u32,
    /// Rows the horizontal pass blurs above the input region, and all the
    /// rows it blurs: the vertical pass reads them (its whole radius at the
    /// region's edges).
    rows_above: u32,
    blurred_rows: u32,
    /// Bit 0: the blur carries the mean log2 luminance in alpha (the blurs
    /// Clarity version 2 reads, else alpha is 1). Bit 1: the input holds
    /// sRGB-encoded values (not a RAW), linearised for that luminance.
    flags: u32,
}

#[repr(C)]
#[derive(Debug, Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
struct FlareParams {
    amount: f32,
    is_raw: u32,
    exposure: f32,
    brightness: f32,
    contrast: f32,
    whites: f32,
    aspect_ratio: f32,
    gathered: u32,
    source_width: u32,
    source_height: u32,
    _pad: [u32; 2],
}

const PREVIEW_PIPELINE_COUNT: usize = 1 << 45;
/// The measured noise level above which the luminance noise reduction's
/// edge-preserving pass fades in (shader.wgsl `LUMA_NR_EDGE_NOISE.x`).
/// Exports of quieter photos, and of recipes without luminance noise
/// reduction, use pipelines compiled without it (`EDGE_NR` false): with the
/// pass present but idle, Metal compiled neighbouring arithmetic differently
/// and changed a few deep-shadow values by one 16-bit step.
const LUMA_NR_EDGE_NOISE_START: f32 = 0.005;
/// Display variant bits (see `create_preview_pipeline`): sharpen 1,
/// highlights 2, curves 4, masks 8, noise reduction 16, tone sliders 32,
/// relight 64, refined noise reduction 128, range-2 relight lights 256,
/// range-3 relight lights 512 (always with 256), range-4 relight lights 1024
/// (always with 512), sharpening response 7's Masking 2048, sharpening
/// response 8 4096, lowered Whites of tone version 12 8192, raised Shadows
/// of tone version 13 16384, lowered Highlights of tone version 14 32768,
/// Vibrance of vibrance version 2 65536, lowered Blacks of tone version 16
/// 262144, colour mixer response 2 131072,
/// Clarity or Structure version 3 524288, lowered Dehaze of dehaze version 2
/// 1048576, glow 2097152, Dehaze of dehaze version 3 4194304, halation 16777216, grain 33554432, raised Shadows'
/// level of tone version 19 67108864, raised Shadows' bounds of tone
/// version 20 134217728, lowered Whites' offset cap of tone version 22
/// 268435456, raised Shadows' and lowered Highlights' pixel anchor of tone
/// version 23 536870912, the base colour table of render version 22
/// 1073741824, lowered Highlights' edge fall-back of tone version 24
/// 2147483648, the exact luminance base of colour noise version 12
/// 4294967296, the path to white of render version 25 8589934592, Vibrance
/// of vibrance version 3 17179869184, raised Blacks' and lowered Whites'
/// side level of tone version 25 34359738368, raised Shadows' smaller lift
/// after lowered Exposure of tone version 26 68719476736, a built-in look
/// before colour grading of LUT version 3 (black and white) or 4 (colour)
/// 137438953472, manual chromatic aberration sampled between pixels
/// 274877906944, raised Shadows' region level of tone version 27
/// 549755813888, raised Shadows' deep lift and median-key gain of tone
/// version 28 1099511627776, fixed-in-pixels two-scale Texture of structure
/// version 4 2199023255552, lowered Clarity of clarity version 5
/// 4398046511104, raised Whites and lowered Blacks of tone version 29
/// 8796093022208.
const ALL_PREVIEW_FEATURES: usize = PREVIEW_PIPELINE_COUNT - 1;
/// Contrast, Shadows, Whites or Blacks on the photo or a layer. With the
/// relight bit, the costliest code for a cold NVIDIA driver cache to compile:
/// without both a variant compiled in 3.3 instead of 5.8 s (RTX 3080, G56).
const TONE_PREVIEW_FEATURE: usize = 32;
/// A relight light or depth surface.
const RELIGHT_PREVIEW_FEATURE: usize = 64;
/// Noise reduction with other than the default refinements (Detail,
/// Contrast, Color Detail, Smoothness): the shader's refined copy of the
/// noise reduction. Without it a display variant compiles only the default
/// copy: the RAW default variant 17 took 3.5 instead of 4.3 s on a cold
/// NVIDIA driver cache (RTX 3080, G56).
const REFINED_NR_PREVIEW_FEATURE: usize = 128;
/// A light of Relight's range version 2 (`RELIGHT_RANGE2`). Only recipes
/// with one compile its code: with it present but idle, Metal compiled the
/// relight stage differently and changed older lights' exports by one
/// 16-bit step in a few pixels.
const RELIGHT_RANGE2_FEATURE: usize = 256;
/// A light of Relight's range version 3 (`RELIGHT_RANGE3`), compiled only
/// for recipes with one for the same reason.
const RELIGHT_RANGE3_FEATURE: usize = 512;
/// A light of Relight's range version 4 (`RELIGHT_RANGE4`), compiled only
/// for recipes with one for the same reason.
const RELIGHT_RANGE4_FEATURE: usize = 1024;
/// Masking of sharpening response 7 on a RAW photo (`SHARPEN_V7`): only
/// recipes that use it compile its code. With its call present but idle,
/// Metal compiled the sharpening differently and changed older recipes'
/// exports by one 16-bit step in a few pixels.
const SHARPEN_V7_FEATURE: usize = 2048;
/// Sharpening response 8 on a RAW photo (`SHARPEN_V8`), compiled only for
/// recipes that use it for the same reason.
const SHARPEN_V8_FEATURE: usize = 4096;
/// Lowered Whites of tone version 12 (`WHITES_V12`, shader
/// `apply_tonal_adjustments_v12`), compiled only for recipes that use it:
/// with its call present but idle, Metal compiled the tone stage
/// differently and changed older recipes' exports by one 16-bit step in a
/// few pixels (40 of 280 preservation exports on the Mac mini).
const WHITES_V12_FEATURE: usize = 8192;
/// Raised Shadows of tone version 13 (`SHADOWS_V13`, shader
/// `apply_tonal_adjustments_v13`), compiled only for recipes that use it for
/// the same reason.
const SHADOWS_V13_FEATURE: usize = 16384;
/// Lowered Highlights of tone version 14 (`HIGHLIGHTS_V14`, shader
/// `apply_highlights_adjustment_v14`), compiled only for recipes that use it
/// for the same reason.
const HIGHLIGHTS_V14_FEATURE: usize = 32768;
/// Vibrance of vibrance version 2 (`VIBRANCE_V2`, shader
/// `apply_creative_color_v2`), compiled only for recipes that use it: with
/// its call present but idle, Metal compiled the shader differently and
/// changed older recipes' exports by up to two 16-bit steps in a few pixels
/// (170 of 280 preservation exports on the Mac mini).
const VIBRANCE_V2_FEATURE: usize = 65536;
/// Vibrance of vibrance version 3 (`VIBRANCE_V3`, shader
/// `apply_creative_color_v3`), compiled only for recipes that use it, beside
/// `VIBRANCE_V2_FEATURE`: with its code present but idle, Metal compiled
/// version 2 differently and moved saved version-2 edits' exports by up to
/// four 16-bit steps in 0.03–0.35 % of their pixels (VIB1, 8 photos × 5
/// raised settings).
const VIBRANCE_V3_FEATURE: usize = 1 << 34;
/// Lowered Blacks of tone version 16 (`BLACKS_V16`, shader
/// `blacks_v16_black_point`), compiled only for recipes that use it for the
/// same reason.
const BLACKS_V16_FEATURE: usize = 262144;
/// Colour mixer response 2 or 3 with a mixer slider moved (`HSL_V2`, shader
/// `apply_hsl_panel_v2` and `apply_hsl_panel_v3`, chosen by the recipe's
/// response), compiled only for recipes that use them: with its call present
/// but idle, Metal compiled the mixer differently and changed older recipes'
/// exports by one 16-bit step in a few pixels (12 of 326 preservation
/// exports on the laptop). In these variants the newer response runs
/// instead of version 1.
const HSL_V2_FEATURE: usize = 131072;
/// Clarity version 3 or Structure version 3 (`PRESENCE_V3`, shader
/// `apply_band_contrast_log_v3` / `apply_structure_v3`), compiled only for
/// recipes that use one for the same reason.
const PRESENCE_V3_FEATURE: usize = 524288;
/// Lowered Dehaze of dehaze version 2 (`DEHAZE_V2`, shader
/// `apply_dehaze_lower_v2`), compiled only for recipes that use it for the
/// same reason.
const DEHAZE_V2_FEATURE: usize = 1048576;
/// Glow on the photo or a layer (shader `ENABLE_GLOW`). Glow and halation
/// each carry a tone stage, so without the effects a display variant is far
/// less code: on AMD's Windows Vulkan driver, which inlines every call
/// before it drops unused code, the RAW default variant compiled in 8.1 s at
/// 0.7 GB peak private memory instead of 63 s at 4.1 GB (both without the
/// decided branches, `display_variant_ir`; 97 s at 7.8 GB as compiled
/// before; G76/WCC round 1, Radeon 680M). Each effect has its own bit
/// (`HALATION_FEATURE`, `GRAIN_FEATURE`): with one bit for all three, Glow
/// 30 on the WGT16 edit compiled glow, halation and four grain versions,
/// 117.1k inlined expressions and 5.95 GB, against 77.0k and 4.69 GB with
/// glow alone (G76/WCC8, probe round 16). Exports keep the code of all
/// three (`export_features`, `EFFECTS_FEATURES`), so their pixels stay as
/// they were.
const GLOW_FEATURE: usize = 2097152;
/// Halation on the photo or a layer (shader `ENABLE_HALATION`).
const HALATION_FEATURE: usize = 16777216;
/// Grain (shader `ENABLE_GRAIN`).
const GRAIN_FEATURE: usize = 33554432;
/// Every effect's bit: what export variants keep.
const EFFECTS_FEATURES: usize = GLOW_FEATURE | HALATION_FEATURE | GRAIN_FEATURE;
/// Dehaze of dehaze version 3 (`DEHAZE_V3`, shader `apply_dehaze_lower_v3`,
/// `apply_dehaze_raise_v3`), compiled only for recipes that use it for the
/// same reason.
const DEHAZE_V3_FEATURE: usize = 4194304;
/// Raised Shadows' level of tone version 19 (`SHADOWS_V19`, shader
/// `shadows_v19_level`), compiled only for recipes that use it, so older
/// recipes' pipelines keep the code they had.
const SHADOWS_V19_FEATURE: usize = 67108864;
/// Raised Shadows' bounds of tone version 20 (`SHADOWS_V20`, shader
/// `shadows_v20_gain`), compiled only for recipes that use them:
/// behind version 19's bit, Metal compiled version 19's recipes differently
/// (one 16-bit code in 31 of 108 M samples of an export with Shadows and
/// Blacks raised; notes: reference/preservation-run.md, PRV44).
const SHADOWS_V20_FEATURE: usize = 134217728;
/// Lowered Whites' offset cap of tone version 22 (`WHITES_V22`, shader
/// `whites_v22_offset`), compiled only for recipes of that version that
/// lower Whites, so older recipes' pipelines keep the code they had.
const WHITES_V22_FEATURE: usize = 268435456;
/// Raised Shadows' and lowered Highlights' pixel anchor of tone version 23
/// (`ANCHOR_V23`, shader `shadows_v23_gain`, `highlights_v23_target`),
/// compiled only for recipes of that version that use either, so older
/// recipes' pipelines keep the code they had.
const ANCHOR_V23_FEATURE: usize = 536870912;
/// The neutral RAW look's base colour table of render version 22
/// (`BASE_COLOUR`, shader `apply_base_colour`), compiled only for recipes
/// that use it, so older recipes' pipelines keep the code they had.
const BASE_COLOUR_FEATURE: usize = 1073741824;
/// Lowered Highlights' fall-back to its per-pixel response beside strong
/// edges of tone version 24 (`HIGHLIGHTS_V24`, shader
/// `apply_highlights_adjustment_v14`), compiled only for recipes of that
/// version that lower Highlights, so older recipes' pipelines keep the code
/// they had.
const HIGHLIGHTS_V24_FEATURE: usize = 2147483648;
/// The exact luminance base of colour noise version 12 (`COLOR_NR_V12`,
/// shader `nr_base_for_luma`), compiled only for recipes that use it, so
/// older recipes' pipelines keep the code they had: even with the new code
/// after the old result, Metal compiled the general pipeline of a version
/// 11 recipe differently (1 code in 4–47 pixels of two preservation
/// exports, BLUE1).
const COLOR_NR_V12_FEATURE: usize = 4294967296;
/// The neutral RAW look's path to white of render version 25
/// (`PATH_TO_WHITE`, shader `path_to_white`), compiled only for recipes
/// that use it, so older recipes' pipelines keep the code they had.
const PATH_TO_WHITE_FEATURE: usize = 8589934592;
/// Raised Blacks' and lowered Whites' side level beside strong edges of tone
/// version 25 (`EDGE_LEVEL_V25`, shader `edge_v25_side`), compiled only for
/// recipes of that version that raise Blacks or lower Whites, so older
/// recipes' pipelines keep the code they had.
const EDGE_LEVEL_V25_FEATURE: usize = 34359738368;
/// Raised Shadows' smaller lift after lowered Exposure of tone version 26
/// (`SHADOWS_EXPOSURE_V26`, shader `shadows_v26_exposure`), compiled only
/// for recipes of that version that raise Shadows and lower Exposure, so
/// older recipes' pipelines keep the code they had.
const SHADOWS_EXPOSURE_V26_FEATURE: usize = 68719476736;
/// A built-in (scene-referred) look before colour grading and vignetting
/// (`SCENE_LOOK_FIRST`): on a black-and-white photo of `lutVersion` 3 or
/// later (shader `bw_scene_look`: the look tints the grey), on a colour
/// photo of `lutVersion` 4 or later (`colour_scene_look`); compiled only for
/// recipes that have one, so other recipes' pipelines keep the code they
/// had.
const SCENE_LOOK_FIRST_FEATURE: usize = 1 << 37;
/// Manual chromatic aberration of `manualCaVersion` 2 (`CA_SUBPIXEL`,
/// shader `apply_ca_correction`: red and blue read bilinearly), compiled
/// only for recipes that move the sliders, so other recipes' pipelines keep
/// the code they had (with the branch in every pipeline, Metal rounded a
/// few pixels of photos without manual CA differently).
const CA_SUBPIXEL_FEATURE: usize = 1 << 38;
/// Raised Shadows' region level of tone version 27 (`SHADOWS_V27`, shader
/// `shadows_v27_level`: the level `clarity_base`'s `shadows_level` pass
/// leaves in the tonal blur's alpha), compiled only for recipes of that
/// version that raise Shadows, so older recipes' pipelines keep the code
/// they had.
const SHADOWS_V27_FEATURE: usize = 1 << 39;
/// Raised Shadows' deep lift and median-key gain of tone version 28
/// (`SHADOWS_V28`, shader `shadows_v28_gain`), compiled only for recipes of
/// that version that raise Shadows, so older recipes' pipelines keep the
/// code they had.
const SHADOWS_V28_FEATURE: usize = 1 << 40;
/// Structure version 4 (`STRUCTURE_V4`, shader `apply_structure_v4`), compiled
/// only for recipes of that version with Structure moved so older recipes keep
/// their bits.
const STRUCTURE_V4_FEATURE: usize = 1 << 41;
/// Lowered Clarity of clarity version 5 (`CLARITY_LOWER`, shader
/// `clarity_lower_gain`), compiled only for recipes that lower Clarity so
/// other recipes keep their bits.
const CLARITY_LOWER_FEATURE: usize = 1 << 42;
/// Raised Whites and lowered Blacks of tone version 29 (`WHITES_BLACKS_V29`,
/// shader `whites_blacks_v29`), compiled only for recipes that use them so
/// other recipes keep their bits and the display variants their size.
const WHITES_BLACKS_V29_FEATURE: usize = 1 << 43;
/// Lowered Highlights and raised Shadows of tone version 30 (`HLSH_V30`,
/// shader `hlsh_v30_q`, `hlsh_v30_apply`), compiled only for
/// recipes that use them so other recipes keep their bits and the display
/// variants their size.
const HLSH_V30_FEATURE: usize = 1 << 44;

/// Slots per page of a [`VariantTable`]: features that differ only in the
/// low bits (detail, noise reduction, tone, relight, sharpening responses)
/// share a page. 2^15 pages, as at 2^24 variants with 2^9 slots: the page
/// array stayed the size it was when the effects got a bit each (G76/WCC8)
/// and when tone version 20's raised Shadows (2^13 slots), version 22's
/// lowered Whites (2^14), version 23's pixel anchor (2^15), render
/// version 22's base colour (2^16), version 24's lowered Highlights
/// (2^17), colour noise version 12 (2^18), render version 25's path
/// to white (2^19) and vibrance version 3 (2^20) got one. Tone version
/// 25's side level doubles the pages instead (2^16 empty `OnceLock`s), so
/// every allocated page keeps its 2^20 slots (review r1 of SHBW1), and so
/// do tone version 26's Shadows after lowered Exposure (2^17), LUT
/// versions 3 and 4's look before grading (2^18), manual CA version 2's
/// sampling (2^19) and tone version 27's Shadows level (2^20).
const VARIANT_PAGE_BITS: u32 = 20;
const VARIANT_PAGE_SLOTS: usize = 1 << VARIANT_PAGE_BITS;
const VARIANT_PAGES: usize = PREVIEW_PIPELINE_COUNT / VARIANT_PAGE_SLOTS;

/// One slot per display variant, in pages allocated on first use: each
/// feature bit doubles the variant count, and at 2^19 variants a
/// processor's dense tables took 57 MB of memory and 9 ms of its creation,
/// though a session uses a handful of variants (notes:
/// benchmark-results/pvt-variant-tables-2026-11-09).
/// Indexing allocates the slot's page.
///
/// The page directory is two-level and lazy too: a flat directory of
/// 2^18 empty pages took 6 MB a table, 75 MB a processor, and doubled with
/// every feature bit (notes: benchmark-results/varsz1-2026-12-07). The page
/// number splits into a directory (high bits) and a page within it (low
/// bits), each about half of the page number's bits, so a fresh table holds
/// one small directory list that grows with the square root of the page
/// count: its top level doubles every second feature bit (notes:
/// benchmark-results/varsz2-2026-12-07).
struct VariantTable<T> {
    directories: Box<[std::sync::OnceLock<VariantDirectory<T>>]>,
}

/// The pages of one directory of a [`VariantTable`], allocated on first use.
type VariantDirectory<T> = Box<[std::sync::OnceLock<Box<[T]>>]>;

const _: () = assert!(VARIANT_PAGES.is_power_of_two());
/// Bits of the page number that select the page within its directory.
/// With an odd page-number width the top level takes the extra bit: an
/// empty top-level slot costs as much as an empty page slot, but a variant
/// touches one top level and up to three second-level lists (tone version
/// 30's bit: 5.6 MB of directories a processor instead of 7.9 MB).
const VARIANT_DIRECTORY_BITS: u32 = VARIANT_PAGES.trailing_zeros() / 2;
const VARIANT_DIRECTORY_SLOTS: usize = 1 << VARIANT_DIRECTORY_BITS;
const VARIANT_DIRECTORIES: usize = VARIANT_PAGES >> VARIANT_DIRECTORY_BITS;

impl<T: Default> VariantTable<T> {
    /// The slot of `features` if its page is allocated.
    #[cfg(test)]
    fn get(&self, features: usize) -> Option<&T> {
        self.page(features >> VARIANT_PAGE_BITS)
            .map(|page| &page[features & (VARIANT_PAGE_SLOTS - 1)])
    }

    /// Page `page` if it is allocated.
    #[cfg(test)]
    fn page(&self, page: usize) -> Option<&[T]> {
        self.directories[page >> VARIANT_DIRECTORY_BITS].get()?
            [page & (VARIANT_DIRECTORY_SLOTS - 1)]
            .get()
            .map(|page| &**page)
    }

    /// The allocated pages with their page numbers, in ascending order.
    #[cfg(test)]
    fn pages(&self) -> impl Iterator<Item = (usize, &[T])> {
        self.directories
            .iter()
            .enumerate()
            .filter_map(|(directory, pages)| pages.get().map(|pages| (directory, pages)))
            .flat_map(|(directory, pages)| {
                pages.iter().enumerate().filter_map(move |(page, slots)| {
                    slots
                        .get()
                        .map(|slots| ((directory << VARIANT_DIRECTORY_BITS) | page, &**slots))
                })
            })
    }

    /// Bytes of the page directories (top level and the allocated
    /// directories, not the pages).
    #[cfg(test)]
    fn directory_bytes(&self) -> usize {
        std::mem::size_of_val(&*self.directories)
            + self
                .directories
                .iter()
                .filter_map(std::sync::OnceLock::get)
                .map(|pages| std::mem::size_of_val(&**pages))
                .sum::<usize>()
    }

    /// The allocated slots whose features include all of `features`, in
    /// ascending order of their features, from `features` on.
    fn supersets(&self, features: usize) -> impl Iterator<Item = &T> {
        let high = features >> VARIANT_PAGE_BITS;
        let low = features & (VARIANT_PAGE_SLOTS - 1);
        let directory_bits = high >> VARIANT_DIRECTORY_BITS;
        let page_bits = high & (VARIANT_DIRECTORY_SLOTS - 1);
        self.directories
            .iter()
            .enumerate()
            .skip(directory_bits)
            .filter(move |&(directory, _)| directory & directory_bits == directory_bits)
            .filter_map(|(_, pages)| pages.get())
            .flat_map(move |pages| {
                pages
                    .iter()
                    .enumerate()
                    .filter(move |&(page, _)| page & page_bits == page_bits)
                    .filter_map(|(_, page)| page.get())
            })
            .flat_map(move |page| {
                page.iter()
                    .enumerate()
                    .filter(move |&(slot, _)| slot & low == low)
                    .map(|(_, slot)| slot)
            })
    }
}

impl<T: Default> std::ops::Index<usize> for VariantTable<T> {
    type Output = T;

    fn index(&self, features: usize) -> &T {
        let page = features >> VARIANT_PAGE_BITS;
        &self.directories[page >> VARIANT_DIRECTORY_BITS].get_or_init(|| {
            (0..VARIANT_DIRECTORY_SLOTS)
                .map(|_| std::sync::OnceLock::new())
                .collect()
        })[page & (VARIANT_DIRECTORY_SLOTS - 1)]
            .get_or_init(|| (0..VARIANT_PAGE_SLOTS).map(|_| T::default()).collect())
            [features & (VARIANT_PAGE_SLOTS - 1)]
    }
}

fn variant_table<T>() -> VariantTable<T> {
    VariantTable {
        directories: (0..VARIANT_DIRECTORIES)
            .map(|_| std::sync::OnceLock::new())
            .collect(),
    }
}
/// A RAW with the default detail settings (Sharpening 40, Color 25) and the
/// newest sharpening response.
const RAW_DEFAULT_PREVIEW_FEATURES: usize = 1
    | 16
    | SHARPEN_V8_FEATURE
    | BASE_COLOUR_FEATURE
    | COLOR_NR_V12_FEATURE
    | PATH_TO_WHITE_FEATURE;

/// The display variants compiled after the RAW default one at start: edited
/// RAWs, other photos often without any detail feature, and the all-enabled
/// variant that renders any recipe until its own variant is ready.
const START_PREVIEW_FEATURES: [usize; 3] = [
    RAW_DEFAULT_PREVIEW_FEATURES | TONE_PREVIEW_FEATURE,
    0,
    ALL_PREVIEW_FEATURES,
];

#[derive(Clone)]
pub struct DisplayFrameIdentity {
    pub path: String,
    pub source: std::sync::Weak<DynamicImage>,
    pub load_generation: usize,
    pub render_generation: usize,
}

impl DisplayFrameIdentity {
    pub fn matches(
        &self,
        path: &str,
        source: &Arc<DynamicImage>,
        load: usize,
        render: usize,
    ) -> bool {
        self.path == path
            && self.source.ptr_eq(&Arc::downgrade(source))
            && self.load_generation == load
            && self.render_generation == render
    }
}

struct DisplayFrame {
    identity: DisplayFrameIdentity,
    /// Full photo dimensions when the texture holds only `roi`.
    region: Option<(u32, u32)>,
    roi: Roi,
    /// The first photo pixel of the texture and its size: `roi` and, until
    /// it is drawn, the pan margin around it.
    texture: Roi,
}

/// The settled region shown whose pan margin may still be drawn into its
/// working texture; gone with the next display frame.
struct RegionMargin {
    /// `WgpuDisplay::frame_serial` of its frame.
    serial: u64,
    frame: Roi,
    targets: Arc<DisplayTargets>,
}

pub fn preview_sample_roi(width: u32, height: u32, x: f64, y: f64) -> Option<Roi> {
    if width == 0
        || height == 0
        || !x.is_finite()
        || !y.is_finite()
        || !(0.0..=1.0).contains(&x)
        || !(0.0..=1.0).contains(&y)
    {
        return None;
    }
    let center_x = (x * width as f64).floor() as u32;
    let center_y = (y * height as f64).floor() as u32;
    let left = center_x.saturating_sub(5);
    let top = center_y.saturating_sub(5);
    Some(Roi {
        x: left,
        y: top,
        width: (center_x + 6).min(width) - left,
        height: (center_y + 6).min(height) - top,
    })
}

/// The display pixel a normalised point falls on (the centre of
/// [`preview_sample_roi`]).
pub fn sample_center(width: u32, height: u32, x: f64, y: f64) -> (u32, u32) {
    (
        ((x * width as f64).floor() as u32).min(width.saturating_sub(1)),
        ((y * height as f64).floor() as u32).min(height.saturating_sub(1)),
    )
}

/// A block of the shown frame, in sRGB 0–255 ([`GpuProcessor::sample_display_patch`]).
#[derive(Clone, Debug, PartialEq)]
pub struct DisplayPatch {
    /// Where the block starts in the full 11 × 11 picker block (it is
    /// clipped at the photograph's edges and the rendered part).
    pub column: u32,
    pub row: u32,
    pub width: u32,
    pub height: u32,
    /// Row-major R, G, B per pixel, each display pixel converted on its own.
    pub pixels: Vec<u8>,
    /// The sampled pixel, in block coordinates.
    pub center: [u32; 2],
    /// The colour pickers' value: the mean of the whole 11 × 11 block
    /// (display values averaged, then converted, as the pickers always did);
    /// `None` when part of it was not rendered.
    pub mean: Option<[f64; 3]>,
    /// The display frame's size: one cell covers (photograph width /
    /// frame width) photograph pixels.
    pub frame: [u32; 2],
}

fn display_patch(
    space: rawtonic_engine::output_color_space::OutputColorSpace,
    raw: &[u8],
    read: Roi,
    block: Roi,
    center: (u32, u32),
    frame: (u32, u32),
) -> DisplayPatch {
    let mean = (read == block)
        .then(|| mean_rgb8(raw).map(|rgb| display_to_srgb(space, rgb)))
        .flatten();
    let pixels = raw
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|pixel| {
            display_to_srgb(space, [0, 1, 2].map(|c| f64::from(pixel[c])))
                .map(|value| value.round().clamp(0.0, 255.0) as u8)
        })
        .collect();
    DisplayPatch {
        column: read.x - block.x,
        row: read.y - block.y,
        width: read.width,
        height: read.height,
        pixels,
        center: [center.0 - read.x, center.1 - read.y],
        mean,
        frame: [frame.0, frame.1],
    }
}

pub fn mean_rgb8(pixels: &[u8]) -> Option<[f64; 3]> {
    let pixels = pixels.as_chunks::<4>().0;
    if pixels.is_empty() {
        return None;
    }
    let mut sums = [0u64; 3];
    for pixel in pixels {
        for channel in 0..3 {
            sums[channel] += pixel[channel] as u64;
        }
    }
    Some(sums.map(|sum| sum as f64 / pixels.len() as f64))
}

struct DisplayTargets {
    width: u32,
    height: u32,
    working_texture: wgpu::Texture,
    /// The frame's `analytics_output` (shader.wgsl), which the histogram
    /// reads; kept beside the working texture, as partial frames re-render
    /// only some pixels of both.
    analytics_texture: wgpu::Texture,
    output_texture: wgpu::Texture,
    output_texture_view: wgpu::TextureView,
}

pub struct GpuProcessor {
    context: GpuContext,
    blur_bgl: wgpu::BindGroupLayout,
    colour_grid: [wgpu::ComputePipeline; 4],
    h_blur_pipeline: wgpu::ComputePipeline,
    v_blur_pipeline: wgpu::ComputePipeline,
    blur_params_buffer: wgpu::Buffer,
    /// Clarity version 4's reduced-grid base (`clarity_base`), compiled at
    /// its first use: a processor's start compiles nothing for it. A frame
    /// may give way while it compiles (`LazyPass`, G24/EDA4).
    clarity_base:
        Arc<frame_supersession::LazyPass<Result<clarity_base::ClarityBasePasses, String>>>,
    /// Tone version 25's side level gate (`edge_gate`), compiled at its
    /// first use like `clarity_base`.
    edge_gate: Arc<frame_supersession::LazyPass<Result<edge_gate::EdgeGatePasses, String>>>,
    /// Lowered Clarity's fields (`clarity_lower`), compiled at their first
    /// use like `clarity_base`.
    clarity_lower:
        Arc<frame_supersession::LazyPass<Result<clarity_lower::ClarityLowerPasses, String>>>,

    flare_bgl_0: wgpu::BindGroupLayout,
    flare_bgl_1: wgpu::BindGroupLayout,
    flare_threshold_pipeline: wgpu::ComputePipeline,
    flare_ghosts_pipeline: wgpu::ComputePipeline,
    flare_params_buffer: wgpu::Buffer,
    flare_threshold_view: wgpu::TextureView,
    flare_ghosts_view: wgpu::TextureView,
    flare_final_view: wgpu::TextureView,
    flare_sampler: wgpu::Sampler,
    relight_depth_cache: Mutex<Option<([u32; 4], RelightDepthViews)>>,
    relight_pattern_cache: Mutex<Option<([u32; 2], wgpu::TextureView)>>,

    main_bgl: wgpu::BindGroupLayout,
    /// The general pipeline, compiled on its own thread from construction:
    /// without a warm driver cache it takes 16 s on NVIDIA/Linux.
    main_pipeline: BackgroundPipeline,
    /// Opens when the RAW default variant settles (see `StartGate`).
    start_gate: Arc<StartGate>,
    /// Whether the start's pipelines are compiled ahead (`compiles_ahead`).
    compiles_ahead: bool,
    /// The general pipelines (8-bit, high precision) with the luminance
    /// noise reduction's edge-preserving pass, compiled on first use.
    edge_pipelines: [std::sync::OnceLock<Option<wgpu::ComputePipeline>>; MAIN_OUTPUTS],
    /// General pipelines with the luminance noise profile (recipes of the
    /// multi-scale colour noise reduction), by [`MainOutput`][edge pass];
    /// the others are compiled without it (`LUMA_PROFILE` false) so earlier
    /// recipes' exports stay bit-exact.
    profile_pipelines: [[std::sync::OnceLock<Option<wgpu::ComputePipeline>>; 2]; MAIN_OUTPUTS],
    /// General pipelines reading the global curves from their table
    /// (`LONG_CURVES`, curves with more than 16 points), by
    /// [`MainOutput`][luminance noise profile][edge pass].
    long_curve_pipelines:
        [[[std::sync::OnceLock<Option<wgpu::ComputePipeline>>; 2]; 2]; MAIN_OUTPUTS],
    /// General pipelines with Relight's range-2 code (`RELIGHT_RANGE2`),
    /// response 7's Masking (`SHARPEN_V7`) or response 8 (`SHARPEN_V8`), for
    /// recipes that use them, by [`MainOutput`][`sharpen_level`][range
    /// level][curve table][luminance noise profile][edge pass]; the others
    /// are compiled without them.
    range2_pipelines: Range2Pipelines,
    /// `range2_pipelines` with colour mixer response 2 or 3 (`HSL_V2`).
    mixer_feature_pipelines: MixerFeaturePipelines,
    /// `range2_pipelines` with Structure version 4 (`STRUCTURE_V4`), kept in a
    /// sparse table so `MixerFeaturePipelines` does not double in size.
    structure_v4_general_pipelines:
        VariantTable<std::sync::OnceLock<Option<wgpu::ComputePipeline>>>,
    /// `range2_pipelines` with lowered Clarity (`CLARITY_LOWER`), with or
    /// without Structure version 4 (`clarity_lower_slot`).
    clarity_lower_general_pipelines:
        VariantTable<std::sync::OnceLock<Option<wgpu::ComputePipeline>>>,
    /// The global curve table in `curve_luts_buffer`'s first slot.
    curve_table_loaded: Mutex<Option<Arc<Vec<[f32; 4]>>>>,
    detail_bgl: wgpu::BindGroupLayout,
    detail_layout: wgpu::PipelineLayout,
    /// Compiled off the render worker on first use; `None` if it failed.
    /// By `detail_pipeline_slot` (`SHARPEN_V7`, `SHARPEN_V8`, and for the
    /// sharpening's mask view `SHARPEN_VIEW`).
    detail_pipeline: [Arc<std::sync::OnceLock<Option<wgpu::ComputePipeline>>>; DETAIL_SLOTS],
    detail_compilation: [std::sync::OnceLock<()>; DETAIL_SLOTS],
    /// The detail-cache passes a frame has asked for or will read
    /// (`detail_pipelines_after_start` compiles them first, as compiles a
    /// frame waits for).
    detail_wanted: [Arc<Wanted>; DETAIL_SLOTS],
    preview_pipelines: Arc<VariantTable<std::sync::OnceLock<wgpu::ComputePipeline>>>,
    preview_compilation: Arc<VariantTable<std::sync::OnceLock<()>>>,
    /// Display variants that failed validation (never set in `preview_pipelines`).
    preview_failed: Arc<VariantTable<std::sync::atomic::AtomicBool>>,
    /// Display variants that read the layer sums (`LAYER_SUMS`), by features.
    layer_sum_pipelines: Arc<VariantTable<std::sync::OnceLock<wgpu::ComputePipeline>>>,
    layer_sum_compilation: Arc<VariantTable<std::sync::OnceLock<()>>>,
    /// Under a compile limit: the display variants compiled in idle time
    /// (`idle_compiles`).
    idle_compiles: Option<idle_compiles::IdleCompilesOwner>,
    /// Display variants with the sharpening view (`create_sharpen_view_pipeline`),
    /// by features, compiled off the render worker on first use.
    sharpen_view_pipelines: Arc<VariantTable<std::sync::OnceLock<wgpu::ComputePipeline>>>,
    sharpen_view_compilation: VariantTable<std::sync::OnceLock<()>>,
    preview_shader: wgpu::ShaderModule,
    /// The same shader as naga IR, from which display variants compile
    /// without the code their constants rule out (`display_variant_ir`).
    display_shader: Arc<DisplayShader>,
    /// Under a compile limit: the effects' passes (`effect_passes`,
    /// G76/EFX); the layouts then hold their bindings and display variants
    /// are their main passes.
    effect_passes: Option<Arc<effect_passes::EffectPasses>>,
    /// The 8-bit and the high-precision shader as naga IR without the
    /// display-only reshapes: export variants compile from it with the
    /// branches their constants decide removed (`export_pipeline`).
    export_shaders: ExportShaders,
    preview_layout: wgpu::PipelineLayout,
    /// `None` records a variant that failed validation; exports use the general pipeline.
    export_pipelines: VariantTable<std::sync::OnceLock<Option<wgpu::ComputePipeline>>>,
    high_precision_export_pipelines:
        VariantTable<std::sync::OnceLock<Option<wgpu::ComputePipeline>>>,
    high_precision_shader: wgpu::ShaderModule,
    high_precision_layout: wgpu::PipelineLayout,
    high_precision_bgl: wgpu::BindGroupLayout,
    high_precision_pipeline: std::sync::OnceLock<Result<wgpu::ComputePipeline, String>>,
    /// The float tiles, for [`TILE_SIZE`] and [`EXPORT_TILE_SIZE`] tiles
    /// (`float_tile_index`).
    high_precision_tile: FloatTiles,
    /// [`MainOutput::Deferred`]: specialized variants by features, the
    /// general pipeline, and the tile the main pass writes.
    deferred_export_pipelines: VariantTable<std::sync::OnceLock<Option<wgpu::ComputePipeline>>>,
    deferred_pipeline: BackgroundPipeline,
    deferred_tile: FloatTiles,
    export_detail_tile: FloatTiles,
    /// `encode_deferred` into an 8-bit and a high-precision output tile.
    encode_bgls: [wgpu::BindGroupLayout; 2],
    encode_pipelines: [std::sync::OnceLock<Result<wgpu::ComputePipeline, String>>; 2],
    tile_output_size: wgpu::Extent3d,
    /// Whether renders that allow it run in [`EXPORT_TILE_SIZE`] tiles
    /// (`render_tile_size`): export processors, and every processor on a
    /// GPU that needs short submissions (`short_submissions`).
    small_export_tiles: bool,
    adjustments_buffer: wgpu::Buffer,
    /// Count, then the tile-local regions of the current dispatch.
    render_regions_buffer: wgpu::Buffer,
    prepared_layers_buffer: wgpu::Buffer,
    curve_luts_buffer: wgpu::Buffer,
    curve_lut_cache: Mutex<Vec<CurveLutEntry>>,
    /// Per layer: the Luminance curve whose table is in `curve_luts_buffer`.
    luminance_lut_cache: Mutex<Vec<CurveLutEntry>>,
    /// The camera-profile tables currently in `curve_luts_buffer` (key).
    camera_profile_loaded: Mutex<Option<u32>>,
    dummy_blur_view: wgpu::TextureView,
    /// 1 × 1 × 1 R32Float D2Array placeholder for `texture_levels_texture`
    /// when Structure version 4 is inactive.
    dummy_level_array_view: wgpu::TextureView,
    empty_mask_view: wgpu::TextureView,
    mask_cache: Mutex<Option<MaskTextureCache>>,
    layer_sums_pipeline: wgpu::ComputePipeline,
    layer_sums_bgl: wgpu::BindGroupLayout,
    /// Bound for the variants that do not read the layer sums.
    layer_sums_off: wgpu::Buffer,
    layer_sums: Mutex<Option<LayerSumsCache>>,
    blur_cache: Mutex<BlurCache>,
    /// `SHARED_MEMORY` when the processor was made.
    shared_memory: u64,
    readback_pool: ReadbackPool,
    /// The multi-scale colour noise reduction's passes (None if they failed
    /// to compile: the cross-bilateral filter runs).
    chroma_pipelines: Option<ChromaPipelines>,
    /// The area downsample of tone version 29's anchor proxy (`tone_proxy`).
    tone_proxy_downsample: std::sync::OnceLock<crate::tone_proxy::DownsamplePipeline>,
    /// Its slot is background-only: CPU-readback renders pause between
    /// their tiles while foreground renders run (`processor_turns`). Set
    /// each time the slot is locked.
    pauses_for_foreground: bool,
    /// Tiles before which a render paused for foreground renders.
    #[cfg(test)]
    tile_pauses: std::sync::atomic::AtomicUsize,
    #[cfg(test)]
    force_mask_upload: std::sync::atomic::AtomicBool,
    #[cfg(test)]
    mask_upload_layers: std::sync::atomic::AtomicUsize,
    #[cfg(test)]
    mask_upload_bytes: std::sync::atomic::AtomicUsize,
    #[cfg(test)]
    mask_cache_budget: std::sync::atomic::AtomicUsize,
    #[cfg(test)]
    force_full_preparation: std::sync::atomic::AtomicBool,
    #[cfg(test)]
    force_inline_detail: std::sync::atomic::AtomicBool,
    #[cfg(test)]
    force_fallback_variant: std::sync::atomic::AtomicBool,
    /// Display frames render as before any display variant is ready.
    #[cfg(test)]
    force_general_display: std::sync::atomic::AtomicBool,
    #[cfg(test)]
    force_exact_curves: std::sync::atomic::AtomicBool,
    /// Display frames evaluate the Luminance curve directly, as exports.
    #[cfg(test)]
    force_direct_luminance: std::sync::atomic::AtomicBool,
    /// The display shader evaluates neutral RGB curves instead of skipping
    /// them (`LAYER_RGB_CURVES_NEUTRAL`).
    #[cfg(test)]
    force_neutral_rgb_curves: std::sync::atomic::AtomicBool,
    /// Luminance tables built (`update_luminance_luts`).
    #[cfg(test)]
    luminance_lut_builds: std::sync::atomic::AtomicUsize,
    #[cfg(test)]
    force_general_pipeline: std::sync::atomic::AtomicBool,
    #[cfg(test)]
    force_legacy_curves: std::sync::atomic::AtomicBool,
    /// Renders as if the luminance noise reduction had no edge-preserving pass.
    #[cfg(test)]
    force_plain_noise_reduction: std::sync::atomic::AtomicBool,
    #[cfg(test)]
    force_unprepared_layers: std::sync::atomic::AtomicBool,
    /// Exports render as under a compile limit with the display variant
    /// (`exports_with_display_variant`).
    #[cfg(test)]
    force_export_display: std::sync::atomic::AtomicBool,
    #[cfg(test)]
    unprepared_layer_pipelines: VariantTable<std::sync::OnceLock<wgpu::ComputePipeline>>,
    #[cfg(test)]
    legacy_curve_pipelines: VariantTable<std::sync::OnceLock<wgpu::ComputePipeline>>,
    dummy_lut_view: wgpu::TextureView,
    dummy_lut_sampler: wgpu::Sampler,
    /// The shaper stage's buffer for LUTs without one (no curve).
    no_lut_shaper: wgpu::Buffer,
    /// Film grain's tile (`grainVersion` 3, rawtonic_engine::film_grain),
    /// made the first time a recipe needs it; `no_film_grain` stands in.
    film_grain_tile: std::sync::OnceLock<wgpu::Buffer>,
    /// The symmetric tile of `grainVersion` 4, likewise.
    symmetric_film_grain_tile: std::sync::OnceLock<wgpu::Buffer>,
    no_film_grain: wgpu::Buffer,
    ping_pong_view: wgpu::TextureView,

    pub tile_output_texture: wgpu::Texture,
    pub tile_output_texture_view: wgpu::TextureView,
    /// `analytics_output` of a tile (shader.wgsl), made for the first render
    /// with analytics; `no_analytics_output` (8-bit, high precision) stands
    /// in for the others.
    tile_analytics: std::sync::OnceLock<(wgpu::Texture, wgpu::TextureView)>,
    no_analytics_output: [wgpu::TextureView; 2],
    // Full-image presentation targets are unnecessary for CPU readback jobs.
    // Keep only the current display size instead of the largest image/export.
    display_targets: Mutex<Option<Arc<DisplayTargets>>>,
    scope_reducer: std::sync::OnceLock<scope_reduce::Reducer>,
    analytics_readback: std::sync::OnceLock<LatestJobSender<AnalyticsReadbackJob>>,
    display_frame: Mutex<Option<DisplayFrame>>,
    region_margin: Mutex<Option<RegionMargin>>,
    display_render_state: Mutex<Option<DisplayRenderState>>,
    #[cfg(test)]
    force_full_display_render: std::sync::atomic::AtomicBool,
    #[cfg(test)]
    last_display_render_pixels: std::sync::atomic::AtomicU64,
    /// Display frames use the layer sums only when a test asks for them, so
    /// exact comparisons elsewhere keep the per-layer loop.
    #[cfg(test)]
    layer_sums_enabled: std::sync::atomic::AtomicBool,
    /// Frames rendered from the layer sums: (all, with a layer left out).
    #[cfg(test)]
    layer_sum_frames: [std::sync::atomic::AtomicUsize; 2],
    // Must drop last, after the idle worker and unopened gates are cancelled.
    #[cfg(all(target_os = "linux", feature = "test-support"))]
    _test_compiles: test_compiles::Processor,
}

/// One active job and one replaceable latest pending job. The signal channel
/// carries no image buffers; dropping the sender stops the worker after draining.
pub struct LatestJobSender<T> {
    pending: Arc<Mutex<Option<T>>>,
    wake: std::sync::mpsc::SyncSender<()>,
}

impl<T> Clone for LatestJobSender<T> {
    fn clone(&self) -> Self {
        Self {
            pending: Arc::clone(&self.pending),
            wake: self.wake.clone(),
        }
    }
}

impl<T> LatestJobSender<T> {
    pub fn send(&self, job: T) {
        *self
            .pending
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Some(job);
        let _ = self.wake.try_send(());
    }

    /// [`send`](Self::send) unless the pending job is newer than `job` by
    /// `generation`: a late older job never replaces a newer one that is
    /// waiting for the busy worker (checked under the same lock).
    pub fn send_unless_older(&self, job: T, generation: impl Fn(&T) -> u64) {
        {
            let mut pending = self
                .pending
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if pending
                .as_ref()
                .is_some_and(|waiting| generation(waiting) > generation(&job))
            {
                return;
            }
            *pending = Some(job);
        }
        let _ = self.wake.try_send(());
    }
}

pub fn start_latest_job_worker<T: Send + 'static>(
    mut process: impl FnMut(T) + Send + 'static,
) -> LatestJobSender<T> {
    let pending = Arc::new(Mutex::new(None));
    let worker_pending = Arc::clone(&pending);
    let (wake, receive) = std::sync::mpsc::sync_channel(1);
    rawtonic_runtime::spawn_render_thread("latest-job", move || {
        while receive.recv().is_ok() {
            let job = worker_pending
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .take();
            if let Some(job) = job {
                process(job);
            }
        }
    });
    LatestJobSender { pending, wake }
}

struct AnalyticsReadbackJob {
    check: Option<preview_recovery::Observation>,
    reduced: Option<scope_reduce::Pending>,
    buffer: wgpu::Buffer,
    width: u32,
    height: u32,
    padded_bytes_per_row: u32,
    // None for a recovery-only histogram of a visible region.
    analytics: Option<AnalyticsConfig>,
    space: OutputColorSpace,
    proof_space: Option<OutputColorSpace>,
    proof_warning: bool,
}

fn complete_analytics_readback(device: &wgpu::Device, job: AnalyticsReadbackJob) {
    #[cfg(feature = "performance-profiling")]
    let _stage = crate::performance::PerformanceStage::new("analytics_readback");
    let buffer_slice = job.buffer.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    buffer_slice.map_async(wgpu::MapMode::Read, move |result| {
        let _ = tx.send(result);
    });
    // A blocking wgpu poll holds the device fence lock until the GPU finishes,
    // which stalls every other thread's submit and present, including the
    // frame this readback belongs to. Poll briefly instead.
    let deadline = Instant::now() + std::time::Duration::from_secs(60);
    let mapped = loop {
        if let Err(error) = poll(device, wgpu::PollType::Poll) {
            log::error!("Async analytics readback poll failed: {error}");
            return;
        }
        match rx.try_recv() {
            Ok(result) => break result,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => return,
            Err(std::sync::mpsc::TryRecvError::Empty) if Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_micros(500));
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
        }
    };
    if mapped.is_err() {
        return;
    }
    let Ok(mapped) = buffer_slice.get_mapped_range() else {
        job.buffer.unmap();
        return;
    };
    if let Some(reduced) = job.reduced {
        let bytes = mapped.to_vec();
        drop(mapped);
        job.buffer.unmap();
        let (image, clipped) = reduced.finish(job.buffer, &bytes);
        if let Some(check) = job.check
            && let Some((counts, _)) = &image.counts
        {
            check.finish(&counts.luma);
        }
        let Some(analytics) = job.analytics else {
            return;
        };
        send_scope_frame(
            analytics,
            job.space,
            job.proof_space,
            job.proof_warning,
            image,
            clipped,
        );
        return;
    }
    let unpadded_bytes_per_row = job.width as usize * 4;
    let pixels = if job.padded_bytes_per_row as usize == unpadded_bytes_per_row {
        mapped.to_vec()
    } else {
        let mut pixels = Vec::with_capacity(unpadded_bytes_per_row * job.height as usize);
        for row in mapped.chunks_exact(job.padded_bytes_per_row as usize) {
            pixels.extend_from_slice(&row[..unpadded_bytes_per_row]);
        }
        pixels
    };
    drop(mapped);
    job.buffer.unmap();
    let Some(analytics) = job.analytics else {
        return;
    };
    send_analytics(
        analytics,
        job.space,
        job.proof_space,
        job.proof_warning,
        job.width,
        job.height,
        pixels,
    );
}

/// Sends the analytics of `pixels`, a render's `analytics_output`: the
/// image without the clipping warnings or the colour range view, and in alpha
/// the clipping sides of each pixel (1 shadows, 2 highlights).
fn send_analytics(
    analytics: AnalyticsConfig,
    space: OutputColorSpace,
    proof_space: Option<OutputColorSpace>,
    proof_warning: bool,
    width: u32,
    height: u32,
    pixels: Vec<u8>,
) {
    let clipped = clipped_sides(&pixels);
    if let AnalyticsSink::ClipMarks(marks) = analytics.sender {
        let per_pixel = pixels.iter().skip(3).step_by(4).copied().collect();
        let _ = marks.send(ClipMarks {
            all: clipped.union(analytics.also_clipped),
            per_pixel,
        });
        return;
    }
    if let Some(image) = ImageBuffer::<Rgba<u8>, _>::from_raw(width, height, pixels) {
        send_scope_frame(
            analytics,
            space,
            proof_space,
            proof_warning,
            Arc::new(DynamicImage::ImageRgba8(image)).into(),
            clipped,
        );
    }
}

fn send_scope_frame(
    analytics: AnalyticsConfig,
    space: OutputColorSpace,
    proof_space: Option<OutputColorSpace>,
    proof_warning: bool,
    image: AnalyticsImage,
    clipped: ClippedSides,
) {
    if let AnalyticsSink::Scopes(sender) = analytics.sender {
        sender.send_unless_older(
            AnalyticsJob {
                path: analytics.path,
                image: Arc::new(image),
                compute_waveform: analytics.compute_waveform,
                active_waveform_channel: analytics.active_waveform_channel,
                interactive: analytics.interactive,
                clipped: clipped.union(analytics.also_clipped),
                space,
                proof_space,
                proof_warning,
                crop_edit: analytics.crop_edit,
                generation: analytics.generation,
                layer_masks: analytics.layer_masks,
                also_clipped_layers: analytics.also_clipped_layers,
            },
            |job| job.generation,
        );
    }
}

/// The clipping sides and channels marked in the alpha of `analytics_output`
/// pixels (`ClippedSides::from_marks`): every pixel, not only the ones the
/// histogram samples.
fn clipped_sides(rgba: &[u8]) -> ClippedSides {
    let marks = rgba
        .par_chunks(4 * 65_536)
        .map(|chunk| {
            chunk
                .iter()
                .skip(3)
                .step_by(4)
                .fold(0u8, |marks, &a| marks | a)
        })
        .reduce(|| 0, |a, b| a | b);
    ClippedSides::from_marks(marks)
}

/// Strong references keep mask pixels immutable while their uploaded layers are
/// retained. Arc::make_mut creates a new identity before modifying cached pixels.
/// A single entry bounds retention across images and preview resolutions.
struct MaskTextureCache {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    width: u32,
    height: u32,
    /// 16-bit layers (`MASK_WIDE_FORMAT`) rather than bytes.
    wide: bool,
    masks: Vec<Arc<MaskBitmap>>,
    bytes: usize,
}

#[derive(Clone)]
struct RelightDepthViews {
    legacy: wgpu::TextureView,
    camera: wgpu::TextureView,
    scene: wgpu::TextureView,
}

/// The display's mask array stays allocated between frames up to this size.
/// Only the texture counts: the masks it keeps are the ones the mask bitmap
/// cache holds for the same frame. 32 16-bit layers of a 2304 × 1536 preview
/// take 226 MB; above the budget every frame allocates and uploads the whole
/// array again (notes: WP6 of plans/local-adjustments-g29-g31.md).
const MASK_CACHE_BYTES: usize = 1024 * 1024 * 1024;

/// Texture format of a mask array holding a 16-bit layer (`maskVersion` 2).
/// Half floats need no optional device feature (R16Unorm does); they keep
/// 11 significant bits, so steps are at most 1/2048 near full coverage and
/// finer below. Byte layers in such an array are uploaded as v / 255.
const MASK_WIDE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R16Float;

/// A layer's coverage in `range` (texel indices) as half-float bits for
/// `MASK_WIDE_FORMAT`.
fn mask_halves(mask: &MaskBitmap, range: std::ops::Range<usize>) -> Vec<u16> {
    static FROM_BYTE: std::sync::OnceLock<Vec<u16>> = std::sync::OnceLock::new();
    static FROM_WIDE: std::sync::OnceLock<Vec<u16>> = std::sync::OnceLock::new();
    match mask.wide() {
        Some(wide) => {
            let table = FROM_WIDE.get_or_init(|| {
                (0..=u16::MAX)
                    .map(|v| f16::from_f32(v as f32 / 65535.0).to_bits())
                    .collect()
            });
            off_global_pool(|| wide[range].par_iter().map(|v| table[*v as usize]).collect())
        }
        None => {
            let table = FROM_BYTE.get_or_init(|| {
                (0..=u8::MAX)
                    .map(|v| f16::from_f32(v as f32 / 255.0).to_bits())
                    .collect()
            });
            mask.as_raw()[range]
                .iter()
                .map(|v| table[*v as usize])
                .collect()
        }
    }
}

fn create_mask_texture(
    device: &wgpu::Device,
    width: u32,
    height: u32,
    layers: u32,
    wide: bool,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Full Mask Texture Array"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: layers,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        // One unorm byte per texel, or a half float for 16-bit masks.
        format: if wide {
            MASK_WIDE_FORMAT
        } else {
            wgpu::TextureFormat::R8Unorm
        },
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    })
}

/// Queues `rows` rows of `mask` from `first_row` into array layer `layer`;
/// returns the bytes written.
fn write_mask_rows(
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    layer: usize,
    mask: &MaskBitmap,
    first_row: u32,
    rows: u32,
    wide: bool,
) -> usize {
    let width = mask.width();
    let start = first_row as usize * width as usize;
    let range = start..start + rows as usize * width as usize;
    let halves;
    let (data, texel_bytes) = if wide {
        halves = mask_halves(mask, range);
        (bytemuck::cast_slice::<u16, u8>(&halves), 2)
    } else {
        (&mask.as_raw()[range], 1)
    };
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d {
                x: 0,
                y: first_row,
                z: layer as u32,
            },
            aspect: wgpu::TextureAspect::All,
        },
        data,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width * texel_bytes),
            rows_per_image: Some(rows),
        },
        wgpu::Extent3d {
            width,
            height: rows,
            depth_or_array_layers: 1,
        },
    );
    data.len()
}

/// The mask layers of an export, uploaded one by one as they are generated
/// so that their CPU bitmaps can be released before the render: at 45 MP a
/// 16-bit layer holds 136 MB on the CPU (notes: many-layer-performance). The
/// texture is the one a readback render would build from the same bitmaps.
pub struct MaskUploader {
    texture: wgpu::Texture,
    width: u32,
    height: u32,
    wide: bool,
    count: usize,
    /// Layers uploaded so far, by index.
    uploaded: Vec<bool>,
    /// Bytes queued since the last flush.
    pending: usize,
    /// Whether a pushed layer was 16-bit: `wide` must say the same, or the
    /// array differs from the one a render builds from the bitmaps.
    any_wide: bool,
}

/// Mask uploads queued before they are submitted (a few 16-bit 45 MP layers).
const MASK_UPLOAD_FLUSH_BYTES: usize = 256 << 20;

/// Mask layers on the GPU for [`UploadedImage::with_masks`].
pub struct UploadedMasks {
    view: wgpu::TextureView,
    width: u32,
    height: u32,
    count: usize,
}

impl MaskUploader {
    /// `count` layers (at most `MAX_MASKS` are rendered); `wide` when any is
    /// 16-bit (`mask_generation::layer_mask_is_wide`).
    pub fn new(context: &GpuContext, width: u32, height: u32, count: usize, wide: bool) -> Self {
        let count = count.min(MAX_MASKS);
        Self {
            texture: create_mask_texture(&context.device, width, height, count.max(2) as u32, wide),
            width,
            height,
            wide,
            count,
            uploaded: vec![false; count],
            pending: 0,
            any_wide: false,
        }
    }

    /// Queues the mask of layer `index` (in any order). Queued uploads are
    /// submitted once they reach `MASK_UPLOAD_FLUSH_BYTES`, so their staging
    /// copies do not pile up.
    pub fn push_at(
        &mut self,
        context: &GpuContext,
        index: usize,
        mask: &MaskBitmap,
    ) -> Result<(), String> {
        if index >= self.count || self.uploaded[index] {
            return Err(format!("Mask layer {index} is not expected."));
        }
        if mask.dimensions() != (self.width, self.height) {
            return Err(format!(
                "Mask {index} dimensions ({}x{}) do not match render dimensions ({}x{}).",
                mask.width(),
                mask.height(),
                self.width,
                self.height
            ));
        }
        if mask.wide().is_some() && !self.wide {
            return Err("A 16-bit mask layer in an 8-bit mask array.".to_string());
        }
        self.any_wide |= mask.wide().is_some();
        // Callers push from several threads, each outside the render's scopes.
        gpu_scoped(&context.device, || {
            self.pending += write_mask_rows(
                &context.queue,
                &self.texture,
                index,
                mask,
                0,
                mask.height(),
                self.wide,
            );
            if self.pending >= MASK_UPLOAD_FLUSH_BYTES {
                self.flush(context)?;
            }
            Ok::<(), String>(())
        })??;
        self.uploaded[index] = true;
        Ok(())
    }

    /// Submits the queued layers and waits, so their staging copies are freed.
    pub fn flush(&mut self, context: &GpuContext) -> Result<(), String> {
        context.queue.submit(None);
        gpu_submit::wait_until_done(&context.device, &context.queue)?;
        self.pending = 0;
        Ok(())
    }

    pub fn finish(mut self, context: &GpuContext) -> Result<UploadedMasks, String> {
        let done = self.uploaded.iter().filter(|done| **done).count();
        if done != self.count {
            return Err(format!("{done} of {} mask layers uploaded.", self.count));
        }
        if self.any_wide != self.wide {
            return Err("No 16-bit mask layer in a 16-bit mask array.".to_string());
        }
        gpu_scoped(&context.device, || self.flush(context))??;
        Ok(UploadedMasks {
            view: self.texture.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D2Array),
                ..Default::default()
            }),
            width: self.width,
            height: self.height,
            count: self.count,
        })
    }
}

/// How a frame's mask texture relates to the previous display frame's.
#[derive(Clone, Debug, PartialEq, Eq)]
enum MaskTextureUpdate {
    /// Not retained, so the next frame cannot be compared with this one.
    Transient,
    /// The retained array was rebuilt; nothing is known about the previous frame.
    Rebuilt,
    /// The retained array was reused. Holds disjoint rectangles covering every
    /// changed mask pixel; empty when all layers are unchanged.
    Reused(Vec<Roi>),
}

/// Changed mask pixels are bounded per band of rows, so a long diagonal stroke
/// costs roughly its own area instead of its whole bounding box.
const DIRTY_BAND_ROWS: usize = 64;
/// Regions one dispatch can render; more are rendered as their bounding box.
const MAX_RENDER_REGIONS: usize = 255;
/// Width of the flat workgroup grid of a region dispatch (shader.wgsl reads
/// it from num_workgroups).
const RENDER_REGION_GROUPS_X: u32 = 256;

/// Chunk equality compiles to wide compares; only a differing chunk is
/// searched byte by byte.
const DIFFERENCE_CHUNK: usize = 32;

fn first_difference<T: PartialEq>(a: &[T], b: &[T]) -> Option<usize> {
    debug_assert_eq!(a.len(), b.len());
    let (index, (a, b)) = a
        .chunks(DIFFERENCE_CHUNK)
        .zip(b.chunks(DIFFERENCE_CHUNK))
        .enumerate()
        .find(|(_, (a, b))| a != b)?;
    let offset = a.iter().zip(b).position(|(a, b)| a != b)?;
    Some(index * DIFFERENCE_CHUNK + offset)
}

fn last_difference<T: PartialEq>(a: &[T], b: &[T]) -> Option<usize> {
    debug_assert_eq!(a.len(), b.len());
    let (index, (chunk_a, chunk_b)) = a
        .rchunks(DIFFERENCE_CHUNK)
        .zip(b.rchunks(DIFFERENCE_CHUNK))
        .enumerate()
        .find(|(_, (a, b))| a != b)?;
    let offset = chunk_a.iter().zip(chunk_b).rposition(|(a, b)| a != b)?;
    // rchunks align to the end, so only the first chunk may be shorter.
    Some(a.len().saturating_sub((index + 1) * DIFFERENCE_CHUNK) + offset)
}
/// The rows (top, bottom exclusive) in which two equally sized masks differ.
fn changed_rows(previous: &GrayImage, current: &GrayImage) -> Option<(u32, u32)> {
    debug_assert_eq!(previous.dimensions(), current.dimensions());
    let width = current.width() as usize;
    if width == 0 {
        return None;
    }
    let differs = |(old, new): (&[u8], &[u8])| old != new;
    let rows = || {
        previous
            .as_raw()
            .chunks_exact(width)
            .zip(current.as_raw().chunks_exact(width))
    };
    let top = rows().position(differs)?;
    let bottom = rows().rposition(differs)? + 1;
    Some((top as u32, bottom as u32))
}

// Profiling only: layers, rows and bytes `upload_mask_rows` queued on this
// thread, read by the `MaskUploadSpan` of the `prepare_mask_texture` call.
#[cfg(feature = "performance-profiling")]
thread_local! {
    static MASK_UPLOAD_COUNTS: std::cell::Cell<(usize, usize, usize)> =
        const { std::cell::Cell::new((0, 0, 0)) };
}

/// Profiling only: one `mask_upload` record per `prepare_mask_texture` call.
/// `queue.write_texture` copies into a staging buffer; the transfer itself
/// runs with the next submission, so `ms` is the CPU side of the upload
/// (dirty-row comparison and staging), not GPU transfer time.
#[cfg(feature = "performance-profiling")]
struct MaskUploadSpan {
    started: std::time::Instant,
    masks: usize,
}

#[cfg(feature = "performance-profiling")]
impl MaskUploadSpan {
    fn start(masks: usize) -> Self {
        MASK_UPLOAD_COUNTS.with(|counts| counts.set((0, 0, 0)));
        Self {
            started: std::time::Instant::now(),
            masks,
        }
    }
}

#[cfg(feature = "performance-profiling")]
impl Drop for MaskUploadSpan {
    fn drop(&mut self) {
        let (layers, rows, bytes) = MASK_UPLOAD_COUNTS.with(|counts| counts.get());
        crate::performance::record_stage(
            "mask_upload",
            self.started,
            serde_json::json!({
                "masks": self.masks,
                "layers_written": layers,
                "rows_written": rows,
                "bytes_written": bytes,
            }),
        );
    }
}

/// Widen `bands` (one entry per `DIRTY_BAND_ROWS` rows) by the pixels that
/// differ between two equally sized masks. Returns the changed row range.
fn add_changed_mask_bands(
    previous: &GrayImage,
    current: &GrayImage,
    bands: &mut [Option<Roi>],
) -> Option<(u32, u32)> {
    debug_assert_eq!(previous.dimensions(), current.dimensions());
    add_changed_bands(
        previous.as_raw(),
        current.as_raw(),
        current.width() as usize,
        bands,
    )
}

/// `add_changed_mask_bands` for two layers' masks: their 16-bit coverage
/// when both have it, every row when only one has.
fn add_changed_layer_bands(
    previous: &MaskBitmap,
    current: &MaskBitmap,
    bands: &mut [Option<Roi>],
) -> Option<(u32, u32)> {
    match (previous.wide(), current.wide()) {
        (None, None) => add_changed_mask_bands(previous, current, bands),
        (Some(old), Some(new)) => add_changed_bands(old, new, current.width() as usize, bands),
        _ => {
            let (width, height) = current.dimensions();
            let all = |y: u32| Roi {
                x: 0,
                y,
                width,
                height: 1,
            };
            for y in 0..height {
                let band = &mut bands[y as usize / DIRTY_BAND_ROWS];
                *band = Some(union_roi(*band, all(y)));
            }
            (height > 0).then_some((0, height))
        }
    }
}

fn add_changed_bands<T: PartialEq>(
    previous: &[T],
    current: &[T],
    width: usize,
    bands: &mut [Option<Roi>],
) -> Option<(u32, u32)> {
    if width == 0 {
        return None;
    }
    let mut rows_changed: Option<(u32, u32)> = None;
    let rows = previous
        .chunks_exact(width)
        .zip(current.chunks_exact(width));
    for (y, (old_row, new_row)) in rows.enumerate() {
        // Slice equality is a vectorized memcmp; only differing rows are searched.
        if old_row == new_row {
            continue;
        }
        let band = &mut bands[y / DIRTY_BAND_ROWS];
        let (left, right) = band.map_or((width, 0), |band| {
            (band.x as usize, (band.x + band.width) as usize)
        });
        // Only columns outside the band's current bounds can still widen them.
        let first = first_difference(&old_row[..left], &new_row[..left]).unwrap_or(left);
        let last = last_difference(&old_row[right..], &new_row[right..])
            .map_or(right, |offset| right + offset + 1);
        let row = Roi {
            x: first as u32,
            y: y as u32,
            width: (last - first) as u32,
            height: 1,
        };
        *band = Some(union_roi(*band, row));
        rows_changed =
            Some(rows_changed.map_or((y as u32, y as u32 + 1), |(top, _)| (top, y as u32 + 1)));
    }
    rows_changed
}

/// Merge consecutive bands while the combined rectangle stays close to the
/// bands' own area. Each remaining rectangle costs one small dispatch.
fn merge_dirty_bands(bands: &[Option<Roi>]) -> Vec<Roi> {
    let area = |rect: Roi| rect.width as u64 * rect.height as u64;
    let mut merged = Vec::new();
    let mut current: Option<(Roi, u64)> = None;
    for band in bands.iter().flatten() {
        current = Some(match current {
            None => (*band, area(*band)),
            Some((rect, covered)) => {
                let union = union_roi(Some(rect), *band);
                let covered = covered + area(*band);
                if area(union) * 4 <= covered * 5 {
                    (union, covered)
                } else {
                    merged.push(rect);
                    (*band, area(*band))
                }
            }
        });
    }
    merged.extend(current.map(|(rect, _)| rect));
    merged
}

fn union_roi(a: Option<Roi>, b: Roi) -> Roi {
    let Some(a) = a else {
        return b;
    };
    let x = a.x.min(b.x);
    let y = a.y.min(b.y);
    Roi {
        x,
        y,
        width: (a.x + a.width).max(b.x + b.width) - x,
        height: (a.y + a.height).max(b.y + b.height) - y,
    }
}

fn intersect_roi(a: Roi, b: Roi) -> Option<Roi> {
    let x = a.x.max(b.x);
    let y = a.y.max(b.y);
    let right = (a.x + a.width).min(b.x + b.width);
    let bottom = (a.y + a.height).min(b.y + b.height);
    (x < right && y < bottom).then(|| Roi {
        x,
        y,
        width: right - x,
        height: bottom - y,
    })
}

/// Everything except mask pixels that determines the last complete display
/// frame in the working texture. The shader reads each mask texel only for its
/// own output pixel, so a matching frame may re-render just the changed pixels.
struct DisplayRenderState {
    input: wgpu::TextureView,
    targets: std::sync::Weak<DisplayTargets>,
    dimensions: (u32, u32),
    bounds: Roi,
    /// On the heap, as in `PreparedAdjustments` (gap G74).
    adjustments: Box<AllAdjustments>,
    /// The global curve table (`PreparedAdjustments::curve_table`): curves
    /// that differ only after their 16th point have equal uniforms.
    curve_table: Option<Arc<Vec<[f32; 4]>>>,
    lut: Option<std::sync::Weak<Lut>>,
    /// Whether the LUT is read through its file's stage (`lutVersion`).
    lut_file_stage: bool,
    pipeline: wgpu::ComputePipeline,
    mask_layers: usize,
    /// A drag's approximations (G76/GRN3): a settled frame after a drag
    /// with the same values renders every pixel again.
    drag_effects: rawtonic_engine::image_processing::DragEffects,
}

impl DisplayRenderState {
    fn matches(&self, other: &Self) -> bool {
        self.input == other.input
            && self.targets.ptr_eq(&other.targets)
            && self.dimensions == other.dimensions
            && self.bounds == other.bounds
            && bytemuck::bytes_of(&*self.adjustments) == bytemuck::bytes_of(&*other.adjustments)
            && self.curve_table == other.curve_table
            && match (&self.lut, &other.lut) {
                (None, None) => true,
                (Some(a), Some(b)) => a.ptr_eq(b),
                _ => false,
            }
            && self.lut_file_stage == other.lut_file_stage
            && self.pipeline == other.pipeline
            && self.mask_layers == other.mask_layers
            && self.drag_effects == other.drag_effects
    }
}

/// Keep immutable source-dependent intermediates across slider frames, including
/// previews wider than one tile. Allocate only used effects and bound retention.
#[derive(Default)]
struct BlurCache {
    input: Option<wgpu::TextureView>,
    /// Clarity version 4's block field of `input` (`clarity_base`).
    clarity_field: Option<clarity_base::Field>,
    /// Tone version 25's side level gate of `input` (`edge_gate`).
    edge_gate: Option<edge_gate::Field>,
    /// Tone version 27's level fields of `input` for raised Shadows
    /// (`clarity_base::SHADOWS_LEVEL_SHAPE`).
    shadows_field: Option<clarity_base::Field>,
    /// Structure version 4's medium-scale level fields of `input`
    /// (`clarity_base::TEXTURE_LEVEL_SHAPE`).
    texture_field: Option<clarity_base::Field>,
    /// Lowered Clarity's fields of `input` (`clarity_lower`).
    clarity_lower_field: Option<clarity_lower::Field>,
    /// The GPU bytes of the fields the last frame read (`render_window`):
    /// what `tile_budget` is measured against. A field the recipe does not
    /// read stays in the cache — dropping it would rebuild it for the next
    /// frame that reads it, a before/after comparison on a 100 MP photo
    /// (TEXMEM1, review r2) — and takes no room from the tiles (review r1:
    /// a Texture reset left its 471 MiB field and every following frame
    /// rebuilt its blur tiles).
    field_bytes: usize,
    tiles: std::collections::VecDeque<BlurTile>,
    bytes: usize,
    /// The pixels of `input`.
    pixels: u64,
    /// What `input` is a source of.
    role: CacheRole,
    /// Counts the renders, to tell the tiles of the current one.
    render: u64,
    /// The cache of the input before, where both fit (`turn_to`).
    other: Option<Box<BlurCache>>,
}

/// What a blur cache's input shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum CacheRole {
    /// A whole preview, or a region where none is kept (`regions_kept`).
    #[default]
    Whole,
    /// A drag's frame over a region.
    Drag,
    /// A settled region with its pan margin.
    Settled,
}

/// The memory the caches of a preview and its drag frames share.
#[derive(Clone, Copy)]
struct BlurRoom {
    bytes: usize,
    role: CacheRole,
}

/// With the luminance noise reduction's three blur levels and the detail
/// stage, a 2304 x 1728 preview (two tiles) needs 177 MB and a four-tile
/// 2200 x 2100 frame 231 MB (192 MB before 2026-10-07). The budget of
/// previews up to `BLUR_CACHE_LONG_EDGE`, of regions, and of every frame
/// where the memory is not known; `blur_cache_budget` raises it.
const BLUR_CACHE_BYTES: usize = 256 * 1024 * 1024;

/// The long edge `BLUR_CACHE_BYTES` is meant for (the app's default preview)
/// and the one the budget stops growing at (its largest preview setting).
const BLUR_CACHE_LONG_EDGE: usize = 1920;
const BLUR_CACHE_MAX_LONG_EDGE: usize = 3840;

/// A machine with 8 GB has no room to spare (BUG46: an 8 GB M1 runs into
/// memory pressure) and keeps `BLUR_CACHE_BYTES`; of what a machine has
/// beyond that, the blur cache may take a 24th: 597 MiB in all with 16 GB,
/// 938 MiB with 24 GB.
const BLUR_CACHE_NO_SPARE_MEMORY: u64 = 8 << 30;
const BLUR_CACHE_SPARE_SHARE: u64 = 24;

/// The blur cache's budget for a whole `width` x `height` preview on a GPU
/// that shares `shared_memory` bytes with the system (0: unknown). It grows
/// with the preview's area: a recipe whose fields and tiles do not fit
/// rebuilds them in every frame of a drag (BLURCACHE1: 31-38 ms instead of
/// 17-18 ms at 2560 px on an M5 Pro).
fn blur_cache_budget(width: u32, height: u32, shared_memory: u64) -> usize {
    let long = (width.max(height) as usize).clamp(BLUR_CACHE_LONG_EDGE, BLUR_CACHE_MAX_LONG_EDGE);
    let wanted = BLUR_CACHE_BYTES * long * long / (BLUR_CACHE_LONG_EDGE * BLUR_CACHE_LONG_EDGE);
    let spare = shared_memory.saturating_sub(BLUR_CACHE_NO_SPARE_MEMORY) / BLUR_CACHE_SPARE_SHARE;
    let bound = BLUR_CACHE_BYTES.saturating_add(usize::try_from(spare).unwrap_or(usize::MAX));
    wanted.min(bound)
}

/// Whether a cache of `bytes` for `before` pixels and the one the same recipe
/// needs for `now` pixels stay within `room` together.
fn fit_together(bytes: usize, before: u64, now: u64, room: usize) -> bool {
    let needed = bytes as f64 * (1.0 + now as f64 / before.max(1) as f64);
    needed <= room as f64
}

/// The most the blur caches of a whole preview and its reduced drag frames
/// may take together: what `blur_cache_budget` allows the largest preview.
/// With 8 GB or a memory not known they take turns as before.
fn blur_cache_room(shared_memory: u64) -> usize {
    let edge = BLUR_CACHE_MAX_LONG_EDGE as u32;
    blur_cache_budget(edge, edge, shared_memory)
}

/// The system memory the GPU works in, in bytes; 0 where it is not known or
/// the GPU has its own (a discrete GPU, whose size wgpu does not report).
/// Processors made afterwards bound their blur cache by it.
static SHARED_MEMORY: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub fn set_shared_memory(bytes: u64) {
    SHARED_MEMORY.store(bytes, std::sync::atomic::Ordering::Release);
}

/// Whether a settled region keeps what it is drawn from between edits: the
/// GPU works in the system's memory and has some to spare.
pub fn regions_kept() -> bool {
    region_room(SHARED_MEMORY.load(std::sync::atomic::Ordering::Acquire)).is_some()
}

/// Whether a settled region may be drawn as its visible part and pieces of
/// its pan margin. Not a recipe of the first render version: its blurs stop
/// at a tile's edges, so each part would end them elsewhere (a seam).
pub fn region_drawn_in_parts(adjustments: &crate::image_processing::PreparedAdjustments) -> bool {
    regions_kept() && adjustments.whole_blur_radius
}

/// The most a settled region's source, fields and tiles and its drag's may
/// take together; `None` with 8 GB, a discrete GPU or a memory not known.
fn region_room(shared_memory: u64) -> Option<usize> {
    Some(blur_cache_room(shared_memory)).filter(|&room| room > BLUR_CACHE_BYTES)
}

impl BlurCache {
    /// Makes this the cache of `input` (`pixels` large). A drag in a large
    /// window renders a smaller copy of the preview (drag_size.rs in the
    /// app): the cache of the preview stays beside it, and its own beside
    /// the preview's, or the frame after each press and release would build
    /// all of it again (up to four frames' time, SLIDEFAST2). Only while both
    /// stay within `room` together.
    fn turn_to(&mut self, input: &wgpu::TextureView, pixels: u64, room: BlurRoom) {
        if self.input.as_ref() == Some(input) {
            return;
        }
        let mut before = std::mem::take(self);
        let render = before.render;
        let mut other = before.other.take();
        if room.role != CacheRole::Whole || before.role != CacheRole::Whole {
            let found = other
                .as_ref()
                .is_some_and(|kept| kept.input.as_ref() == Some(input));
            let partner = match room.role {
                CacheRole::Whole => None,
                CacheRole::Drag => [Some(Box::new(before)), other.take_if(|_| !found)]
                    .into_iter()
                    .flatten()
                    .find(|cache| cache.role == CacheRole::Settled),
                CacheRole::Settled => {
                    Some(Box::new(before)).filter(|cache| found && cache.role == CacheRole::Drag)
                }
            };
            if found {
                *self = *other.expect("found above");
            }
            self.input = Some(input.clone());
            self.pixels = pixels;
            self.role = room.role;
            self.render = render;
            self.other = partner;
            return;
        }
        if let Some(kept) = other.filter(|kept| kept.input.as_ref() == Some(input)) {
            *self = *kept;
        }
        self.input = Some(input.clone());
        self.pixels = pixels;
        if before.input.is_some() && fit_together(before.size(), before.pixels, pixels, room.bytes)
        {
            self.other = Some(Box::new(before));
        }
    }

    /// All it holds, with the fields the last frame did not read.
    fn size(&self) -> usize {
        let block =
            |field: &Option<clarity_base::Field>| field.as_ref().map_or(0, |field| field.bytes());
        block(&self.clarity_field)
            + block(&self.shadows_field)
            + block(&self.texture_field)
            + self.edge_gate.as_ref().map_or(0, |field| field.bytes())
            + self
                .clarity_lower_field
                .as_ref()
                .map_or(0, |field| field.bytes())
            + self.bytes
    }

    /// All it holds with its input (Rgba16Float).
    fn with_input(&self) -> usize {
        self.size() + self.pixels as usize * 8
    }

    /// What the tiles of a region may take of `room` beside the fields and
    /// the source. A drag's frame leaves the settled region all it keeps; a
    /// piece of the pan margin (`piece`: its own textures, freed with it)
    /// leaves the drag's set too, so that a drag beginning meanwhile finds it.
    fn region_tile_budget(&self, room: usize, piece: Option<usize>) -> usize {
        let other = match self.role {
            CacheRole::Settled if piece.is_none() => 0,
            _ => self.other.as_ref().map_or(0, |other| other.with_input()),
        };
        room.saturating_sub(self.with_input() - self.bytes)
            .saturating_sub(other + piece.unwrap_or(0))
    }

    /// Frees kept tiles until they fit `budget`, the smallest that do first;
    /// never one the current render has used.
    fn free_tiles(&mut self, budget: usize) {
        while self.bytes > budget {
            let over = self.bytes - budget;
            let free = |tile: &&(usize, usize)| tile.1 >= over;
            let sizes: Vec<(usize, usize)> = self
                .tiles
                .iter()
                .enumerate()
                .filter(|(_, tile)| tile.render != self.render)
                .map(|(index, tile)| (index, tile.bytes))
                .collect();
            let Some(&(index, bytes)) = sizes
                .iter()
                .filter(free)
                .min_by_key(|tile| tile.1)
                .or_else(|| sizes.iter().max_by_key(|tile| tile.1))
            else {
                return;
            };
            self.tiles.remove(index);
            self.bytes -= bytes;
        }
    }

    /// Lets the other input's cache go once both take more than `room`: this
    /// one grows with the effects of the frames drawn since `turn_to`.
    fn keep_within(&mut self, room: usize) {
        let both = |other: &BlurCache| match self.role {
            CacheRole::Whole => self.size() + other.size() > room,
            // The settled region goes before its drag's.
            CacheRole::Drag => false,
            CacheRole::Settled => self.with_input() + other.with_input() > room,
        };
        if self.other.as_ref().is_some_and(|other| both(other)) {
            self.other = None;
        }
    }

    /// What the tiles may take of `budget` (`blur_cache_budget`) beside the
    /// fields the frame read. A field is made once per input and read by every
    /// tile, so it takes its room in the budget and the tiles only get what is
    /// left: before, a level field was memory the budget never saw, and a tile
    /// was kept beside it as if it were not there (TEXMEM1: Structure version
    /// 4's field of a 2304 x 1728 preview reached 471 MiB, more than the whole
    /// budget, beside up to 177 MB of tiles). A field larger than the whole
    /// budget leaves none: it is the frame's working set, a tile can be
    /// rebuilt.
    fn tile_budget(&self, budget: usize) -> usize {
        budget.saturating_sub(self.field_bytes)
    }
}

/// The part of a tile's input along one axis. Both the allocation and
/// the detail budget must clip to the same edges, including a region
/// beginning just before a tile boundary.
fn tile_span(start: u32, end: u32, extent: u32, overlap: u32) -> (u32, u32) {
    (start.saturating_sub(overlap), (end + overlap).min(extent))
}

/// Every tile must fit at once, including overlapping Rgba16Float blurs
/// and Rgba32Float detail. Otherwise each frame evicts the next one's tiles.
fn display_cache_bytes(
    width: u32,
    height: u32,
    tile: u32,
    overlap: u32,
    blurs: usize,
    region: Option<Roi>,
) -> usize {
    let bounds = region.unwrap_or(Roi {
        x: 0,
        y: 0,
        width,
        height,
    });
    let span = |first: u32, length: u32, extent: u32| {
        let last = first + length;
        (first / tile..last.div_ceil(tile))
            .map(|index| {
                let (start, end) = tile_span(
                    (index * tile).max(first),
                    ((index + 1) * tile).min(last),
                    extent,
                    overlap,
                );
                (end - start) as usize
            })
            .sum::<usize>()
    };
    span(bounds.x, bounds.width, width) * span(bounds.y, bounds.height, height) * (blurs * 8 + 16)
}

struct BlurTile {
    /// Photo size, the input region, whether the blurs read their whole
    /// radius at its edges (`PreparedAdjustments::whole_blur_radius`), how
    /// far beyond the tile the large blur is read (`clarity_reach`),
    /// whether the blurs carry the mean log luminance (Clarity version 2)
    /// and whether the input is sRGB-encoded (that luminance linearises it).
    geometry: [u32; 10],
    /// The detail pass writes just this rectangle. At a photo edge,
    /// different regions can have the same clipped input.
    output: Roi,
    views: [Option<wgpu::TextureView>; 5],
    /// What the large blur (`views[3]`) holds.
    large: LargeBlur,
    /// The detail stage of this tile and the settings it was computed with.
    detail: Option<(DetailKey, wgpu::TextureView)>,
    bytes: usize,
    /// The render that used it last (`BlurCache::render`).
    render: u64,
}

/// Without a field, distinguish grid colour from the full blur used by
/// legacy Clarity, even if the photo and tile are the same. With a field
/// in alpha, the photo dimensions already determine the colour grid step.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum LargeBlur {
    #[default]
    Full,
    ColourGrid,
    Field,
    FieldAndColour,
    LevelField,
    LevelFieldAndColour,
}

/// Everything the cached detail stage depends on besides the input and the
/// tile: the global noise-reduction and sharpening settings, the preview
/// scale of the sharpening radius, the chromatic aberration correction and
/// the photo's base tone curve.
#[derive(Clone, Copy, PartialEq, Eq)]
struct DetailKey([u32; 104]);

impl DetailKey {
    fn of(global: &crate::image_processing::GlobalAdjustments) -> Self {
        let mut key = [0u32; 104];
        // The mask view's cache holds the Masking factor, not colours.
        key[101] = u32::from(global.show_clipping == SHARPEN_VIEW_MASK);
        // Masking of sharpening response 7 reads the photo's base tone curve
        // (shader.wgsl `sharpen_v7_tone_weight`): its baseline exposure and
        // the profile's curve.
        key[36] = global.baseline_exposure.to_bits();
        // Not the anchors' curve segments (`set_anchor_v23_segments`): the
        // detail stage does not read them, and a Highlights drag across 0
        // would otherwise rebuild the cached detail.
        let anchors = ANCHOR_V23_SEGMENTS..ANCHOR_V23_SEGMENTS + ANCHOR_V23_DISPLAY.len();
        for (index, (slot, value)) in key[37..101]
            .iter_mut()
            .zip(global.profile_curve.iter().flatten())
            .enumerate()
        {
            if !anchors.contains(&index) {
                *slot = value.to_bits();
            }
        }
        key[..36].copy_from_slice(&[
            global.luma_noise_reduction.to_bits(),
            global.color_noise_reduction.to_bits(),
            global.sharpness.to_bits(),
            global.sharpness_threshold.to_bits(),
            global.detail_scale.to_bits(),
            global.sharpen_radius_offset.to_bits(),
            global.sharpen_detail_offset.to_bits(),
            global.sharpen_masking.to_bits(),
            global.chromatic_aberration_red_cyan.to_bits(),
            global.chromatic_aberration_blue_yellow.to_bits(),
            global.is_raw_image,
            global.noise_level.to_bits(),
            global.sharpen_falloff[0].to_bits(),
            global.sharpen_falloff[1].to_bits(),
            global.sharpen_falloff[2].to_bits(),
            // The sharpening response (`sharpenVersion`).
            global.sharpen_falloff[3].to_bits(),
            global.moire[0].to_bits(),
            global.moire[1].to_bits(),
            global.noise_detail[0].to_bits(),
            global.noise_detail[1].to_bits(),
            global.noise_detail[2].to_bits(),
            global.noise_detail[3].to_bits(),
            global.output_space[0],
            global.color_noise[0].to_bits(),
            global.color_noise[1].to_bits(),
            global.color_noise[2].to_bits(),
            global.color_noise[3].to_bits(),
            // The luminance noise profile changes the detail stage too (a
            // version switch at Color 0 leaves color_noise zeroed).
            global.luma_noise_profile[0][0].to_bits(),
            global.luma_noise_profile[0][1].to_bits(),
            global.luma_noise_profile[0][2].to_bits(),
            global.luma_noise_profile[0][3].to_bits(),
            global.luma_noise_profile[1][0].to_bits(),
            global.luma_noise_profile[1][1].to_bits(),
            global.luma_noise_profile[1][2].to_bits(),
            global.luma_noise_profile[1][3].to_bits(),
            // The isolated-speck step (`lumaNoiseVersion`).
            global.luma_speck.to_bits(),
        ]);
        // The luminance noise reduction's own noise level
        // (`lumaNoiseVersion` 3).
        key[102] = global.luma_nr_noise.to_bits();
        // How manual CA samples the centre (`manualCaVersion`).
        key[103] = global.ca_subpixel;
        Self(key)
    }

    /// Whether there is a detail stage to cache at all.
    fn active(global: &crate::image_processing::GlobalAdjustments) -> bool {
        global.sharpness != 0.0
            || global.luma_noise_reduction != 0.0
            || global.color_noise_reduction != 0.0
            || global.sharpen_falloff[2] != 0.0
            || global.moire[0] != 0.0
    }
}

/// Raised Shadows on the photo or any layer need the same blur fields
/// and shader features, irrespective of the saved slider units.
fn raises_shadows(adjustments: &AllAdjustments) -> bool {
    adjustments.global.shadows > 0.0
        || adjustments
            .mask_adjustments
            .iter()
            .take(adjustments.mask_count as usize)
            .any(|m| m.shadows > 0.0)
}

/// Whether the photo or any layer lowers Whites.
fn lowers_whites(adjustments: &AllAdjustments) -> bool {
    adjustments.global.whites < 0.0
        || adjustments
            .mask_adjustments
            .iter()
            .take(adjustments.mask_count as usize)
            .any(|m| m.whites < 0.0)
}

/// Whether the recipe lowers Highlights with tone version 14's response, on
/// the photo or a layer (`HIGHLIGHTS_V14`). Only the Camera Raw look's
/// response changes (shader `base_look_is_camera_raw`); under the other
/// looks the recipe keeps the version-13 pipeline, which a compiled but idle
/// version-14 path did not match on Vulkan.
fn highlights_v14(adjustments: &AllAdjustments) -> bool {
    adjustments.global.tonemapper_mode == 3
        && (adjustments.global.highlights < 0.0
            || adjustments
                .mask_adjustments
                .iter()
                .take(adjustments.mask_count as usize)
                .any(|m| m.highlights < 0.0))
}

/// Whether the recipe moves a colour mixer slider, on the photo or a layer,
/// with mixer response 2 or 3 (`HSL_V2`).
fn hsl_v2(adjustments: &AllAdjustments) -> bool {
    let moved = |hsl: &[rawtonic_engine::image_processing::HslColor; 8]| {
        hsl.iter()
            .any(|c| c.hue != 0.0 || c.saturation != 0.0 || c.luminance != 0.0)
    };
    adjustments.global.hsl[0].response > 0.5
        && (moved(&adjustments.global.hsl)
            || adjustments
                .mask_adjustments
                .iter()
                .take(adjustments.mask_count as usize)
                .any(|m| moved(&m.hsl)))
}

/// Whether the recipe sets Vibrance with vibrance version 2's response, on
/// the photo or a layer (`VIBRANCE_V2`).
fn vibrance_v2(adjustments: &AllAdjustments) -> bool {
    VibranceVersion::from_uniform(adjustments.global.vibrance_version).oklab()
        && (adjustments.global.vibrance != 0.0
            || adjustments
                .mask_adjustments
                .iter()
                .take(adjustments.mask_count as usize)
                .any(|m| m.vibrance != 0.0))
}

/// The Vibrance code the recipe needs, as the index of
/// `GpuProcessor::range2_pipelines`' Vibrance dimension: 0 (none), 1
/// (version 2, `VIBRANCE_V2`) or 2 (version 3, `VIBRANCE_V3` too).
fn vibrance_level(adjustments: &AllAdjustments) -> usize {
    if !vibrance_v2(adjustments) {
        return 0;
    }
    1 + usize::from(
        VibranceVersion::from_uniform(adjustments.global.vibrance_version).gamut_limited(),
    )
}

/// Whether the recipe lowers Blacks with tone version 16's response, on the
/// photo or a layer (`BLACKS_V16`).
fn blacks_v16(adjustments: &AllAdjustments) -> bool {
    adjustments.global.blacks < 0.0
            // A phone DNG's lowered Blacks default (tone version 29).
            || adjustments.global.phone_defaults != 0
            || adjustments
                .mask_adjustments
                .iter()
                .take(adjustments.mask_count as usize)
                .any(|m| m.blacks < 0.0)
}

/// Whether the recipe lowers Whites with tone version 22's offset cap, on
/// the photo or a layer (`WHITES_V22`). Only the Camera Raw look's response
/// changes (shader `base_look_is_camera_raw`); under the other looks the
/// cap would compile but never run.
fn whites_v22(adjustments: &AllAdjustments) -> bool {
    adjustments.global.tonemapper_mode == 3 && lowers_whites(adjustments)
}

/// Whether the recipe raises Shadows or lowers Highlights with tone version
/// 23's pixel anchor, on the photo or a layer (`ANCHOR_V23`). Both act only
/// under the Camera Raw look (shader `base_look_is_camera_raw`).
fn anchor_v23(adjustments: &AllAdjustments) -> bool {
    adjustments.global.tonemapper_mode == 3
        && (raises_shadows(adjustments) || highlights_v14(adjustments))
}

/// Whether the recipe lowers Highlights with tone version 24's fall-back
/// to the per-pixel response beside strong edges, on the photo or a layer
/// (`HIGHLIGHTS_V24`). Only under the Camera Raw look, as version 14.
fn highlights_v24(adjustments: &AllAdjustments) -> bool {
    highlights_v14(adjustments)
}

/// Whether the recipe raises Shadows with tone version 26's smaller lift
/// after lowered Exposure, on the photo or a layer (`SHADOWS_EXPOSURE_V26`):
/// only under the Camera Raw look (shader `base_look_is_camera_raw`), with
/// tone version 20's raised Shadows, where the photo or a layer lowers
/// Exposure (the shader acts where their sum is below 0).
fn shadows_exposure_v26(adjustments: &AllAdjustments) -> bool {
    let masks = || {
        adjustments
            .mask_adjustments
            .iter()
            .take(adjustments.mask_count as usize)
    };
    adjustments.global.tonemapper_mode == 3
        && raises_shadows(adjustments)
        && (adjustments.global.exposure < 0.0 || masks().any(|m| m.exposure < 0.0))
}

/// Whether a built-in look comes before colour grading and vignetting
/// (black and white from `lutVersion` 3, colour from 4; the engine sets
/// `lut_is_scene_referred` 2 for it, `lut_scene_uniform`), shader
/// `SCENE_LOOK_FIRST`.
fn scene_look_first(adjustments: &AllAdjustments) -> bool {
    adjustments.global.has_lut == 1 && adjustments.global.lut_is_scene_referred == 2
}

/// Whether the manual chromatic aberration sliders move red or blue and
/// sample between pixels (`manualCaVersion` 2; `ca_subpixel`), shader
/// `CA_SUBPIXEL`.
fn ca_subpixel(adjustments: &AllAdjustments) -> bool {
    let global = &adjustments.global;
    global.ca_subpixel != 0
        && (global.chromatic_aberration_red_cyan.abs() > 0.000001
            || global.chromatic_aberration_blue_yellow.abs() > 0.000001)
}

/// Whether the recipe raises Blacks or lowers Whites with tone version 25's
/// side level beside strong edges, on the photo or a layer
/// (`EDGE_LEVEL_V25`). Both read it only under the Camera Raw look (shader
/// `base_look_is_camera_raw`).
fn edge_level_v25(adjustments: &AllAdjustments) -> bool {
    adjustments.global.tonemapper_mode == 3
        && (adjustments.global.blacks > 0.0
            || adjustments.global.whites < 0.0
            || adjustments
                .mask_adjustments
                .iter()
                .take(adjustments.mask_count as usize)
                .any(|m| m.blacks > 0.0 || m.whites < 0.0))
}

/// Whether the photo renders with the base colour table of render version
/// 22 (`BASE_COLOUR`): a RAW in the neutral look (shader
/// `base_colour_active`; engine base_colour.rs).
fn base_colour(adjustments: &AllAdjustments) -> bool {
    let flags = adjustments.global.profile_curve[15];
    adjustments.global.is_raw_image == 1
        && adjustments.global.tonemapper_mode >= 2
        && flags[1] > 0.5
        && (flags[3] - 2.0).abs() < 0.5
}

/// Whether the photo's colour noise reduction (photo or a layer) runs with
/// version 12's exact luminance base (`COLOR_NR_V12`): the multi-scale
/// filter's selector (version − 1, `ColorNoiseVersion::uniform`) is 11 or
/// more.
fn color_nr_v12(adjustments: &AllAdjustments) -> bool {
    let g = &adjustments.global;
    g.color_noise[0] > 10.5
        && (g.color_noise_reduction != 0.0
            || adjustments
                .mask_adjustments
                .iter()
                .take(adjustments.mask_count as usize)
                .any(|m| m.color_noise_reduction != 0.0))
}

/// Whether the photo renders with the path to white of render version 25
/// (`PATH_TO_WHITE`): the base colour's photos with its flag (shader
/// `path_to_white_active`; engine path_to_white.rs).
fn path_to_white(adjustments: &AllAdjustments) -> bool {
    base_colour(adjustments) && adjustments.global.profile_curve[15][1] > 1.5
}

/// Display levels (EV) of tone version 23's anchors, by slot (shader.wgsl
/// `anchor_v23_level`): SH_V23_FROM, SH_V23_FROM − SH_V23_WIDTH, SH_V20_TO,
/// HL_V23_FROM, white.
const ANCHOR_V23_DISPLAY: [f32; 5] = [-4.5, -6.5, -0.5, -2.5, 0.0];
/// Profile curve value of slot 0's segment (shader `ANCHOR_V23_SEGMENTS`),
/// after the curve's 49 values.
const ANCHOR_V23_SEGMENTS: usize = 49;

/// For a file's own tone curve (`profile_curve[15].w` 1, 3 or 4), the
/// curve segment each anchor of tone version 23 lies on, as
/// `cr_curve_level`'s table scan finds it: the shader then reads it instead
/// of scanning the 48 segments for every pixel (notes:
/// benchmark-results/hsb2-2026-11-25/REPORT.md). Other recipes keep their
/// uniforms.
fn set_anchor_v23_segments(adjustments: &mut AllAdjustments) {
    let flag = adjustments.global.profile_curve[15][3];
    let own_curve = (flag > 0.5 && flag < 1.5) || (flag > 2.5 && flag < 4.5);
    if !own_curve || !anchor_v23(adjustments) {
        return;
    }
    let curve = adjustments.global.profile_curve;
    let value = |k: usize| curve[k / 4][k % 4];
    for (slot, display) in ANCHOR_V23_DISPLAY.iter().enumerate() {
        let segment = (1..=48)
            .rev()
            .find(|&k| value(k) <= *display)
            .unwrap_or(0)
            .min(47);
        let k = ANCHOR_V23_SEGMENTS + slot;
        adjustments.global.profile_curve[k / 4][k % 4] = segment as f32;
    }
}

/// Whether the recipe uses Clarity version 3 or Structure version 3, on the
/// photo or a layer (`PRESENCE_V3`). Structure version 4 uses its own bit
/// (`STRUCTURE_V4_FEATURE`).
fn presence_v3(adjustments: &AllAdjustments) -> bool {
    let g = &adjustments.global;
    let masks = || {
        adjustments
            .mask_adjustments
            .iter()
            .take(adjustments.mask_count as usize)
    };
    let structure_ver = StructureVersion::from_uniform(g.structure_version);
    (ClarityVersion::from_uniform(g.clarity_version).get() >= 3
        && (g.clarity != 0.0 || masks().any(|m| m.clarity != 0.0)))
        || (structure_ver.edge_aware()
            && !structure_ver.multi_scale()
            && (g.structure != 0.0 || masks().any(|m| m.structure != 0.0)))
}

/// Whether the recipe uses Structure version 4, on the photo or a layer
/// (`STRUCTURE_V4`).
fn structure_v4(adjustments: &AllAdjustments) -> bool {
    let g = &adjustments.global;
    let masks = || {
        adjustments
            .mask_adjustments
            .iter()
            .take(adjustments.mask_count as usize)
    };
    StructureVersion::from_uniform(g.structure_version).multi_scale()
        && (g.structure != 0.0 || masks().any(|m| m.structure != 0.0))
}

/// Whether the recipe lowers Clarity of clarity version 5, on the photo or a
/// layer (`CLARITY_LOWER`).
fn clarity_lower(adjustments: &AllAdjustments) -> bool {
    let g = &adjustments.global;
    ClarityVersion::from_uniform(g.clarity_version).level_field()
        && (g.clarity < 0.0
            || adjustments
                .mask_adjustments
                .iter()
                .take(adjustments.mask_count as usize)
                .any(|m| m.clarity < 0.0))
}

/// Whether the recipe raises Whites or lowers Blacks under the Camera Raw
/// look with tone version 29's model, on the photo or a layer
/// (`WHITES_BLACKS_V29`).
fn whites_blacks_v29(adjustments: &AllAdjustments) -> bool {
    adjustments.whites_blacks_v29()
}

/// Whether the recipe lowers Highlights or raises Shadows under the Camera
/// Raw look with tone version 30's correction, on the photo or a layer
/// (`HLSH_V30`).
fn hlsh_v30(adjustments: &AllAdjustments) -> bool {
    adjustments.highlights_shadows_v30()
}

/// Whether the recipe lowers Dehaze with dehaze version 2's response, on the
/// photo or a layer (`DEHAZE_V2`).
fn dehaze_v2(adjustments: &AllAdjustments) -> bool {
    let version = DehazeVersion::from_uniform(adjustments.global.dehaze_version);
    version.veil()
        && !version.airlight()
        && (adjustments.global.dehaze < 0.0
            || adjustments
                .mask_adjustments
                .iter()
                .take(adjustments.mask_count as usize)
                .any(|m| m.dehaze < 0.0))
}

/// Whether the recipe uses Dehaze with dehaze version 3's response, on the
/// photo or a layer (`DEHAZE_V3`).
fn dehaze_v3(adjustments: &AllAdjustments) -> bool {
    DehazeVersion::from_uniform(adjustments.global.dehaze_version).airlight()
        && (adjustments.global.dehaze != 0.0
            || adjustments
                .mask_adjustments
                .iter()
                .take(adjustments.mask_count as usize)
                .any(|m| m.dehaze != 0.0))
}

/// The tone code a feature pipeline compiles, one bit each: lowered Whites
/// of version 12 (1), raised Shadows of version 13 (2), lowered Highlights
/// of version 14 (4), lowered Blacks of version 16 (8), raised Shadows'
/// level of version 19 (16), raised Shadows' bounds of version 20 (32),
/// lowered Whites' offset cap of version 22 (64), raised Shadows' and
/// lowered Highlights' pixel anchor of version 23 (128), the base colour
/// table of render version 22 (256: part of the base look's tone stage),
/// lowered Highlights' edge fall-back of version 24 (512), colour noise
/// version 12's exact luminance base (1024: kept here so the general path
/// of such recipes takes a feature pipeline with it, as the base colour
/// does), the path to white of render version 25 (2048: the base
/// look's tone curve), raised Blacks' and lowered Whites' side level of
/// tone version 25 (4096), raised Shadows' smaller lift after lowered
/// Exposure of tone version 26 (8192), a built-in look before colour
/// grading of LUT version 3 or 4 (16384: kept here so the general path of
/// such recipes takes a feature pipeline with it), manual chromatic
/// aberration sampled between pixels (32768, likewise), raised Shadows'
/// region level of tone version 27 (65536) and raised Shadows' deep lift
/// and median-key gain of tone version 28 (131072).
fn tone_level(adjustments: &AllAdjustments) -> usize {
    let shadows = usize::from(raises_shadows(adjustments));
    usize::from(lowers_whites(adjustments))
        | (shadows << 1)
        | (usize::from(highlights_v14(adjustments)) << 2)
        | (usize::from(blacks_v16(adjustments)) << 3)
        | (shadows << 4)
        | (shadows << 5)
        | (usize::from(whites_v22(adjustments)) << 6)
        | (usize::from(anchor_v23(adjustments)) << 7)
        | (usize::from(base_colour(adjustments)) << 8)
        | (usize::from(highlights_v24(adjustments)) << 9)
        | (usize::from(color_nr_v12(adjustments)) << 10)
        | (usize::from(path_to_white(adjustments)) << 11)
        | (usize::from(edge_level_v25(adjustments)) << 12)
        | (usize::from(shadows_exposure_v26(adjustments)) << 13)
        | (usize::from(scene_look_first(adjustments)) << 14)
        | (usize::from(ca_subpixel(adjustments)) << 15)
        | (shadows << 16)
        | (shadows << 17)
}

/// `tone_level`'s values (`Range2Pipelines`, `MIXER_FEATURE_SLOTS`).
const TONE_LEVELS: usize = 262144;

/// How far beyond a pixel Clarity version 2 reads the large blur (the outer
/// ring of shader.wgsl `clarity_base`: twice the spacing of 10 × short side /
/// 1080 pixels, at most 60), 0 when the recipe uses no version 2 Clarity.
/// The large blur's vertical pass then blurs its whole radius and that many
/// rows more at tile edges (on every render version), so the rows it reads
/// beyond a tile are exact and tiles join.
fn clarity_reach(adjustments: &AllAdjustments, scale: f32) -> u32 {
    let g = &adjustments.global;
    let used = g.clarity != 0.0
        || adjustments
            .mask_adjustments
            .iter()
            .take(adjustments.mask_count as usize)
            .any(|m| m.clarity != 0.0);
    let version = ClarityVersion::from_uniform(g.clarity_version);
    if !version.edge_aware() || !used {
        return 0;
    }
    // Version 3's rings are twice as far out (shader `clarity3_base`).
    let side = if version.get() >= 3 { 20.0 } else { 10.0 };
    2 * (side * scale).clamp(1.0, 60.0).round() as u32
}

/// How far beyond a pixel the small blur is read: Clarity version 3's
/// small-blur ring (shader `clarity3_base`: 16 × short side / 1080 pixels,
/// at most 60) and Structure version 3's ring (`structure3_base`: 6 × short
/// side / 1080, at most 60), 0 when neither is used.
fn small_blur_reach(adjustments: &AllAdjustments, scale: f32) -> u32 {
    let g = &adjustments.global;
    let masks = || {
        adjustments
            .mask_adjustments
            .iter()
            .take(adjustments.mask_count as usize)
    };
    let clarity = ClarityVersion::from_uniform(g.clarity_version).get() >= 3
        && (g.clarity != 0.0 || masks().any(|m| m.clarity != 0.0));
    let structure_ver = StructureVersion::from_uniform(g.structure_version);
    let structure = structure_ver.edge_aware()
        && !structure_ver.multi_scale()
        && (g.structure != 0.0 || masks().any(|m| m.structure != 0.0));
    let clarity_reach = if clarity {
        (16.0 * scale).clamp(1.0, 60.0).round() as u32
    } else {
        0
    };
    let structure_reach = if structure {
        (6.0 * scale).clamp(1.0, 60.0).round() as u32
    } else {
        0
    };
    clarity_reach.max(structure_reach)
}

/// Rows the vertical pass of blur `index` (radius `radius`) blurs beyond a
/// tile's input region, so its values are exact where they are read: with
/// the whole blur radius (`renderVersion` 2 on) every blur up to the tile
/// edge; the blurs Clarity version 2 reads (`reach` > 0: the small one at the
/// pixel, the large one up to `reach` beyond it) on every render version,
/// and the small one up to `small_reach` beyond it (Clarity and Structure
/// version 3).
fn blur_rows_beyond(
    index: usize,
    radius: u32,
    whole_blur_radius: bool,
    reach: u32,
    small_reach: u32,
) -> u32 {
    let clarity_v2_reads = reach > 0 && (index == 2 || index == 3);
    let small_reads = small_reach > 0 && index == 2;
    if !whole_blur_radius && !clarity_v2_reads && !small_reads {
        return 0;
    }
    let beyond_tile = match index {
        3 if clarity_v2_reads => reach,
        2 => small_reach,
        _ => 0,
    };
    (radius + beyond_tile).saturating_sub(TILE_OVERLAP)
}

/// Whether Clarity of version 4 is used on the photo or a layer: its base
/// comes from the block field (`clarity_base`), not from the large blur.
fn clarity_v4(adjustments: &AllAdjustments) -> bool {
    ClarityVersion::from_uniform(adjustments.global.clarity_version).reduced_base()
        && (adjustments.global.clarity != 0.0
            || adjustments
                .mask_adjustments
                .iter()
                .take(adjustments.mask_count as usize)
                .any(|m| m.clarity != 0.0))
}

/// Whether Clarity of version 5 is used on the photo or a layer: its base
/// comes from the level fields (`clarity_base`).
fn clarity_level_field(adjustments: &AllAdjustments) -> bool {
    clarity_v4(adjustments)
        && ClarityVersion::from_uniform(adjustments.global.clarity_version).level_field()
}

/// Whether Dehaze of version 4 is used on the photo or a layer: its band and
/// regional haze come from the level fields Clarity version 5 reads
/// (`clarity_base`; the uniform stays below 4 beside Clarity versions 2–4,
/// `DehazeVersion::uniform_beside`).
fn dehaze_level_field(adjustments: &AllAdjustments) -> bool {
    DehazeVersion::from_uniform(adjustments.global.dehaze_version).level_field()
        && (adjustments.global.dehaze != 0.0
            || adjustments
                .mask_adjustments
                .iter()
                .take(adjustments.mask_count as usize)
                .any(|m| m.dehaze != 0.0))
}

/// Whether the large blur carries the level fields in alpha: Clarity
/// version 5 or Dehaze version 4 (one field serves both).
fn level_fields(adjustments: &AllAdjustments) -> bool {
    clarity_level_field(adjustments) || dehaze_level_field(adjustments)
}

/// Whether Dehaze or Glow read the large blur's colour, on the photo or a
/// layer (Clarity version 1 does too, but never beside version 4).
fn large_blur_colour(adjustments: &AllAdjustments) -> bool {
    let g = &adjustments.global;
    g.dehaze != 0.0
        || g.glow_amount > 0.0
        || adjustments
            .mask_adjustments
            .iter()
            .take(adjustments.mask_count as usize)
            .any(|m| m.dehaze != 0.0 || m.glow_amount > 0.0)
}

fn required_blurs(adjustments: &AllAdjustments) -> [bool; 5] {
    let g = &adjustments.global;
    // Structure uses the small blur (index 2) and Clarity the large one
    // (index 3), as their Capture One and Lightroom counterparts do; the
    // blurs carry the mean log luminance in alpha (blur.wgsl).
    // Noise reduction samples the small blur too; colour noise reduction
    // also the tonal one.
    // Luminance noise reduction uses the 1 px (index 4) and tonal blurs as
    // its bands.
    let luma_nr = g.luma_noise_reduction != 0.0;
    // Clarity version 2 also weighs the small blur into its base.
    let clarity_v2 = ClarityVersion::from_uniform(g.clarity_version).edge_aware();
    // Structure version 4 reads its own level fields + fine kernel instead of
    // the small blur (`clarity_blur_texture`).
    let structure_small_blur = !StructureVersion::from_uniform(g.structure_version).multi_scale();
    let mut required = [
        g.sharpness != 0.0 || g.color_noise_reduction != 0.0 || luma_nr,
        g.sharpness != 0.0
            || g.shadows != 0.0
            || g.blacks != 0.0
            || g.phone_defaults != 0
            || g.color_noise_reduction != 0.0
            || luma_nr
            || g.whites < 0.0,
        (structure_small_blur && g.structure != 0.0)
            || g.centré != 0.0
            || g.halation_amount > 0.0
            || (clarity_v2 && g.clarity != 0.0)
            || g.shadows > 0.0
            || g.whites < 0.0,
        g.clarity != 0.0 || g.dehaze != 0.0 || g.glow_amount > 0.0,
        luma_nr,
    ];
    for m in adjustments
        .mask_adjustments
        .iter()
        .take(adjustments.mask_count as usize)
    {
        required[0] |=
            m.sharpness != 0.0 || m.color_noise_reduction != 0.0 || m.luma_noise_reduction != 0.0;
        required[1] |= m.sharpness != 0.0
            || m.shadows != 0.0
            || m.blacks != 0.0
            || m.color_noise_reduction != 0.0
            || m.whites < 0.0;
        required[2] |= (structure_small_blur && m.structure != 0.0)
            || m.halation_amount > 0.0
            || (clarity_v2 && m.clarity != 0.0)
            || m.shadows > 0.0
            || m.whites < 0.0;
        required[3] |= m.clarity != 0.0 || m.dehaze != 0.0 || m.glow_amount > 0.0;
        if m.luma_noise_reduction != 0.0 {
            required[1] = true;
            required[4] = true;
        }
    }
    required
}

/// Missing/bypassed curves (fewer than two points) return their input in WGSL;
/// its final clamp matches the bypass path. Otherwise skip only exact two-point
/// identities, retaining interpolation for near-identity values and extra points.
fn curves_are_identity(curves: [(&[Point; 16], u32); 4]) -> bool {
    curves.iter().all(|(points, count)| {
        *count < 2
            || (*count == 2
                && points[0].x == 0.0
                && points[0].y == 0.0
                && points[1].x == 255.0
                && points[1].y == 255.0)
    })
}

/// Whether a render needs the luminance noise reduction's edge-preserving
/// pass: a measured noise level above its start and luminance noise
/// reduction anywhere in the recipe.
fn edge_noise_reduction(adjustments: &AllAdjustments) -> bool {
    let g = &adjustments.global;
    let luma = g.luma_noise_reduction != 0.0
        || adjustments
            .mask_adjustments
            .iter()
            .take(adjustments.mask_count as usize)
            .any(|m| m.luma_noise_reduction != 0.0);
    luma && g.luma_nr_level() > LUMA_NR_EDGE_NOISE_START
}

/// Bits: sharpening, highlights, curves, masks, noise reduction. An operation
/// must remain enabled if any uploaded local adjustment can contribute to it.
fn preview_features(adjustments: &AllAdjustments) -> usize {
    let g = &adjustments.global;
    let mut sharpen = g.sharpness != 0.0;
    let mut highlights = g.highlights != 0.0;
    // More than 16 points (`region_curve_active` y): the curve table.
    let mut curves = g.region_curve_active[1] != 0
        || g.luminance_curve_count >= 2
        || !curves_are_identity([
            (&g.luma_curve, g.luma_curve_count),
            (&g.red_curve, g.red_curve_count),
            (&g.green_curve, g.green_curve_count),
            (&g.blue_curve, g.blue_curve_count),
        ]);
    let mut noise_reduction = g.luma_noise_reduction != 0.0 || g.color_noise_reduction != 0.0;
    let tone_of = |contrast: f32, shadows: f32, whites: f32, blacks: f32| {
        contrast != 0.0 || shadows != 0.0 || whites != 0.0 || blacks != 0.0
    };
    // A phone DNG's Whites/Blacks defaults stay out of `whites` / `blacks`
    // from tone version 29 (shader `PHONE_WHITES`).
    let mut tone = tone_of(g.contrast, g.shadows, g.whites, g.blacks) || g.phone_defaults != 0;
    // Without a light and a depth surface the relight stage multiplies by 1
    // and adds 0 (shader `apply_relight`).
    let relight =
        g.relight.chunks(5).any(|light| light[0][3] > 0.0) || g.relight_depth[..2] != [0, 0];
    let relight_range2 = relight_range2(adjustments);
    let relight_range3 = relight_range3(adjustments);
    let relight_range4 = relight_range4(adjustments);
    let sharpen_v7 = sharpen_v7(adjustments);
    let sharpen_v8 = sharpen_v8(adjustments);
    let whites_v12 = lowers_whites(adjustments);
    let shadows = raises_shadows(adjustments);
    let highlights_v14 = highlights_v14(adjustments);
    let vibrance_v2 = vibrance_v2(adjustments);
    let vibrance_v3 = vibrance_level(adjustments) == 2;
    let blacks_v16 = blacks_v16(adjustments);
    let whites_v22 = whites_v22(adjustments);
    let anchor_v23 = anchor_v23(adjustments);
    let base_colour = base_colour(adjustments);
    let highlights_v24 = highlights_v24(adjustments);
    let path_to_white = path_to_white(adjustments);
    let hsl_v2 = hsl_v2(adjustments);
    let presence_v3 = presence_v3(adjustments);
    let dehaze_v2 = dehaze_v2(adjustments);
    let dehaze_v3 = dehaze_v3(adjustments);
    // The shader applies each when its amount (with the layers') is above 0.
    let mut glow = g.glow_amount != 0.0;
    let mut halation = g.halation_amount != 0.0;
    let grain = g.grain_amount != 0.0;
    for m in adjustments
        .mask_adjustments
        .iter()
        .take(adjustments.mask_count as usize)
    {
        glow |= m.glow_amount != 0.0;
        halation |= m.halation_amount != 0.0;
        sharpen |= m.sharpness != 0.0;
        highlights |= m.highlights != 0.0;
        curves |= m.luminance_curve_count >= 2
            || !curves_are_identity([
                (&m.luma_curve, m.luma_curve_count),
                (&m.red_curve, m.red_curve_count),
                (&m.green_curve, m.green_curve_count),
                (&m.blue_curve, m.blue_curve_count),
            ]);
        noise_reduction |= m.luma_noise_reduction != 0.0 || m.color_noise_reduction != 0.0;
        tone |= tone_of(m.contrast, m.shadows, m.whites, m.blacks);
    }
    usize::from(sharpen)
        | (usize::from(highlights) << 1)
        | (usize::from(curves) << 2)
        | (usize::from(adjustments.mask_count > 0) << 3)
        | (usize::from(noise_reduction) << 4)
        | if tone { TONE_PREVIEW_FEATURE } else { 0 }
        | if relight { RELIGHT_PREVIEW_FEATURE } else { 0 }
        | if relight_range2 { RELIGHT_RANGE2_FEATURE } else { 0 }
        | if relight_range3 { RELIGHT_RANGE3_FEATURE } else { 0 }
        | if relight_range4 { RELIGHT_RANGE4_FEATURE } else { 0 }
        | if sharpen_v7 { SHARPEN_V7_FEATURE } else { 0 }
        | if sharpen_v8 { SHARPEN_V8_FEATURE } else { 0 }
        | if whites_v12 { WHITES_V12_FEATURE } else { 0 }
        | if shadows { SHADOWS_V13_FEATURE | SHADOWS_V19_FEATURE | SHADOWS_V20_FEATURE | SHADOWS_V27_FEATURE | SHADOWS_V28_FEATURE } else { 0 }
        | if highlights_v14 { HIGHLIGHTS_V14_FEATURE } else { 0 }
        | if vibrance_v2 { VIBRANCE_V2_FEATURE } else { 0 }
        | if vibrance_v3 { VIBRANCE_V3_FEATURE } else { 0 }
        | if blacks_v16 { BLACKS_V16_FEATURE } else { 0 }
        | if whites_v22 { WHITES_V22_FEATURE } else { 0 }
        | if anchor_v23 { ANCHOR_V23_FEATURE } else { 0 }
        | if base_colour { BASE_COLOUR_FEATURE } else { 0 }
        | if highlights_v24 { HIGHLIGHTS_V24_FEATURE } else { 0 }
        | if color_nr_v12(adjustments) {
            COLOR_NR_V12_FEATURE
        } else {
            0
        }
        | if path_to_white { PATH_TO_WHITE_FEATURE } else { 0 }
        | if shadows_exposure_v26(adjustments) {
            SHADOWS_EXPOSURE_V26_FEATURE
        } else {
            0
        }
        | if scene_look_first(adjustments) {
            SCENE_LOOK_FIRST_FEATURE
        } else {
            0
        }
        | if ca_subpixel(adjustments) {
            CA_SUBPIXEL_FEATURE
        } else {
            0
        }
        | if edge_level_v25(adjustments) {
            EDGE_LEVEL_V25_FEATURE
        } else {
            0
        }
        | if hsl_v2 { HSL_V2_FEATURE } else { 0 }
        | if presence_v3 { PRESENCE_V3_FEATURE } else { 0 }
        | if structure_v4(adjustments) {
            STRUCTURE_V4_FEATURE
        } else {
            0
        }
        | if clarity_lower(adjustments) {
            CLARITY_LOWER_FEATURE
        } else {
            0
        }
        | if whites_blacks_v29(adjustments) {
            WHITES_BLACKS_V29_FEATURE
        } else {
            0
        }
        | if hlsh_v30(adjustments) {
            HLSH_V30_FEATURE
        } else {
            0
        }
        | if dehaze_v2 { DEHAZE_V2_FEATURE } else { 0 }
        | if glow { GLOW_FEATURE } else { 0 }
        | if halation { HALATION_FEATURE } else { 0 }
        // With the effect passes grain is the finish pass's alone
        // (`effect_passes`): the main pass is the same with and without it,
        // so a frame with grain renders with the variant it had.
        | if grain && !effect_passes::here() {
            GRAIN_FEATURE
        } else {
            0
        }
        | if dehaze_v3 { DEHAZE_V3_FEATURE } else { 0 }
        // The refinements are photo-wide; layers' noise reduction reads them
        // too (shader `apply_noise_reduction`).
        | if noise_reduction && g.noise_detail != DEFAULT_NOISE_DETAIL {
            REFINED_NR_PREVIEW_FEATURE
        } else {
            0
        }
}

/// Whether a lit light of the recipe has Relight's range version 2
/// (`relight::gpu_lights` flag bit 7).
fn relight_range2(adjustments: &AllAdjustments) -> bool {
    adjustments
        .global
        .relight
        .chunks(5)
        .any(|light| light[0][3] > 0.0 && (light[3][1] as u32) & 128 != 0)
}

/// Whether a lit light of the recipe has Relight's range version 3
/// (`relight::gpu_lights` flag bit 8; such a light has bit 7 too).
fn relight_range3(adjustments: &AllAdjustments) -> bool {
    adjustments.global.relight.chunks(5).any(|light| {
        light[0][3] > 0.0 && (light[3][1] as u32) & rawtonic_engine::relight::RANGE_3_FLAG != 0
    })
}

/// Whether a lit light of the recipe has Relight's range version 4
/// (`relight::gpu_lights` flag bit 9; such a light has bits 7 and 8 too).
fn relight_range4(adjustments: &AllAdjustments) -> bool {
    adjustments.global.relight.chunks(5).any(|light| {
        light[0][3] > 0.0 && (light[3][1] as u32) & rawtonic_engine::relight::RANGE_4_FLAG != 0
    })
}

/// The newest range version among the recipe's lit lights, as the index of
/// `GpuProcessor::range2_pipelines`' third dimension: 0 (none of range 2 or
/// newer), 1 (range 2), 2 (range 3) or 3 (range 4).
fn relight_range_level(adjustments: &AllAdjustments) -> usize {
    if !relight_range2(adjustments) {
        return 0;
    }
    1 + usize::from(relight_range3(adjustments)) + usize::from(relight_range4(adjustments))
}

/// Whether the recipe sharpens with response 7's Masking (shader
/// `apply_sharpen_v7`: response 7, Masking above 0, a RAW photo; response 8
/// renders it where it applies).
fn sharpen_v7(adjustments: &AllAdjustments) -> bool {
    let g = &adjustments.global;
    g.sharpen_falloff[3] >= 7.0
        && g.sharpen_masking > 0.0
        && g.is_raw_image == 1
        && !sharpen_v8(adjustments)
}

/// Whether the recipe sharpens with response 8 (shader `apply_sharpen_v8`:
/// response 8 or newer, a RAW photo with a measured noise level).
fn sharpen_v8(adjustments: &AllAdjustments) -> bool {
    let g = &adjustments.global;
    g.sharpen_falloff[3] >= 8.0 && g.is_raw_image == 1 && g.noise_level > 0.0
}

/// The detail-cache pass a display frame of `adjustments` reads
/// (`GpuProcessor::detail_pipeline_slot`). For the sharpening's mask view
/// the sharpening stores its Masking factor in the cache (shader
/// `SHARPEN_VIEW_MARK`), which the frame's view variant reads (`DetailKey`
/// keeps the two caches apart), with response 8's code for its recipes.
fn detail_slot_of(adjustments: &AllAdjustments) -> usize {
    if adjustments.global.show_clipping == SHARPEN_VIEW_MASK {
        3 + usize::from(sharpen_v8(adjustments)) + detail_code_offset(adjustments)
    } else {
        detail_level(adjustments)
    }
}

/// The detail pass's slot for a recipe's frames and exports
/// (`GpuProcessor::detail_pipeline_slot`): its sharpening code
/// (`sharpen_level`), with colour noise version 12's code in the slots from
/// `DETAIL_V12_SLOT` and manual CA version 2's sampling from
/// `DETAIL_CA_SLOT`.
fn detail_level(adjustments: &AllAdjustments) -> usize {
    sharpen_level(adjustments) + detail_code_offset(adjustments)
}

/// The first detail-pass slot with colour noise version 12's code
/// (`COLOR_NR_V12`): slots 0–4 without it, 5–9 the same with it.
const DETAIL_V12_SLOT: usize = 5;
/// The first detail-pass slot with manual CA version 2's sampling of the
/// centre (`CA_SUBPIXEL`): slots 0–9 without it, 10–19 the same with it.
const DETAIL_CA_SLOT: usize = 2 * DETAIL_V12_SLOT;
/// The detail pass's slot count.
const DETAIL_SLOTS: usize = 2 * DETAIL_CA_SLOT;

/// The slot offset of a recipe's colour noise and manual CA code.
fn detail_code_offset(adjustments: &AllAdjustments) -> usize {
    detail_v12_offset(adjustments)
        + if ca_subpixel(adjustments) {
            DETAIL_CA_SLOT
        } else {
            0
        }
}

fn detail_v12_offset(adjustments: &AllAdjustments) -> usize {
    if color_nr_v12(adjustments) {
        DETAIL_V12_SLOT
    } else {
        0
    }
}

/// The sharpening code a recipe's general and detail pipelines compile in:
/// 0 (responses up to 6's), 1 (response 7's Masking), 2 (response 8).
fn sharpen_level(adjustments: &AllAdjustments) -> usize {
    if sharpen_v8(adjustments) {
        2
    } else {
        usize::from(sharpen_v7(adjustments))
    }
}

/// Whether the recipe needs code the plain general pipelines leave out:
/// Relight's range-2 lights, response 7's Masking or response 8, or lowered
/// Whites of tone version 12, raised Shadows of tone version 13, lowered
/// Highlights of tone version 14, Vibrance of vibrance version 2 or lowered
/// Blacks of tone version 16, colour mixer response 2, Clarity or Structure
/// version 3, lowered Dehaze of dehaze version 2 or Dehaze of dehaze
/// version 3 (`GpuProcessor::range2_pipelines`).
fn needs_feature_pipeline(adjustments: &AllAdjustments) -> bool {
    relight_range2(adjustments)
        || sharpen_level(adjustments) > 0
        || tone_level(adjustments) > 0
        || vibrance_v2(adjustments)
        || hsl_v2(adjustments)
        || presence_v3(adjustments)
        || structure_v4(adjustments)
        || clarity_lower(adjustments)
        || dehaze_v2(adjustments)
        || dehaze_v3(adjustments)
}

/// The noise refinements with which the shader takes its default noise
/// reduction (`apply_noise_reduction`).
const DEFAULT_NOISE_DETAIL: [f32; 4] = [0.5, 0.0, 0.5, 0.5];

/// The variant an export compiles: the curves, tone, relight, refined
/// noise reduction, effects stay in even where idle (see
/// `LUMA_NR_EDGE_NOISE_START` for why idle code matters).
fn export_features(adjustments: &AllAdjustments) -> usize {
    preview_features(adjustments)
        | (1 << 2)
        | TONE_PREVIEW_FEATURE
        | RELIGHT_PREVIEW_FEATURE
        | REFINED_NR_PREVIEW_FEATURE
        | EFFECTS_FEATURES
}

/// Under a compile limit, the inlined size (`display_variant_ir::
/// inlined_size`) above which an export variant is not compiled. The Radeon
/// 680M's Windows Vulkan driver compiled WGT16's unfolded export variant
/// (288k) for 438 s into 52 GB until its device was lost and the app went
/// down with it (G76/WCC6; probe round 14: folded with the recipe's own
/// effects and tone arms 87.8k, 116 s / 9.3 GB; 143k, 142 s / 10.4 GB).
const EXPORT_INLINED_CEILING: usize = 150_000;

/// Whether a folded export variant (only made under a compile limit) of
/// `inlined` size is refused, with a clear error (`GPU_EXPORT_TOO_COMPLEX`)
/// instead of minutes of compiling that may lose the device.
fn refuses_export(inlined: usize) -> bool {
    inlined > EXPORT_INLINED_CEILING
}

/// Under a compile limit, the display variant an 8-bit export of
/// `adjustments` renders with (`GpuProcessor::export_display_pipeline`): a
/// photo without Basic-panel edits its own features (the variant it opens
/// with), an edited one the idle plan's Basic-panel superset of them
/// (`idle_compiles::basic_features`), which the editor compiles in idle time
/// and frames outside the plan compile (`preview_pipeline`). So the export
/// finds the editor's variant compiled instead of compiling an export
/// variant: WGT16's edit exported with 87.8k inlined expressions for 116 s
/// and 9.3 GB on the Radeon 680M (G76/WCC6), its display variant has 65.8k
/// and is compiled before the click. A function of the recipe alone, never
/// of what happens to be compiled, so an export's bytes do not depend on
/// the session.
fn export_display_features(adjustments: &AllAdjustments) -> usize {
    let features = preview_features(adjustments);
    if features & idle_compiles::BASIC_FEATURES == 0 {
        features
    } else if effect_passes::here() {
        // With the effect passes one variant serves the frames and the
        // exports of an edited photo (`idle_compiles::serving_features`).
        idle_compiles::serving_features(features, adjustments)
    } else {
        idle_compiles::basic_features(features, adjustments)
    }
}

/// The variant code of the detail stage alone (shader.wgsl `detail_stage`):
/// noise reduction with its refinements, sharpening with responses 7 and 8.
const DETAIL_FEATURES: usize = 1
    | (1 << 4)
    | REFINED_NR_PREVIEW_FEATURE
    | SHARPEN_V7_FEATURE
    | SHARPEN_V8_FEATURE
    | COLOR_NR_V12_FEATURE;

/// Whether an export of `adjustments` computes its detail stage (noise
/// reduction, sharpening) in the display's detail pass (`detail_main`, per
/// tile) and renders the main pass with its specialized variant without the
/// detail code (`export_variant`), which reads the stage instead: from
/// `renderVersion` 13 (`PreparedAdjustments::detail_pass_export`). The large
/// variant with both the neighbourhood code of noise reduction and the tone
/// code took about a third more GPU time than the two passes; the 20-NEF
/// new-edit batch exports 11 % faster on Metal (notes:
/// benchmark-results/ext4-gpu-export-2026-11-15). Versioned because the
/// compiler rounds the stage in its own pass, and the main pass without
/// that code, a little differently (16-bit on Metal: at most 1 of 65,535
/// on up to 0.16 % of a photo's pixels in the preservation corpus, up to 5
/// on generated noise with a tone layer;
/// `version_13_exports_match_version_12_within_rounding`). Only where the specialized variant renders (no curve
/// table), where the variant has noise reduction or sharpening code to
/// leave out, and where every pixel takes the stage from the pass: no
/// layer changes noise reduction, sharpening or Moiré (shader.wgsl
/// `cached_detail`). Not under a compile limit, whose exports take display
/// or folded variants.
fn export_detail_pass(adjustments: &crate::image_processing::PreparedAdjustments) -> bool {
    !compile_limited() && recipe_takes_detail_pass(adjustments)
}

/// [`export_detail_pass`] as far as the recipe decides it, whatever the
/// process's compile limit.
fn recipe_takes_detail_pass(adjustments: &crate::image_processing::PreparedAdjustments) -> bool {
    adjustments.detail_pass_export
        && adjustments.specialized_export
        && adjustments.global.region_curve_active[1] == 0
        && adjustments.global.show_clipping == 0
        && preview_features(adjustments) & ((1 << 0) | (1 << 4)) != 0
        && adjustments
            .mask_adjustments
            .iter()
            .take(adjustments.mask_count as usize)
            .all(|m| {
                m.sharpness == 0.0
                    && m.luma_noise_reduction == 0.0
                    && m.color_noise_reduction == 0.0
                    && m.moire[0] == 0.0
            })
}

/// The specialized variant an export of `adjustments` compiles, or `None`
/// for the general pipeline; `folded` for a folded export variant
/// (`GpuProcessor::export_pipeline`: only under a compile limit).
fn export_variant(
    adjustments: &crate::image_processing::PreparedAdjustments,
    folded: bool,
    detail_pass: bool,
) -> Option<usize> {
    // Curve tables have no specialized export variant.
    if adjustments.global.region_curve_active[1] != 0 {
        return None;
    }
    // From `renderVersion` 5 the variant of the recipe's own features,
    // as display frames take (`SPECIALIZED_EXPORT_RENDER_VERSION`), with
    // the effects they always had
    // (`EFFECTS_FEATURES`). A folded variant has them
    // only where the recipe does: kept idle, they made the WGT16 edit's
    // variant 288k inlined expressions, which the Radeon 680M compiled for
    // 438 s into 52 GB until its device was lost (G76/WCC6).
    if adjustments.specialized_export {
        let mut features = preview_features(adjustments);
        // The detail pass computes the noise reduction and sharpening
        // (`export_detail_pass`): the main pass only reads them.
        if detail_pass && !folded {
            features &= !DETAIL_FEATURES;
        }
        return Some(if folded {
            features
        } else {
            features | EFFECTS_FEATURES
        });
    }
    // Metal may reassociate active neighbourhood operations when
    // unrelated branches are removed. Their full general pipeline
    // keeps older recipes' exports exact; specialize only those
    // without these operations. A folded variant takes the recipe's own
    // features here too: with the code `export_features` keeps idle, an
    // older recipe's RAW default variant was 184k inlined folded, over the
    // ceiling, so it would be refused where unfolded it took about 98 s.
    let features = if folded {
        preview_features(adjustments)
    } else {
        export_features(adjustments)
    };
    (features & ((1 << 0) | (1 << 1) | (1 << 4)) == 0).then_some(features)
}

/// `GpuProcessor::range2_pipelines`, one table per main output on the heap:
/// inline, the tables of all outputs made `GpuProcessor` too large for a
/// test thread's stack once the tone levels doubled to 32. The tone levels
/// are a `Vec` of `TONE_LEVELS` entries (131072 since tone version 27),
/// each allocated on first use (`range2_tone_slots`): eagerly, every
/// processor held 2,359,296 empty slots though a session uses a few.
type Range2Pipelines = Vec<Range2OutputPipelines>;
type Range2OutputPipelines = [Vec<std::sync::OnceLock<Box<Range2ToneSlots>>>; 3];
type Range2ToneSlots = [[[[[std::sync::OnceLock<Option<wgpu::ComputePipeline>>; 2]; 2]; 2]; 4]; 3];

/// The slots of one tone level, allocated on first use.
fn range2_tone_slots(level: &std::sync::OnceLock<Box<Range2ToneSlots>>) -> &Range2ToneSlots {
    level.get_or_init(Default::default)
}

/// `GpuProcessor::range2_pipelines` for colour mixer response 2 or 3 (`HSL_V2`)
/// Clarity or Structure version 3 (`PRESENCE_V3`), lowered Dehaze of
/// dehaze version 2 (`DEHAZE_V2`) and Dehaze of dehaze version 3
/// (`DEHAZE_V3`), one flat table on the
/// heap: a further dimension of the inline table made
/// `GpuProcessor` too large for a test thread's stack. Its slots come in
/// pages of `MIXER_PAGE_SLOTS` allocated on first use: since tone version
/// 22's tone level the flat table had 1.2 M slots per processor, though a
/// session uses a few.
struct MixerFeaturePipelines {
    pages: Box<[std::sync::OnceLock<Box<[MixerFeatureSlot]>>]>,
}

/// One pipeline of [`MixerFeaturePipelines`], compiled on first use.
type MixerFeatureSlot = std::sync::OnceLock<Option<wgpu::ComputePipeline>>;

/// Slots per page of [`MixerFeaturePipelines`].
const MIXER_PAGE_SLOTS: usize = 4096;

impl MixerFeaturePipelines {
    fn new() -> Self {
        Self {
            pages: (0..MIXER_FEATURE_SLOTS.div_ceil(MIXER_PAGE_SLOTS))
                .map(|_| std::sync::OnceLock::new())
                .collect(),
        }
    }
}

impl std::ops::Index<usize> for MixerFeaturePipelines {
    type Output = MixerFeatureSlot;

    fn index(&self, slot: usize) -> &Self::Output {
        assert!(
            slot < MIXER_FEATURE_SLOTS,
            "mixer feature slot {slot} out of range"
        );
        &self.pages[slot / MIXER_PAGE_SLOTS].get_or_init(|| {
            (0..MIXER_PAGE_SLOTS)
                .map(|_| std::sync::OnceLock::new())
                .collect()
        })[slot % MIXER_PAGE_SLOTS]
    }
}

/// The slots of `MixerFeaturePipelines`, one per index of `Range2Pipelines`.
const MIXER_FEATURE_SLOTS: usize =
    MAIN_OUTPUTS * 3 * TONE_LEVELS * 3 * 4 * 2 * 2 * 2 * 2 * 2 * 2 * 2;
const _: () = assert!(MIXER_FEATURE_SLOTS <= PREVIEW_PIPELINE_COUNT);

/// The slot in `MixerFeaturePipelines` of a `Range2Pipelines` index.
#[allow(clippy::too_many_arguments)]
fn mixer_feature_slot(
    output: usize,
    vibrance: usize,
    tone: usize,
    sharpen: usize,
    level: usize,
    long: bool,
    profile: bool,
    edge: bool,
    hsl: bool,
    presence: bool,
    dehaze: bool,
    dehaze3: bool,
) -> usize {
    ((((((((((output * 3 + vibrance) * TONE_LEVELS + tone) * 3 + sharpen) * 4 + level) * 2
        + usize::from(long))
        * 2
        + usize::from(profile))
        * 2
        + usize::from(edge))
        * 2
        + usize::from(hsl))
        * 2
        + usize::from(presence))
        * 2
        + usize::from(dehaze))
        * 2
        + usize::from(dehaze3)
}

/// The slot in `GpuProcessor::clarity_lower_general_pipelines` of a
/// `mixer_feature_slot`, with or without Structure version 4.
fn clarity_lower_slot(mixer_slot: usize, structure_v4: bool) -> usize {
    mixer_slot * 2 + usize::from(structure_v4)
}
const _: () = assert!(MIXER_FEATURE_SLOTS * 2 <= PREVIEW_PIPELINE_COUNT);

/// Per mask layer: the curve data its table was built from, and whether the
/// table passed the tolerance check. Rebuilt only when that layer changes.
type CurveLutEntry = Option<(Vec<u8>, bool)>;
/// vec4 words before the Luminance tables in `curve_luts_buffer`.
const LUMINANCE_LUT_OFFSET: usize =
    CURVE_LUT_SAMPLES * (MAX_MASKS + 1) + crate::camera_profile::TABLE_CAPACITY;
/// vec4 words before the base colour table in `curve_luts_buffer` (shader
/// `BASE_COLOUR_TABLE_BASE`).
const BASE_COLOUR_TABLE_OFFSET: usize =
    LUMINANCE_LUT_OFFSET + LUMINANCE_LUT_WORDS * (MAX_MASKS + 1);
// shader.wgsl `LUMINANCE_TABLE_BASE` and `luminance_table_value`.
const _: () = assert!(
    crate::camera_profile::TABLE_CAPACITY == 65_536
        && LUMINANCE_LUT_WORDS == 257
        && CURVE_LUT_SAMPLES == 1025
        && MAX_MASKS + 1 == 33
);

/// Float tiles of a processor for [`TILE_SIZE`] tiles and for
/// [`EXPORT_TILE_SIZE`] tiles (`float_tile_index`), each made on its first
/// use.
type FloatTiles = [std::sync::OnceLock<HighPrecisionTile>; 2];

fn float_tile_index(tile_size: u32) -> usize {
    usize::from(tile_size != TILE_SIZE)
}

struct HighPrecisionTile {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
}

enum RenderedPixels {
    U8(Vec<u8>),
    U16(Vec<u16>),
}

impl RenderedPixels {
    /// The first `rows` rows of `width` pixels, as rows from `first_row` on.
    fn band(&self, first_row: u32, width: u32, rows: u32) -> RowBand<'_> {
        let samples = width as usize * rows as usize * 4;
        RowBand {
            first_row,
            width,
            rows,
            pixels: match self {
                RenderedPixels::U8(pixels) => BandPixels::U8(&pixels[..samples]),
                RenderedPixels::U16(pixels) => BandPixels::U16(&pixels[..samples]),
            },
        }
    }
}

/// 16-bit exports write 32-bit floats: a float16 tile (10-bit mantissa)
/// left them in steps of 32 codes near white.
fn high_precision_shader_source(source: &str) -> String {
    source.replace("rgba8unorm, write>", "rgba32float, write>")
}

/// What a creation costs the driver under a compile limit (AMD's Windows
/// Vulkan driver, `device_start::compile_limit`), which decides what it may
/// run beside (`validated`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CompileWeight {
    /// A pipeline of the image-processing shader's `main`: tens of seconds
    /// and 3–5 GB of private memory on a Radeon 680M. One at a time, idle
    /// compiles included, and an idle compile in a helper process is stopped
    /// for it (`compile_slot`).
    Heavy,
    /// The detail-cache pass and the display variants within the RAW default
    /// one (`small_display_variant`): 2.7–7.5 s and about 0.5 GB there
    /// (G76/WGT4, WSMOKE18). One at a time among themselves, beside a heavy
    /// one: a photo opened while an idle compile runs in its helper neither
    /// waits for it nor stops it (G76/COLD).
    Small,
    /// A shader module (no driver compile on Vulkan) or a pipeline of one of
    /// the small shaders (blur, colour-noise pyramid, flare, layer sums):
    /// 0.02–0.07 s each there. No limit.
    Tiny,
}

impl CompileWeight {
    /// The weight of a creation on this thread: small while it creates a
    /// small display variant (`SMALL_VARIANT`).
    fn here(self) -> Self {
        if SMALL_VARIANT.with(std::cell::Cell::get) {
            Self::Small
        } else {
            self
        }
    }
}

thread_local! {
    /// Set while this thread creates a small display variant: its module
    /// and pipeline are `CompileWeight::Small` whatever their own weight.
    static SMALL_VARIANT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// A never-edited RAW's adjustments as its first render makes them
/// (`image_processing::start_new_edit`: every response at its newest):
/// what `GpuProcessor::compile_ahead_for_new_raw` plans for before a photo
/// is open. Of the camera's own values (base look, lens data) only the
/// look's mode and the photo's measured noise decide a display feature: the
/// mode is the one a RAW's base look gives, and the noise
/// (sharpening response 8 needs one, `sharpen_v8`) the smallest there is:
/// the RAW default display variant.
fn new_raw_edit(tonemapper_override: Option<u32>) -> AllAdjustments {
    let mut recipe = serde_json::json!({});
    crate::image_processing::start_new_edit(&mut recipe, true);
    let mut adjustments =
        *crate::image_processing::get_all_adjustments_from_json(&recipe, true, tonemapper_override)
            .uniforms;
    adjustments.global.noise_level = adjustments.global.noise_level.max(f32::MIN_POSITIVE);
    // A RAW's base look renders the Standard look as Camera Raw's
    // (`baseline_exposure::BaseLook::apply`).
    // with its built-in curve and neutral colour, the look of most RAWs
    // (flag 2: the base colour table of render version 22 applies).
    if adjustments.global.tonemapper_mode == crate::image_processing::tonemapper_mode_of("standard")
    {
        adjustments.global.tonemapper_mode = rawtonic_engine::baseline_exposure::CAMERA_RAW_MODE;
        adjustments.global.profile_curve[15][3] = 2.0;
    }
    adjustments
}

/// Whether display variant `features` is within the RAW default one (a
/// photo without the tone stage, a curve, masks, the newer responses or
/// effects): the variants a never-edited photo opens with.
fn small_display_variant(features: usize) -> bool {
    features & !RAW_DEFAULT_PREVIEW_FEATURES == 0
}

/// `SMALL_VARIANT` while it lives.
struct SmallVariant;

impl SmallVariant {
    fn new() -> Self {
        SMALL_VARIANT.with(|small| small.set(true));
        Self
    }
}

impl Drop for SmallVariant {
    fn drop(&mut self) {
        SMALL_VARIANT.with(|small| small.set(false));
    }
}

/// The one small compile that may run (`CompileWeight::Small`): whether it
/// is taken, and how many small compiles not made ahead wait for it.
/// Compiles made ahead (`AheadCompile`) take it only while none of those
/// waits: on a cold Radeon 680M the start's ahead detail-cache pass and the
/// effect passes compiled ahead held it 6.9 + 2 + 2.3 s after the first
/// frame, while the detail pass a drag's frames read and a drag's grain
/// field pass waited behind them in an unfair mutex (G76/WQA4, WCC6).
static SMALL_SLOT: Mutex<SmallSlotState> = Mutex::new(SmallSlotState {
    taken: false,
    waiting: 0,
});
static SMALL_SLOT_FREED: std::sync::Condvar = std::sync::Condvar::new();

struct SmallSlotState {
    taken: bool,
    waiting: usize,
}

/// The small compile slot, held while it lives (`small_slot`).
struct SmallSlot;

impl Drop for SmallSlot {
    fn drop(&mut self) {
        SMALL_SLOT.lock().unwrap_or_else(|e| e.into_inner()).taken = false;
        SMALL_SLOT_FREED.notify_all();
    }
}

/// Waits for the small compile slot and takes it: a compile made ahead on
/// this thread (`AheadCompile`) after every other small compile waiting,
/// unless a frame waits for what it compiles (`Wanted`).
fn small_slot() -> SmallSlot {
    let ahead = compiles_ahead_here();
    let wanted = WANTED_HERE.with(|wanted| wanted.borrow().clone());
    let mut state = SMALL_SLOT.lock().unwrap_or_else(|e| e.into_inner());
    // Counted among the compiles waiting: one not made ahead, or one a
    // frame came to wait for.
    let mut counted = false;
    loop {
        if !counted && (!ahead || wanted.as_ref().is_some_and(|wanted| wanted.is_set())) {
            state.waiting += 1;
            counted = true;
        }
        if !state.taken && (counted || state.waiting == 0) {
            break;
        }
        state = SMALL_SLOT_FREED
            .wait(state)
            .unwrap_or_else(|e| e.into_inner());
    }
    if counted {
        state.waiting -= 1;
    }
    state.taken = true;
    SmallSlot
}

/// Whether this thread compiles ahead of use (`AheadCompile`).
fn compiles_ahead_here() -> bool {
    AHEAD_COMPILE.with(std::cell::Cell::get)
}

thread_local! {
    /// Set while this thread compiles ahead of use (`AheadCompile`).
    static AHEAD_COMPILE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// What this thread compiles now, if a frame may come to wait for it
    /// (`WantedHere`).
    static WANTED_HERE: std::cell::RefCell<Option<Arc<Wanted>>> =
        const { std::cell::RefCell::new(None) };
}

/// Whether a compile not made ahead waits for a pipeline that compiles
/// ahead of use: that compile then takes the small slot as one a frame
/// waits for (`small_slot`).
#[derive(Default)]
struct Wanted(std::sync::atomic::AtomicBool);

impl Wanted {
    fn set(&self) {
        if !self.0.swap(true, std::sync::atomic::Ordering::SeqCst) {
            // Under the slot's lock, so a compile that waits for the slot
            // sees it at its next look.
            let _state = SMALL_SLOT.lock().unwrap_or_else(|e| e.into_inner());
            SMALL_SLOT_FREED.notify_all();
        }
    }

    fn is_set(&self) -> bool {
        self.0.load(std::sync::atomic::Ordering::SeqCst)
    }
}

/// While it lives, this thread's small compiles are of the pipeline `Wanted`
/// stands for.
struct WantedHere(Option<Arc<Wanted>>);

impl WantedHere {
    fn new(wanted: Arc<Wanted>) -> Self {
        Self(WANTED_HERE.with(|here| here.replace(Some(wanted))))
    }
}

impl Drop for WantedHere {
    fn drop(&mut self) {
        WANTED_HERE.with(|here| *here.borrow_mut() = self.0.take());
    }
}

/// While it lives, this thread's small compiles are made ahead of use:
/// they give the small slot to any other that waits for it (`small_slot`).
struct AheadCompile(bool);

impl AheadCompile {
    fn new() -> Self {
        Self(AHEAD_COMPILE.with(|ahead| ahead.replace(true)))
    }
}

impl Drop for AheadCompile {
    fn drop(&mut self) {
        AHEAD_COMPILE.with(|ahead| ahead.set(self.0));
    }
}

/// Detail-cache passes whose compile thread went past its start wait
/// (`GpuProcessor::detail_pipeline_after`).
#[cfg(test)]
static DETAIL_COMPILES_STARTED: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

/// Tests of the small slot (`small_slot`), one at a time: it is the
/// process's.
#[cfg(test)]
static SMALL_SLOT_TESTS: Mutex<()> = Mutex::new(());

/// The slots of the detail-cache passes compiled after the start, in order
/// (`GpuProcessor::detail_pipelines_after_start`).
#[cfg(test)]
static DETAIL_COMPILE_ORDER: Mutex<Vec<usize>> = Mutex::new(Vec::new());

/// Heavy compiles waiting for a compile slot or running
/// (`background_compile_slot`: an idle compile starts only without one).
static HEAVY_PENDING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Counts in `HEAVY_PENDING` while it lives.
struct HeavyPending;

impl HeavyPending {
    fn new() -> Self {
        HEAVY_PENDING.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Self
    }
}

impl Drop for HeavyPending {
    fn drop(&mut self) {
        HEAVY_PENDING.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Runs a shader-module or pipeline creation inside error scopes. wgpu otherwise
/// returns an invalid handle and only reports the failure to the uncaptured
/// error handler, after which every dispatch silently writes nothing.
/// Error scopes are per thread, so concurrent work elsewhere is not captured.
/// Under a compile limit it waits for its turn first: a heavy creation for
/// a compile slot (`CompileLimit`), a small one for the other small one.
fn validated<T>(
    device: &wgpu::Device,
    what: &str,
    weight: CompileWeight,
    create: impl FnOnce() -> T,
) -> Result<T, String> {
    // An idle compile holds its slot already and shows nothing
    // (`idle_compiles`).
    if idle_compiles::BACKGROUND_COMPILE.with(std::cell::Cell::get) {
        return checked(device, what, create);
    }
    let _waits = compile_waits::CompileWait::new();
    let weight = weight.here();
    if weight != CompileWeight::Heavy && compile_limited() {
        let _pending = PendingCompile::new();
        let _slot = (weight == CompileWeight::Small).then(small_slot);
        if weight == CompileWeight::Small {
            log::info!(
                "GPU {what}: compile started (+{:.2} s since start)",
                since_start()
            );
        }
        return checked(device, what, create);
    }
    idle_compiles::compile_activity();
    let _heavy = HeavyPending::new();
    let _pending = PendingCompile::new();
    let _slot = compile_slot(what);
    // Its end counts too: idle compiles wait for quiet after it.
    struct Ended;
    impl Drop for Ended {
        fn drop(&mut self) {
            idle_compiles::compile_activity();
        }
    }
    let _ended = Ended;
    // Under a compile limit one creation can take minutes (65–90 s each on
    // a Radeon 680M, WFQ): its start is logged, so a log never goes silent
    // while the GPU work waits for it.
    if compile_limited() {
        log::info!(
            "GPU {what}: compile started (+{:.2} s since start)",
            since_start()
        );
    }
    checked(device, what, create)
}

/// Shader-module and pipeline creations waiting for a compile slot or
/// running, whoever they are for (`compiles_pending`). What the window
/// shows is `compile_waits`.
static PENDING_COMPILES: Mutex<usize> = Mutex::new(0);

/// Compiles waiting or running, idle ones included (`CompileWork`), and who
/// is told when the first starts and the last ends (`on_compile_work`).
static COMPILE_WORK: Mutex<usize> = Mutex::new(0);
static COMPILE_WORK_CALLBACK: std::sync::OnceLock<Box<dyn Fn(bool) + Send + Sync>> =
    std::sync::OnceLock::new();

/// Calls `callback(true)` when a shader compile starts waiting or running
/// while none did, idle compiles included, and `callback(false)` when the
/// last one ends: the app holds work that must not run beside a compile
/// (the AI models' GPU checks: on a Radeon 680M one ran 59 s beside the
/// Glow compile, which took 66 s instead of ~42 s and peaked at 11.7 GB,
/// G76/WSMOKE14). Set once.
pub fn on_compile_work(callback: impl Fn(bool) + Send + Sync + 'static) {
    let _ = COMPILE_WORK_CALLBACK.set(Box::new(callback));
}

/// One compile counted in `COMPILE_WORK` while it lives. The callback runs
/// under the count's lock, so its calls never arrive out of order.
pub(crate) struct CompileWork;

impl CompileWork {
    pub(crate) fn new() -> Self {
        let mut work = COMPILE_WORK.lock().unwrap_or_else(|e| e.into_inner());
        *work += 1;
        if *work == 1
            && let Some(callback) = COMPILE_WORK_CALLBACK.get()
        {
            callback(true);
        }
        Self
    }
}

impl Drop for CompileWork {
    fn drop(&mut self) {
        let mut work = COMPILE_WORK.lock().unwrap_or_else(|e| e.into_inner());
        *work -= 1;
        if *work == 0
            && let Some(callback) = COMPILE_WORK_CALLBACK.get()
        {
            callback(false);
        }
    }
}

// Linux test processes return through libc exit. Even an atexit callback
// can run after driver cleanup has begun (NVIDIA GPU compiler abort), so
// finish the workers while libtest is still running. The GUI and CLI use
// _exit and do not build this test support.
#[cfg(all(target_os = "linux", feature = "test-support"))]
mod test_compiles {
    use std::sync::Mutex;
    use std::thread::JoinHandle;

    struct Workers {
        processors: usize,
        threads: Vec<JoinHandle<()>>,
    }

    static WORKERS: Mutex<Workers> = Mutex::new(Workers {
        processors: 0,
        threads: Vec::new(),
    });

    pub(super) struct Processor;

    impl Processor {
        pub(super) fn begin() -> Self {
            WORKERS.lock().unwrap().processors += 1;
            Self
        }
    }

    impl Drop for Processor {
        fn drop(&mut self) {
            let mut workers = WORKERS.lock().unwrap();
            workers.processors -= 1;
            // Another live processor can still own a closed start gate.
            // Join outside the lock: a compile can start a nested worker.
            while workers.processors == 0 {
                let Some(thread) = workers.threads.pop() else {
                    break;
                };
                drop(workers);
                let _ = thread.join();
                workers = WORKERS.lock().unwrap();
            }
        }
    }

    pub(super) fn spawn(name: &str, work: impl FnOnce() + Send + 'static) {
        let thread = rawtonic_runtime::spawn_render_thread(name, work);
        let mut workers = WORKERS.lock().unwrap();
        workers.threads.push(thread);
        // Long suites can keep one processor alive across many renders.
        let finished: Vec<_> = workers
            .threads
            .extract_if(.., |t| t.is_finished())
            .collect();
        drop(workers);
        for thread in finished {
            let _ = thread.join();
        }
    }
}

#[cfg(not(all(target_os = "linux", feature = "test-support")))]
use rawtonic_runtime::spawn_render_thread as spawn_compile_thread;
#[cfg(all(target_os = "linux", feature = "test-support"))]
use test_compiles::spawn as spawn_compile_thread;

#[cfg(all(test, target_os = "linux"))]
#[test]
fn test_process_finishes_compiles_before_driver_shutdown() {
    // Keep the process-wide worker list independent of other libtest cases.
    const CHILD: &str = "RAWTONIC_TEST_COMPILE_EXIT_CHILD";
    if std::env::var_os(CHILD).is_some() {
        let first = test_compiles::Processor::begin();
        let last = test_compiles::Processor::begin();
        let (open, gate) = std::sync::mpsc::channel();
        let (done, finished) = std::sync::mpsc::channel();
        spawn_device_thread("pipeline-compile", move || {
            gate.recv_timeout(std::time::Duration::from_secs(10))
                .unwrap();
            spawn_compile_thread("pipeline-compile", move || done.send(()).unwrap());
        });
        drop(first);
        open.send(()).unwrap();
        drop(last);
        finished
            .try_recv()
            .expect("joined before returning to libtest");
        return;
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .env(CHILD, "1")
        .args([
            "--exact",
            "gpu_processing::test_process_finishes_compiles_before_driver_shutdown",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "{output:?}"
    );
}

/// Threads started by `spawn_device_thread` that have not ended yet.
static DEVICE_THREADS: (Mutex<usize>, std::sync::Condvar) =
    (Mutex::new(0), std::sync::Condvar::new());

/// Counts a thread of `spawn_device_thread` until it has dropped what its
/// closure held (the device among it).
struct DeviceThreadEnd;

impl Drop for DeviceThreadEnd {
    fn drop(&mut self) {
        let mut live = DEVICE_THREADS.0.lock().unwrap_or_else(|e| e.into_inner());
        *live -= 1;
        DEVICE_THREADS.1.notify_all();
    }
}

/// [`rawtonic_runtime::spawn_render_thread`] for a thread whose closure holds
/// the device (or its resources). The thread counts as live until `f`'s
/// captures are dropped: the last reference to a device may be that
/// thread's, and dropping it unloads the Vulkan driver, which must not run
/// beside a process exit (NVIDIA: `free(): invalid pointer` at the end of a
/// test binary, 7 of 10 runs).
///
/// A thread the start's own work starts (the pipelines a processor made at
/// start compiles off its thread) does the start's work too
/// (`rawtonic_runtime::driver_compile::start_work`); one a photo's render
/// starts does not.
fn spawn_device_thread<F>(name: &str, f: F)
where
    F: FnOnce() + Send + 'static,
{
    *DEVICE_THREADS.0.lock().unwrap_or_else(|e| e.into_inner()) += 1;
    let start_work = rawtonic_runtime::driver_compile::in_start_work();
    spawn_compile_thread(name, move || {
        let _end = DeviceThreadEnd;
        let _start = start_work.then(rawtonic_runtime::driver_compile::start_work);
        f();
    });
}

/// Blocks until every `spawn_device_thread` thread has ended, so a test
/// that drops its processor and device does not leave their last reference
/// to a thread still running at the process exit.
#[cfg(test)]
pub(crate) fn wait_for_device_threads() {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(300);
    let mut live = DEVICE_THREADS.0.lock().unwrap_or_else(|e| e.into_inner());
    while *live > 0 {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        assert!(!left.is_zero(), "{} GPU threads did not end", *live);
        live = DEVICE_THREADS
            .1
            .wait_timeout(live, left)
            .unwrap_or_else(|e| e.into_inner())
            .0;
    }
}

/// Whether a shader compile is waiting or running now.
pub fn compiles_pending() -> bool {
    *PENDING_COMPILES.lock().unwrap_or_else(|e| e.into_inner()) > 0
}

/// Whether any shader compile waits or runs now, idle compiles in a helper
/// process included (`CompileWork`).
pub fn compiling_now() -> bool {
    compiles_pending() || *COMPILE_WORK.lock().unwrap_or_else(|e| e.into_inner()) > 0
}

/// One creation counted in `PENDING_COMPILES` (and `COMPILE_WORK`) while it
/// lives.
struct PendingCompile(#[allow(dead_code)] CompileWork);

impl PendingCompile {
    fn new() -> Self {
        let work = CompileWork::new();
        *PENDING_COMPILES.lock().unwrap_or_else(|e| e.into_inner()) += 1;
        Self(work)
    }
}

impl Drop for PendingCompile {
    fn drop(&mut self) {
        *PENDING_COMPILES.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
    }
}

/// Whether shader compiles run under a limit (`CompileLimit`).
fn compile_limited() -> bool {
    !compiles_ahead()
}

/// `validated` without the compile limit, for small pipelines created on
/// the UI thread (the window display).
fn checked<T>(device: &wgpu::Device, what: &str, create: impl FnOnce() -> T) -> Result<T, String> {
    let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let started = std::time::Instant::now();
    // A driver that aborts in this compile is left out at the next start
    // (the app's start guard keeps its flag while one runs).
    let value = {
        let _compile = rawtonic_runtime::driver_compile::running();
        create()
    };
    let validation = pollster::block_on(validation.pop());
    let internal = pollster::block_on(internal.pop());
    // Driver compiles without a warm shader cache take seconds (NVIDIA on
    // Linux); a log line per slow compile shows where a first start waits.
    let elapsed = started.elapsed();
    // Under a compile limit every creation's end is logged too, so a start
    // without an end means it never returned (WFQ2).
    if elapsed >= std::time::Duration::from_millis(250) || compile_limited() {
        log::info!(
            "GPU {what} took {:.2} s (ended +{:.2} s since start)",
            elapsed.as_secs_f64(),
            since_start()
        );
    }
    match validation.or(internal) {
        Some(error) => Err(format!("GPU {what} could not be created: {error}")),
        None => Ok(value),
    }
}

/// How many shader-module and pipeline creations may run at once: no limit
/// unless the device's driver needs one (`device_start::compile_limit`) or
/// `RAWTONIC_GPU_COMPILE_CONCURRENCY=N` sets one (it wins; 0 = no limit).
/// G76/WMEM: AMD's Windows Vulkan driver committed 25–30 GB of private memory
/// while our start compiled several pipelines at once on a Radeon 680M; one
/// at a time it stayed at about 8 GB during the first compile and fell to
/// 2 GB after, and the first display variant took as long (66.7 against
/// 68.9 s).
struct CompileLimit {
    /// Running creations and the limit.
    state: Mutex<(usize, Option<usize>)>,
    freed: std::sync::Condvar,
}

static COMPILE_LIMIT: CompileLimit = CompileLimit {
    state: Mutex::new((0, None)),
    freed: std::sync::Condvar::new(),
};

fn env_compile_limit() -> Option<Option<usize>> {
    let n = std::env::var("RAWTONIC_GPU_COMPILE_CONCURRENCY")
        .ok()?
        .trim()
        .parse::<usize>()
        .ok()?;
    Some((n > 0).then_some(n))
}

/// Whether this process's GPU must get short submissions: on Windows one
/// submission of more than about 2 s loses the device (the watchdog,
/// TdrDelay), and a lost device froze the multi view for good (DVL1). A
/// 2048-pixel tile's passes run about 0.5 s on a Radeon 680M with large
/// recipes, several times that beside the next photo's decode; a
/// [`EXPORT_TILE_SIZE`] tile runs a quarter of it. Set at device start
/// for integrated GPUs (`device_start`); processors made afterwards render
/// in small tiles where the bytes do not change (`render_tile_size`).
/// `RAWTONIC_SHORT_GPU_SUBMISSIONS=0|1` overrides it.
static SHORT_SUBMISSIONS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn set_short_submissions(short: bool) {
    let short = match std::env::var("RAWTONIC_SHORT_GPU_SUBMISSIONS").as_deref() {
        Ok("0") => false,
        Ok("1") => true,
        _ => short,
    };
    if short {
        log::info!("GPU renders run in {EXPORT_TILE_SIZE}-pixel tiles (short submissions)");
    }
    SHORT_SUBMISSIONS.store(short, std::sync::atomic::Ordering::Release);
}

pub fn short_submissions() -> bool {
    SHORT_SUBMISSIONS.load(std::sync::atomic::Ordering::Acquire)
}

/// Sets the limit for the device just started (`None`: no limit); the
/// environment variable overrides it.
pub fn set_compile_limit(limit: Option<usize>) {
    let mut state = COMPILE_LIMIT
        .state
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    #[cfg(test)]
    let limit = limit
        .into_iter()
        .chain(TEST_DRIVER_COMPILE_LIMIT.get().copied())
        .min();
    let limit = env_compile_limit().unwrap_or(limit);
    if let Some(n) = limit {
        log::info!("GPU shader compiles run at most {n} at once");
    }
    state.1 = limit;
    COMPILE_LIMIT.freed.notify_all();
}

// Test contexts share the process-wide limiter. Explicit test limits may
// tighten the driver's limit, and resetting one must leave the driver protected.
#[cfg(test)]
static TEST_DRIVER_COMPILE_LIMIT: std::sync::OnceLock<usize> = std::sync::OnceLock::new();

#[cfg(test)]
fn set_test_driver_compile_limit(info: &wgpu::AdapterInfo) {
    let driver_limit = crate::device_start::compile_limit(info, cfg!(windows));
    if let Some(limit) = driver_limit {
        TEST_DRIVER_COMPILE_LIMIT.get_or_init(|| limit);
    }
    if driver_limit.is_some() || env_compile_limit().is_some() {
        set_compile_limit(driver_limit);
    }
}

/// Compiles waiting for a compile slot (`compile_slot`): an idle compile in
/// a helper process is stopped for them (`idle_compile_child`). An export
/// waiting for the compiles to end counts in `ENDS_AWAITED` instead.
static SLOT_WANTED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Counts in `SLOT_WANTED` while it lives.
struct SlotWanted;

impl SlotWanted {
    fn new() -> Self {
        SLOT_WANTED.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Self
    }
}

impl Drop for SlotWanted {
    fn drop(&mut self) {
        SLOT_WANTED.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Exports waiting for the compiles to end (`wait_for_running_compiles`)
/// without an idle worker compiling their variant: no idle compile starts
/// meanwhile (`background_compile_slot`), and a helper compiling a job no
/// frame or export waits for stops (`IdleCompiles::helper_stops`). One
/// they wait for goes on: the export waits for it to end. WDVL3: after a
/// lost device the shown photo's frame waited for its variant in a helper
/// while two export lanes waited for the compiles to end; the lanes
/// stopped that helper (they counted as compiles wanting the slot), the
/// worker started it again for the frame, 95 times a second, and the
/// exports waited for good.
static ENDS_AWAITED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Counts in `ENDS_AWAITED` while it lives.
struct EndsAwaited;

impl EndsAwaited {
    fn new() -> Self {
        ENDS_AWAITED.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Self
    }
}

impl Drop for EndsAwaited {
    fn drop(&mut self) {
        ENDS_AWAITED.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Whether a compile waits for a compile slot now.
fn slot_wanted() -> bool {
    SLOT_WANTED.load(std::sync::atomic::Ordering::SeqCst) > 0
}

/// Whether an export waits for the compiles to end now (`ENDS_AWAITED`).
fn ends_awaited() -> bool {
    ENDS_AWAITED.load(std::sync::atomic::Ordering::SeqCst) > 0
}

/// A held compile slot; `id` names it in `SLOT_HOLDERS`.
struct CompileSlot {
    id: u64,
}

/// What holds a compile slot and since when, for the log line of a compile
/// that waits long for one (WFQ2: a preview stale for 14 min with the CPU
/// idle and no compile logged — a creation waiting for its slot logs nothing
/// else).
static SLOT_HOLDERS: Mutex<Vec<(u64, String, std::time::Instant)>> = Mutex::new(Vec::new());
static NEXT_SLOT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

impl Drop for CompileSlot {
    fn drop(&mut self) {
        SLOT_HOLDERS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|(id, ..)| *id != self.id);
        let mut state = COMPILE_LIMIT
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        state.0 -= 1;
        COMPILE_LIMIT.freed.notify_all();
    }
}

/// Waits for a compile slot for `what`; every 10 s of waiting it logs what
/// holds the slots.
fn compile_slot(what: &str) -> CompileSlot {
    let started = std::time::Instant::now();
    let mut state = COMPILE_LIMIT
        .state
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    // An idle compile in a helper process gives its slot up for this one.
    let wants = state
        .1
        .is_some_and(|max| state.0 >= max)
        .then(SlotWanted::new);
    while state.1.is_some_and(|max| state.0 >= max) {
        let (next, timeout) = COMPILE_LIMIT
            .freed
            .wait_timeout(state, std::time::Duration::from_secs(10))
            .unwrap_or_else(|e| e.into_inner());
        state = next;
        if timeout.timed_out() && state.1.is_some_and(|max| state.0 >= max) {
            let holders = SLOT_HOLDERS
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .map(|(_, holder, since)| {
                    format!("{holder} (for {:.0} s)", since.elapsed().as_secs_f64())
                })
                .collect::<Vec<_>>()
                .join(", ");
            log::warn!(
                "GPU {what}: waiting {:.0} s for a compile slot, held by: {holders}",
                started.elapsed().as_secs_f64()
            );
        }
    }
    state.0 += 1;
    drop(state);
    drop(wants);
    let id = NEXT_SLOT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    SLOT_HOLDERS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push((id, what.to_string(), std::time::Instant::now()));
    CompileSlot { id }
}

/// Under a compile limit, waits until no shader compile waits or runs (an
/// idle compile, a frame's variant), for work that must not overlap one:
/// an export calls it before it uploads the photo and makes its textures.
/// On the Radeon 680M a display variant's compile commits 4–6 GB of private
/// memory; the Glow 30 export of WGT20 made its textures (1.06 GB of GPU
/// allocations) and then waited 50 s for an idle compile of its variant,
/// 8.3 GB at the peak (G76/WCC8). After the wait its own variant is a
/// pipeline-cache hit when the editor compiled it (`export_display_pipeline`).
/// No wait without a compile limit.
pub fn wait_for_running_compiles(what: &str) {
    if !compile_limited() {
        return;
    }
    let started = std::time::Instant::now();
    let mut state = COMPILE_LIMIT
        .state
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    // An idle compile in a helper process that no frame or export waits
    // for stops for it (`ENDS_AWAITED`), unless the idle worker compiles
    // the variant this export renders with first
    // (`export_of_shown_photo_starts`): then the export waits for that, and
    // the worker stops any other helper itself.
    let awaits_variant = idle_compiles::export_awaits_variant;
    let wants = ((state.0 > 0 || compiles_pending()) && !awaits_variant()).then(EndsAwaited::new);
    // A compile that waits for a slot is not signalled on `freed` while it
    // waits, so this looks again every 250 ms.
    let mut told = started;
    let mut waits = None;
    while state.0 > 0 || compiles_pending() || awaits_variant() {
        waits
            .get_or_insert_with(|| compile_waits::asked_for(true, compile_waits::CompileWait::new));
        state = COMPILE_LIMIT
            .freed
            .wait_timeout(state, std::time::Duration::from_millis(250))
            .unwrap_or_else(|e| e.into_inner())
            .0;
        // A wait that goes on is told (WDVL2: an export waited for good
        // without a line in the log).
        if told.elapsed() >= std::time::Duration::from_secs(10) {
            told = std::time::Instant::now();
            log::warn!(
                "GPU {what}: waiting {:.0} s for shader compiles (slots held {}, compiles pending {}, an idle worker compiles an export's variant {})",
                started.elapsed().as_secs_f64(),
                state.0,
                compiles_pending(),
                awaits_variant()
            );
        }
    }
    drop(state);
    drop(wants);
    drop(waits);
    let waited = started.elapsed();
    if waited >= std::time::Duration::from_millis(250) {
        log::info!(
            "GPU {what} waited {:.1} s for running shader compiles",
            waited.as_secs_f64()
        );
    }
}

/// Starts the shown photo's display variant in the idle helper if needed.
/// Exports under a compile limit wait for it before allocating textures.
pub fn export_of_shown_photo_starts() {
    idle_compiles::export_starts();
}

/// Whether shader compiles run under a limit (AMD's Windows Vulkan driver,
/// `device_start::compile_limit`): there one compile commits 4–6 GB of
/// private memory, so work that allocates much waits for compiles
/// (`wait_for_running_compiles`) or gives its memory back sooner.
pub fn compiles_limited() -> bool {
    compile_limited()
}

/// A compile slot for an idle compile (`idle_compiles`), only while no other
/// heavy compile waits for one or runs: those go first. `None` if one does.
/// `awaited`: an export or a frame waits for the worker's job (its variant).
fn background_compile_slot(what: &str, awaited: bool) -> Option<CompileSlot> {
    let mut state = COMPILE_LIMIT
        .state
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    // Small and tiny creations run beside it (`CompileWeight`).
    let heavy = HEAVY_PENDING.load(std::sync::atomic::Ordering::SeqCst) > 0;
    // Nor while an export waits for the compiles to end (`ENDS_AWAITED`):
    // it stopped the helper of the last one, and a new one started at once
    // took the slot again before the export saw it free. WDVL1: an export
    // retried after a lost device waited for 5 min while the helper
    // restarted 80 times a second. A job an export or a frame waits for
    // starts all the same: the export waiting for the compiles to end waits
    // for it too (WDVL2: with two export lanes, one waited for the compiles
    // and the other for its variant, which no worker then compiled).
    let ends_awaited = !awaited && ends_awaited();
    if heavy || ends_awaited || state.0 > 0 || state.1.is_some_and(|max| state.0 >= max) {
        return None;
    }
    state.0 += 1;
    drop(state);
    let id = NEXT_SLOT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    SLOT_HOLDERS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push((id, what.to_string(), std::time::Instant::now()));
    Some(CompileSlot { id })
}

/// The fold display variants get (`display_variant_ir::fold`), for
/// measuring tools (`examples/compile_probe.rs`): removes the code the
/// module's (already applied) constants rule out; returns how many `if`s it
/// decided.
#[doc(hidden)]
pub fn fold_decided_branches(module: &mut naga::Module) -> usize {
    crate::display_variant_ir::fold(module)
}

/// `display_variant_ir::inlined_size`, for measuring tools
/// (`examples/compile_probe.rs`): the expressions of `main` with every call
/// inlined.
#[doc(hidden)]
pub fn inlined_size(module: &naga::Module) -> usize {
    crate::display_variant_ir::inlined_size(module)
}

/// The source display variants compile (`display_variant_ir::DisplayShader`:
/// shader.wgsl with its display-only reshapes), for measuring tools
/// (`examples/compile_probe.rs`).
#[doc(hidden)]
pub fn display_shader_source(source: &str) -> String {
    crate::display_variant_ir::display_source(source)
}

/// The same with the effects in passes of their own, as display variants
/// compile it under a compile limit (`effect_passes`); `None` when the
/// source has another shape.
#[doc(hidden)]
pub fn display_shader_source_with_effect_passes(source: &str) -> Option<String> {
    crate::display_variant_ir::display_source_with_effect_passes(source)
}

/// The source export variant `features` compiles (`ExportShaders`: the
/// tone arms its bits decide written as decided), for measuring tools
/// (`examples/compile_probe.rs`).
#[doc(hidden)]
pub fn export_shader_source(source: &str, features: usize) -> String {
    crate::display_variant_ir::export_variant_source(
        source,
        [
            features & SHADOWS_V13_FEATURE != 0,
            features & WHITES_V12_FEATURE != 0,
        ],
    )
}

/// Whether a new processor compiles the pipelines a start may need ahead
/// (`START_PREVIEW_FEATURES`, the general and the export pipelines) once the
/// RAW default display variant is ready: not under a compile limit. On the
/// driver that needs one, each of those compiles took about 20 s and
/// committed up to 7 GB of private memory, one after the other for minutes
/// after the first frame, and again at the next start when the app was
/// ended before they reached the pipeline cache (G76/WGT2, Radeon 680M).
/// There they compile when a photo or an export first needs them.
fn compiles_ahead() -> bool {
    COMPILE_LIMIT
        .state
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .1
        .is_none()
}

/// Holds the pipelines compiled ahead back until the first display variant
/// is ready, or until one of them is needed. On a cold NVIDIA driver cache
/// (Linux) the compiles compete for the CPU with each other and with the
/// library: the RAW default variant took 9.1 s beside them, 6.0 s alone (G56).
#[derive(Default)]
struct StartGate {
    /// (open, cancelled)
    open: Mutex<(bool, bool)>,
    opened: std::sync::Condvar,
}

impl StartGate {
    fn open(&self) {
        let mut open = self.open.lock().unwrap_or_else(|e| e.into_inner());
        if !open.0 {
            open.0 = true;
            self.opened.notify_all();
        }
    }

    /// Ends a wait without opening: its compile is never needed (the
    /// owner of a pipeline with its own gate was dropped).
    fn cancel(&self) {
        let mut open = self.open.lock().unwrap_or_else(|e| e.into_inner());
        open.1 = true;
        self.opened.notify_all();
    }

    /// Whether the gate is open now.
    fn is_open(&self) -> bool {
        self.open.lock().unwrap_or_else(|e| e.into_inner()).0
    }

    /// Whether the gate opened (false: cancelled first).
    fn wait(&self) -> bool {
        let mut open = self.open.lock().unwrap_or_else(|e| e.into_inner());
        while !open.0 && !open.1 {
            open = self.opened.wait(open).unwrap_or_else(|e| e.into_inner());
        }
        open.0
    }
}

/// A pipeline compiled on its own thread once `gate` opens. `wait` opens the
/// gate and blocks until the pipeline is done (or failed); `get` only looks.
struct BackgroundPipeline {
    cell: Arc<std::sync::OnceLock<Result<wgpu::ComputePipeline, String>>>,
    gate: Arc<StartGate>,
}

impl BackgroundPipeline {
    fn compile(
        device: &wgpu::Device,
        gate: &Arc<StartGate>,
        create: impl FnOnce(&wgpu::Device) -> Result<wgpu::ComputePipeline, String> + Send + 'static,
    ) -> Self {
        let cell = Arc::new(std::sync::OnceLock::new());
        let result = Arc::clone(&cell);
        let device = device.clone();
        let start = Arc::clone(gate);
        spawn_device_thread("pipeline-compile", move || {
            if !start.wait() {
                return;
            }
            let created = create(&device);
            if let Err(error) = &created {
                log::error!("{error}");
            }
            let _ = result.set(created);
        });
        Self {
            cell,
            gate: Arc::clone(gate),
        }
    }

    fn wait(&self) -> Result<&wgpu::ComputePipeline, String> {
        self.gate.open();
        let missing = self.cell.get().is_none();
        let _waits = missing.then(compile_waits::CompileWait::new);
        self.cell.wait().as_ref().map_err(Clone::clone)
    }

    fn get(&self) -> Option<Result<&wgpu::ComputePipeline, String>> {
        self.cell
            .get()
            .map(|result| result.as_ref().map_err(Clone::clone))
    }
}

/// A processor dropped before its gate opened (an export processor released
/// under memory pressure, or one under a compile limit whose general
/// pipelines were never needed) ends the compile threads still waiting,
/// instead of leaving them holding the device.
impl Drop for BackgroundPipeline {
    fn drop(&mut self) {
        self.gate.cancel();
    }
}

/// Compiles display variant `features` on its own thread, once `gate`
/// opens if one is given. The RAW default variant opens `start_gate` when it
/// settles and logs its start and end (the first frame of a cold start
/// waits for it).
#[allow(clippy::too_many_arguments)]
fn spawn_preview_compile(
    device: Arc<wgpu::Device>,
    shader: wgpu::ShaderModule,
    display: Arc<DisplayShader>,
    layout: wgpu::PipelineLayout,
    features: usize,
    pipelines: Arc<VariantTable<std::sync::OnceLock<wgpu::ComputePipeline>>>,
    failed: Arc<VariantTable<std::sync::atomic::AtomicBool>>,
    gate: Option<Arc<StartGate>>,
    start_gate: &Arc<StartGate>,
) {
    let first = features == RAW_DEFAULT_PREVIEW_FEATURES;
    let opens = first.then(|| Arc::clone(start_gate));
    spawn_device_thread("pipeline-compile", move || {
        if let Some(gate) = gate
            && !gate.wait()
        {
            return;
        }
        let started = std::time::Instant::now();
        if first {
            log::info!(
                "GPU first display variant {features}: compile started (+{:.2} s since start)",
                since_start()
            );
        }
        // The general pipeline was validated at construction and
        // stays in use if this variant cannot be created.
        match create_preview_pipeline(
            &device,
            &shader,
            Some(&display),
            &layout,
            features,
            true,
            true,
            false,
            false,
        ) {
            Ok(pipeline) => {
                let _ = pipelines[features].set(pipeline);
            }
            Err(error) => {
                log::error!(
                    "Specialized preview variant {features} unavailable; using the general shader: {error}"
                );
                failed[features].store(true, std::sync::atomic::Ordering::Release);
            }
        }
        if first {
            log::info!(
                "GPU first display variant {features}: compile ended after {:.2} s (+{:.2} s since start)",
                started.elapsed().as_secs_f64(),
                since_start()
            );
            first_display_variant_settled();
        }
        if let Some(gate) = opens {
            gate.open();
        }
    });
}

fn create_shader(
    device: &wgpu::Device,
    label: &str,
    source: &str,
) -> Result<wgpu::ShaderModule, String> {
    validated(
        device,
        &format!("shader '{label}'"),
        CompileWeight::Tiny,
        || {
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source: wgpu::ShaderSource::Wgsl(source.into()),
            })
        },
    )
}

/// Creates a pipeline through the device's pipeline cache when the app
/// registered one (`pipeline_cache::open`), and writes the cache soon after.
/// An idle compile a helper process ran takes its pipeline through the
/// cache that process left (`idle_compile_child`) instead of the device's.
/// The detail pass of `GpuProcessor::detail_pipeline_slot`'s `slot`, or
/// `None` (logged) if it failed.
fn compile_detail_pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    layout: &wgpu::PipelineLayout,
    slot: usize,
) -> Option<wgpu::ComputePipeline> {
    let ca = slot >= DETAIL_CA_SLOT;
    let v12 = slot % DETAIL_CA_SLOT >= DETAIL_V12_SLOT;
    let code = slot % DETAIL_V12_SLOT;
    let sharpen_v7 = code == 1 || code >= 3;
    let sharpen_v8 = code == 2 || code == 4;
    let mask_view = code >= 3;
    let created = create_compute_pipeline(
        device,
        &wgpu::ComputePipelineDescriptor {
            label: Some("Detail cache"),
            layout: Some(layout),
            module: shader,
            entry_point: Some("detail_main"),
            compilation_options: wgpu::PipelineCompilationOptions {
                constants: &[
                    ("SHARPEN_V7", if sharpen_v7 { 1.0 } else { 0.0 }),
                    ("SHARPEN_V8", if sharpen_v8 { 1.0 } else { 0.0 }),
                    ("SHARPEN_VIEW", if mask_view { 1.0 } else { 0.0 }),
                    ("COLOR_NR_V12", if v12 { 1.0 } else { 0.0 }),
                    ("CA_SUBPIXEL", if ca { 1.0 } else { 0.0 }),
                ],
                ..Default::default()
            },
            cache: None,
        },
        CompileWeight::Small,
    );
    if let Err(error) = &created {
        log::error!("Detail cache unavailable; computing it per frame: {error}");
    }
    created.ok()
}

fn create_compute_pipeline(
    device: &wgpu::Device,
    descriptor: &wgpu::ComputePipelineDescriptor,
    weight: CompileWeight,
) -> Result<wgpu::ComputePipeline, String> {
    let label = descriptor.label.unwrap_or("compute");
    if let Some(helper) = idle_compile_child::HELPER_CACHE.with(|cache| cache.borrow().clone()) {
        return validated(device, &format!("pipeline '{label}'"), weight, || {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                cache: Some(&helper),
                ..descriptor.clone()
            })
        });
    }
    let cache = crate::pipeline_cache::for_device(device);
    let created = validated(
        device,
        &format!("pipeline '{label}'"),
        weight,
        || match &cache {
            Some(cache) => device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                cache: Some(&cache.current()),
                ..descriptor.clone()
            }),
            None => device.create_compute_pipeline(descriptor),
        },
    );
    if let Some(cache) = cache {
        cache.save_soon();
        // Beside an idle helper, whose cache then lacks it.
        if weight.here() != CompileWeight::Heavy {
            idle_compile_child::cache_added();
        }
    }
    created
}

/// Whether a processor's RAW default display variant settled (compiled or
/// failed) in this process, or the app gave up on the GPU.
static FIRST_DISPLAY_VARIANT: (Mutex<bool>, std::sync::Condvar) =
    (Mutex::new(false), std::sync::Condvar::new());

/// Marks the first display variant settled: start-up work that waits for it
/// (`wait_for_first_display_variant`) goes on.
pub fn first_display_variant_settled() {
    let (settled, changed) = &FIRST_DISPLAY_VARIANT;
    *settled.lock().unwrap_or_else(|e| e.into_inner()) = true;
    changed.notify_all();
}

/// Waits up to `timeout` until the RAW default display variant settled.
/// Optional start-up work (background library passes, model warm-ups) waits
/// here so that it does not compete with that compile, which a cold first
/// Develop frame waits for (notes: benchmark-results/
/// windows-gpu-vfio-2026-10-30/COLD-START-OPTIONS.md, D). Returns whether
/// it settled.
pub fn wait_for_first_display_variant(timeout: std::time::Duration) -> bool {
    let (settled, changed) = &FIRST_DISPLAY_VARIANT;
    let guard = settled.lock().unwrap_or_else(|e| e.into_inner());
    let (guard, _) = changed
        .wait_timeout_while(guard, timeout, |settled| !*settled)
        .unwrap_or_else(|e| e.into_inner());
    *guard
}

static PROCESS_START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

/// Marks the process start: the start-up log lines (slow compiles, the
/// first display variant) give their time since then.
pub fn mark_process_start() {
    PROCESS_START.get_or_init(std::time::Instant::now);
}

fn since_start() -> f64 {
    PROCESS_START
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_secs_f64()
}

/// One log line naming the adapter the app renders with.
pub fn log_adapter(info: &wgpu::AdapterInfo) {
    log::info!(
        "GPU adapter: {} ({:?}, {:?}), driver {} {}, vendor {:#06x} device {:#06x} (+{:.2} s since start)",
        info.name,
        info.backend,
        info.device_type,
        info.driver,
        info.driver_info,
        info.vendor,
        info.device,
        since_start()
    );
}

/// What the main pass writes: an 8-bit or a 16-bit (Rgba32Float) output, or
/// for several outputs the colour before the output encoding
/// (`DEFER_OUTPUT`, Rgba32Float), which `encode_deferred` encodes per output.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum MainOutput {
    EightBit,
    SixteenBit,
    Deferred,
}

const MAIN_OUTPUTS: usize = 3;

/// The general high-precision pipelines' detail scaling (shader
/// `LEGACY_DETAIL_SCALE`): they render the CPU exports of recipes older
/// than renderVersion 5, which keep the sharpening and noise reduction
/// code 0.1.0-alpha.13 compiled and so their bytes (notes:
/// parity-gaps/G16). Display frames, thumbnails and specialized export
/// variants keep the reduced renders' kernels and noise level.
const LEGACY_DETAIL: (&str, f64) = ("LEGACY_DETAIL_SCALE", 1.0);

impl MainOutput {
    fn index(self) -> usize {
        self as usize
    }

    /// Whether it uses the high-precision shader and layout (Rgba32Float).
    fn high_precision(self) -> bool {
        self != Self::EightBit
    }

    fn constants(self) -> &'static [(&'static str, f64)] {
        match self {
            Self::EightBit => &[],
            Self::SixteenBit => &[("HIGH_PRECISION_OUTPUT", 1.0)],
            Self::Deferred => &[("HIGH_PRECISION_OUTPUT", 1.0), ("DEFER_OUTPUT", 1.0)],
        }
    }
}

/// `encode_deferred`'s bindings: the output tile of `main_entries` (8-bit or
/// high precision), the adjustments, the regions and the deferred colours.
fn encode_bind_group_layout(
    device: &wgpu::Device,
    main_entries: &[wgpu::BindGroupLayoutEntry],
) -> wgpu::BindGroupLayout {
    let mut entries: Vec<_> = main_entries
        .iter()
        .filter(|entry| matches!(entry.binding, 1 | 2 | 16))
        .copied()
        .collect();
    entries.push(wgpu::BindGroupLayoutEntry {
        binding: 25,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: false },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    });
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("Encode Deferred BGL"),
        entries: &entries,
    })
}

#[allow(clippy::too_many_arguments)]
fn create_preview_pipeline(
    device: &wgpu::Device,
    shader_module: &wgpu::ShaderModule,
    display: Option<&DisplayShader>,
    pipeline_layout: &wgpu::PipelineLayout,
    features: usize,
    direct_curves: bool,
    prepared_layers: bool,
    layer_sums: bool,
    deferred: bool,
) -> Result<wgpu::ComputePipeline, String> {
    // The variant in the label tells the slow-compile log lines apart.
    let label = format!("Specialized image processing {features}");
    let constants = variant_constants(
        features,
        direct_curves,
        prepared_layers,
        layer_sums,
        deferred,
    );
    let _small = (display.is_some() && !layer_sums && !deferred && small_display_variant(features))
        .then(SmallVariant::new);
    match display {
        Some(display) => create_display_pipeline(
            device,
            shader_module,
            display,
            pipeline_layout,
            &label,
            &[&constants[..], &display_effect_constants(features)[..]].concat(),
        ),
        None => create_variant_pipeline(device, shader_module, pipeline_layout, &label, &constants),
    }
}

/// A display pipeline from the shader with the code its constants rule out
/// removed (`display_variant_ir`): far less for the driver to compile. Falls
/// back to the whole shader if that module cannot be made.
fn create_display_pipeline(
    device: &wgpu::Device,
    shader_module: &wgpu::ShaderModule,
    display: &DisplayShader,
    pipeline_layout: &wgpu::PipelineLayout,
    label: &str,
    constants: &[(&str, f64)],
) -> Result<wgpu::ComputePipeline, String> {
    // Its variants read glow and halation from the terms pass.
    let with_terms;
    let constants = if display.effect_passes() {
        with_terms = [constants, &effect_passes::MAIN_CONSTANTS[..]].concat();
        &with_terms[..]
    } else {
        constants
    };
    // Under a compile limit its main passes run after the parts of `main`
    // before and in the tone stage (`tone_split`).
    if let Some(split) = display.tone_split() {
        return split.main_pass(
            device,
            display,
            pipeline_layout,
            label,
            constants,
            |constants| {
                compile_variant_module(
                    device,
                    shader_module,
                    display.variant_module(constants),
                    pipeline_layout,
                    label,
                    constants,
                )
            },
        );
    }
    compile_variant_module(
        device,
        shader_module,
        display.variant_module(constants),
        pipeline_layout,
        label,
        constants,
    )
}

/// The pipeline of a variant's folded `module` (`DisplayShader::
/// variant_module`), or of the whole shader with `constants` if that
/// module could not be made.
fn compile_variant_module(
    device: &wgpu::Device,
    shader_module: &wgpu::ShaderModule,
    module: Result<naga::Module, String>,
    pipeline_layout: &wgpu::PipelineLayout,
    label: &str,
    constants: &[(&str, f64)],
) -> Result<wgpu::ComputePipeline, String> {
    let module = match module {
        Ok(module) => module,
        Err(error) => {
            // A main pass of the effect passes has no stand-in: the frame
            // then renders with the general pipeline.
            if constants
                .iter()
                .any(|(name, _)| *name == effect_passes::MAIN_PASS_CONSTANT)
            {
                return Err(format!("{label}: no folded module ({error})"));
            }
            log::warn!("{label}: compiling the whole shader ({error})");
            // shader.wgsl has one switch for the effects (`ENABLE_EFFECTS`).
            let constants: Vec<_> = constants
                .iter()
                .filter(|(name, _)| !display_effect_constants(0).iter().any(|(n, _)| n == name))
                .copied()
                .collect();
            return create_variant_pipeline(
                device,
                shader_module,
                pipeline_layout,
                label,
                &constants,
            );
        }
    };
    // With the variant's pipeline: heavy unless the variant is small
    // (`SMALL_VARIANT`).
    let shader = validated(
        device,
        &format!("shader '{label}'"),
        CompileWeight::Heavy,
        || {
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source: wgpu::ShaderSource::Naga(std::borrow::Cow::Owned(module)),
            })
        },
    )?;
    create_variant_pipeline(device, &shader, pipeline_layout, label, &[])
}

/// The variant that shows the sharpening view for a frame of `features`:
/// with the sharpening and response 7's Masking always in (idle, they change
/// no pixel), so a drag that starts or ends either keeps its variant instead
/// of waiting for another compile.
fn sharpen_view_features(features: usize) -> usize {
    features | 1 | SHARPEN_V7_FEATURE
}

/// The display variant `features` with the sharpening view compiled in
/// (shader `SHARPEN_VIEW`): only frames that show the view use it, so no
/// other frame's or export's code changes.
fn create_sharpen_view_pipeline(
    device: &wgpu::Device,
    shader_module: &wgpu::ShaderModule,
    display: &DisplayShader,
    pipeline_layout: &wgpu::PipelineLayout,
    features: usize,
) -> Result<wgpu::ComputePipeline, String> {
    let label = format!("Sharpening view {features}");
    let mut constants = variant_constants(features, true, true, false, false);
    constants.extend(display_effect_constants(features));
    constants.push(("SHARPEN_VIEW", 1.0));
    constants.push(("CLIPPING_VIEW", 1.0));
    create_display_pipeline(
        device,
        shader_module,
        display,
        pipeline_layout,
        &label,
        &constants,
    )
}

/// The pipeline constants of display variant `features`
/// (`create_preview_pipeline`).
fn variant_constants(
    features: usize,
    direct_curves: bool,
    prepared_layers: bool,
    layer_sums: bool,
    deferred: bool,
) -> Vec<(&'static str, f64)> {
    let mut constants = vec![
        ("DIRECT_CURVES", u8::from(direct_curves) as f64),
        ("PREPARED_LAYERS", u8::from(prepared_layers) as f64),
        ("LAYER_SUMS", u8::from(layer_sums) as f64),
        ("ENABLE_MASKS", ((features >> 3) & 1) as f64),
        ("ENABLE_NOISE_REDUCTION", ((features >> 4) & 1) as f64),
        ("ENABLE_SHARPEN", (features & 1) as f64),
        ("ENABLE_HIGHLIGHTS", ((features >> 1) & 1) as f64),
        ("ENABLE_CURVES", ((features >> 2) & 1) as f64),
        ("ENABLE_TONE", ((features >> 5) & 1) as f64),
        ("ENABLE_RELIGHT", ((features >> 6) & 1) as f64),
        ("NR_REFINED", ((features >> 7) & 1) as f64),
        ("RELIGHT_RANGE2", ((features >> 8) & 1) as f64),
        ("RELIGHT_RANGE3", ((features >> 9) & 1) as f64),
        ("RELIGHT_RANGE4", ((features >> 10) & 1) as f64),
        ("SHARPEN_V7", ((features >> 11) & 1) as f64),
        ("SHARPEN_V8", ((features >> 12) & 1) as f64),
        ("WHITES_V12", ((features >> 13) & 1) as f64),
        ("SHADOWS_V13", ((features >> 14) & 1) as f64),
        ("HIGHLIGHTS_V14", ((features >> 15) & 1) as f64),
        ("VIBRANCE_V2", ((features >> 16) & 1) as f64),
        ("VIBRANCE_V3", ((features >> 34) & 1) as f64),
        ("BLACKS_V16", ((features >> 18) & 1) as f64),
        ("HSL_V2", ((features >> 17) & 1) as f64),
        ("PRESENCE_V3", ((features >> 19) & 1) as f64),
        ("DEHAZE_V2", ((features >> 20) & 1) as f64),
        // shader.wgsl's one switch for the three effects; display variants
        // take each on its own (`display_effect_constants`).
        (
            "ENABLE_EFFECTS",
            u8::from(features & EFFECTS_FEATURES != 0) as f64,
        ),
        ("DEHAZE_V3", ((features >> 22) & 1) as f64),
        ("SHADOWS_V19", ((features >> 26) & 1) as f64),
        ("SHADOWS_V20", ((features >> 27) & 1) as f64),
        ("WHITES_V22", ((features >> 28) & 1) as f64),
        ("ANCHOR_V23", ((features >> 29) & 1) as f64),
        ("BASE_COLOUR", ((features >> 30) & 1) as f64),
        ("HIGHLIGHTS_V24", ((features >> 31) & 1) as f64),
        ("COLOR_NR_V12", ((features >> 32) & 1) as f64),
        ("PATH_TO_WHITE", ((features >> 33) & 1) as f64),
        ("EDGE_LEVEL_V25", ((features >> 35) & 1) as f64),
        ("SHADOWS_EXPOSURE_V26", ((features >> 36) & 1) as f64),
        ("SCENE_LOOK_FIRST", ((features >> 37) & 1) as f64),
        ("CA_SUBPIXEL", ((features >> 38) & 1) as f64),
        ("SHADOWS_V27", ((features >> 39) & 1) as f64),
        ("SHADOWS_V28", ((features >> 40) & 1) as f64),
        ("STRUCTURE_V4", ((features >> 41) & 1) as f64),
        ("CLARITY_LOWER", ((features >> 42) & 1) as f64),
        ("WHITES_BLACKS_V29", ((features >> 43) & 1) as f64),
        ("HLSH_V30", ((features >> 44) & 1) as f64),
    ];
    if deferred {
        constants.push(("DEFER_OUTPUT", 1.0));
    }
    // The targeted adjustment's mixer and B&W probes: display variants only
    // (prepared layers mark them; exports never prepare layers), so export
    // pipelines compile without them and keep their bits.
    if prepared_layers {
        constants.push(("MIXER_PROBES", 1.0));
    }
    constants
}

/// The display source's switch for each effect (`display_variant_ir`
/// `with_effects_apart`): shader.wgsl has one for all three, which exports
/// keep, so their pixels stay as they were.
fn display_effect_constants(features: usize) -> [(&'static str, f64); 3] {
    [
        ("ENABLE_GLOW", u8::from(features & GLOW_FEATURE != 0) as f64),
        (
            "ENABLE_HALATION",
            u8::from(features & HALATION_FEATURE != 0) as f64,
        ),
        (
            "ENABLE_GRAIN",
            u8::from(features & GRAIN_FEATURE != 0) as f64,
        ),
    ]
}

fn create_variant_pipeline(
    device: &wgpu::Device,
    shader_module: &wgpu::ShaderModule,
    pipeline_layout: &wgpu::PipelineLayout,
    label: &str,
    constants: &[(&str, f64)],
) -> Result<wgpu::ComputePipeline, String> {
    create_compute_pipeline(
        device,
        &wgpu::ComputePipelineDescriptor {
            label: Some(label),
            layout: Some(pipeline_layout),
            module: shader_module,
            entry_point: Some("main"),
            compilation_options: wgpu::PipelineCompilationOptions {
                constants,
                ..Default::default()
            },
            cache: None,
        },
        CompileWeight::Heavy,
    )
}

const FLARE_MAP_SIZE: u32 = 512;

/// The shader's `lut_shaper` buffer: the curve's entry count (0: no
/// shaper), its domain's minima and maxima, the table domain's, then the
/// entries (`lut::Shaper`).
fn lut_shaper_data(shaper: Option<&crate::lut::Shaper>) -> Vec<[f32; 4]> {
    let Some(shaper) = shaper else {
        return vec![[0.0; 4]; 5];
    };
    let rgb = |v: [f32; 3]| [v[0], v[1], v[2], 0.0];
    let mut data = vec![
        [shaper.size as f32, 0.0, 0.0, 0.0],
        rgb(shaper.domain.0),
        rgb(shaper.domain.1),
        rgb(shaper.table_domain.0),
        rgb(shaper.table_domain.1),
    ];
    data.extend(
        shaper
            .data
            .as_chunks::<3>()
            .0
            .iter()
            .map(|&entry| rgb(entry)),
    );
    data
}

/// shader.wgsl `analytics_output`.
const ANALYTICS_OUTPUT_BINDING: u32 = 28;

/// shader.wgsl's `edge_gate_texture` (`edge_gate`).
const EDGE_GATE_BINDING: u32 = 42;
const TEXTURE_LEVELS_BINDING: u32 = 43;
/// shader.wgsl's `clarity_lower_texture` (`clarity_lower`).
const CLARITY_LOWER_BINDING: u32 = 44;

fn storage_entry(binding: u32, read_only: bool) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

/// A display sample (0–255, encoded in `space`) as sRGB display values, the
/// encoding the develop tools work in (curves, colour ranges); colours
/// outside sRGB clip.
fn display_to_srgb(
    space: rawtonic_engine::output_color_space::OutputColorSpace,
    rgb: [f64; 3],
) -> [f64; 3] {
    use rawtonic_engine::output_color_space::OutputColorSpace;
    if space == OutputColorSpace::Srgb {
        return rgb;
    }
    let transfer = space.transfer();
    let linear = rgb.map(|v| transfer.to_linear(v / 255.0));
    let m = space.to_linear_srgb();
    std::array::from_fn(|r| {
        let v = (0..3)
            .map(|c| m[r][c] * linear[c])
            .sum::<f64>()
            .clamp(0.0, 1.0);
        OutputColorSpace::Srgb.transfer().from_linear(v) * 255.0
    })
}

/// Larger frames (a zoomed full-resolution window) use the per-layer loop.
const LAYER_SUMS_BYTES: u64 = 256 << 20;

/// The layer sums of the display frames and what they were computed from.
#[derive(Default)]
struct LayerSumsCache {
    buffer: Option<wgpu::Buffer>,
    /// The plan of `buffer` and the frame size; empty when the masks changed.
    key: Vec<u8>,
    /// The layer `buffer` leaves out.
    exclude: Option<usize>,
    /// The previous display frame's summed layers, if its masks were unchanged.
    previous: Option<SummedLayers>,
}

/// Renders run in tiles of this size (photo pixels, aligned to the photo's
/// origin); each tile's blurs cover the tile and `TILE_OVERLAP` around it.
const TILE_SIZE: u32 = 2048;

/// The tile size of renders on processors for exports only
/// ([`GpuProcessor::for_exports`]) whose blurs have their whole radius at
/// tile seams (`PreparedAdjustments::whole_blur_radius`, `renderVersion` 2
/// on): a tile's float textures, blurs and readbacks (about 0.55 GB at
/// [`TILE_SIZE`] for a large photo, committed at its first tile) take about
/// a third. The bytes are those of [`TILE_SIZE`] tiles: those renders read
/// beyond each tile in photo coordinates, and the 8-bit dither, keyed on
/// the tile's, is shifted to the [`TILE_SIZE`] grid (`dither_shift`).
/// Recipes of `renderVersion` 1 clamp their large blur at each tile's
/// overlap, so they keep [`TILE_SIZE`] tiles. Time within 1 % (notes:
/// benchmark-results/mem12-2026-11-17).
/// A divisor of [`TILE_SIZE`], so windows planned in [`TILE_SIZE`] steps
/// (`plan_render_windows`) stay on tile boundaries.
const EXPORT_TILE_SIZE: u32 = 1024;

const TILE_OVERLAP: u32 = 128;

/// Keep only the part of a region's blur textures the main pass reads.
/// The input window, horizontal blur rows and dither keep their original
/// extent. Level-field Clarity and multi-scale Structure read at the pixel.
/// The other rings reach 30 px (lowered Whites), 2 × scale (edge level)
/// and 4 px (luminance noise). The legacy colour grid reaches up to
/// 2 × 8 × 2 × 2^0.4 px with Smoothness at maximum. Round up to groups
/// of 16. Keep the full border for other kernels and block starts.
fn region_overlap(adjustments: &AllAdjustments, scale: f32, block_shift: u32) -> u32 {
    let g = &adjustments.global;
    if block_shift != 0
        || !ClarityVersion::from_uniform(g.clarity_version).level_field()
        || !StructureVersion::from_uniform(g.structure_version).multi_scale()
        || large_blur_colour(adjustments)
        || scale > 16.0
    {
        TILE_OVERLAP
    } else if g.color_noise[0] <= 0.5 {
        48
    } else {
        32
    }
}

impl GpuProcessor {
    /// Whether this processor was made on `context`'s device.
    pub fn uses(&self, context: &GpuContext) -> bool {
        Arc::ptr_eq(&self.context.device, &context.device)
    }

    pub fn new(context: GpuContext, max_width: u32, max_height: u32) -> Result<Self, String> {
        Self::with_shader_source(
            context,
            max_width,
            max_height,
            include_str!("shaders/shader.wgsl"),
            true,
            false,
        )
    }

    /// Compiles display variant `features` on this thread the way display
    /// frames get it (`create_display_pipeline`: this processor's device,
    /// layout and pipeline cache), for measuring tools
    /// (`examples/compile_probe.rs`); the pipeline is not kept.
    #[doc(hidden)]
    pub fn compile_display_variant(&self, features: usize) -> Result<(), String> {
        create_preview_pipeline(
            &self.context.device,
            &self.preview_shader,
            Some(&self.display_shader),
            &self.preview_layout,
            features,
            true,
            true,
            false,
            false,
        )
        .map(|_| ())
    }

    /// A processor for exports only (CPU readback): `new` without the
    /// display variants compiled ahead, which exports never use. A display
    /// render on it still compiles its variant on first use.
    pub fn for_exports(
        context: GpuContext,
        max_width: u32,
        max_height: u32,
    ) -> Result<Self, String> {
        Self::with_shader_source(
            context,
            max_width,
            max_height,
            include_str!("shaders/shader.wgsl"),
            false,
            true,
        )
    }

    /// `new` with the image-processing WGSL supplied by the caller, so tests can
    /// prove that an invalid shader fails construction instead of rendering black.
    fn with_shader_source(
        context: GpuContext,
        max_width: u32,
        max_height: u32,
        shader_source: &str,
        display_variants: bool,
        small_export_tiles: bool,
    ) -> Result<Self, String> {
        #[cfg(all(target_os = "linux", feature = "test-support"))]
        let test_compiles = test_compiles::Processor::begin();
        let device = &context.device;
        const MAX_MASK_BINDINGS: u32 = 1;

        let shader_module = create_shader(device, "Image Processing Shader", shader_source)?;
        // Under a compile limit glow and halation render through a terms
        // pass (`effect_passes`); fixed for the processor, whose layouts
        // carry the terms' bindings.
        let passes = effect_passes::here();
        // The 8-bit display source with the passes: the terms pass and the
        // finish pass into the 8-bit tile compile from it.
        let pass_shader = passes
            .then(|| {
                // Under a compile limit the tone proxy's probes render with
                // the display variants too (`probe_variant`).
                DisplayShader::with_passes_and_probes(
                    shader_source,
                    tone_split::here(),
                    compile_limited(),
                )
            })
            .filter(|shader| shader.effect_passes());

        let mut bind_group_layout_entries = vec![
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::StorageTexture {
                    access: wgpu::StorageTextureAccess::WriteOnly,
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    view_dimension: wgpu::TextureViewDimension::D2,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
        ];

        bind_group_layout_entries.push(wgpu::BindGroupLayoutEntry {
            binding: 3,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2Array,
                multisampled: false,
            },
            count: None,
        });

        bind_group_layout_entries.push(wgpu::BindGroupLayoutEntry {
            binding: 3 + MAX_MASK_BINDINGS,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D3,
                multisampled: false,
            },
            count: None,
        });
        bind_group_layout_entries.push(wgpu::BindGroupLayoutEntry {
            binding: 4 + MAX_MASK_BINDINGS,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::NonFiltering),
            count: None,
        });

        bind_group_layout_entries.push(wgpu::BindGroupLayoutEntry {
            binding: 5 + MAX_MASK_BINDINGS,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        });
        bind_group_layout_entries.push(wgpu::BindGroupLayoutEntry {
            binding: 6 + MAX_MASK_BINDINGS,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        });
        bind_group_layout_entries.push(wgpu::BindGroupLayoutEntry {
            binding: 7 + MAX_MASK_BINDINGS,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        });
        bind_group_layout_entries.push(wgpu::BindGroupLayoutEntry {
            binding: 8 + MAX_MASK_BINDINGS,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        });
        bind_group_layout_entries.push(wgpu::BindGroupLayoutEntry {
            binding: 17,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        });
        bind_group_layout_entries.push(wgpu::BindGroupLayoutEntry {
            binding: 18,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        });
        bind_group_layout_entries.push(wgpu::BindGroupLayoutEntry {
            binding: 19,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        });
        bind_group_layout_entries.push(wgpu::BindGroupLayoutEntry {
            binding: 20,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        });
        bind_group_layout_entries.push(wgpu::BindGroupLayoutEntry {
            binding: 21,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        });
        for binding in [22, 23, EDGE_GATE_BINDING, CLARITY_LOWER_BINDING] {
            bind_group_layout_entries.push(wgpu::BindGroupLayoutEntry {
                binding,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            });
        }
        bind_group_layout_entries.push(wgpu::BindGroupLayoutEntry {
            binding: TEXTURE_LEVELS_BINDING,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2Array,
                multisampled: false,
            },
            count: None,
        });

        bind_group_layout_entries.push(wgpu::BindGroupLayoutEntry {
            binding: 9 + MAX_MASK_BINDINGS,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        });
        bind_group_layout_entries.push(wgpu::BindGroupLayoutEntry {
            binding: 10 + MAX_MASK_BINDINGS,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            count: None,
        });

        bind_group_layout_entries.push(wgpu::BindGroupLayoutEntry {
            binding: 12,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only: true },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        });
        bind_group_layout_entries.push(wgpu::BindGroupLayoutEntry {
            binding: 13,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only: true },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        });

        bind_group_layout_entries.push(wgpu::BindGroupLayoutEntry {
            binding: 16,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only: true },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        });
        bind_group_layout_entries.push(wgpu::BindGroupLayoutEntry {
            binding: 14,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        });

        bind_group_layout_entries.push(storage_entry(24, true));
        bind_group_layout_entries.push(storage_entry(26, true));
        bind_group_layout_entries.push(storage_entry(27, true));
        // The passes' own layouts take the main pass's entries as they are
        // here; the main pass's get the terms it reads.
        let pass_entries = bind_group_layout_entries.clone();
        if let Some(pass_shader) = &pass_shader {
            bind_group_layout_entries.extend(effect_passes::main_pass_entries());
            if pass_shader.tone_split().is_some() {
                bind_group_layout_entries.extend(tone_split::layout_entries());
            }
        }

        // `main` alone writes `analytics_output` (the detail pass does not).
        let with_analytics_output = |entries: &[wgpu::BindGroupLayoutEntry], format| {
            let mut entries = entries.to_vec();
            entries.push(wgpu::BindGroupLayoutEntry {
                binding: ANALYTICS_OUTPUT_BINDING,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::StorageTexture {
                    access: wgpu::StorageTextureAccess::WriteOnly,
                    format,
                    view_dimension: wgpu::TextureViewDimension::D2,
                },
                count: None,
            });
            entries
        };
        let main_entries =
            with_analytics_output(&bind_group_layout_entries, wgpu::TextureFormat::Rgba8Unorm);
        // A driver with fewer texture units would leave every pipeline on
        // this layout invalid and develop nothing (GL16): say why instead.
        let textures = sampled_textures(&main_entries);
        // The device start refuses adapters with fewer than this layout's
        // most (with the effect passes, which every app processor has).
        debug_assert!(
            textures <= crate::device_start::PROCESSING_SAMPLED_TEXTURES,
            "the main layout binds {textures} sampled textures; raise PROCESSING_SAMPLED_TEXTURES"
        );
        if textures > context.limits.max_sampled_textures_per_shader_stage {
            return Err(format!(
                "The graphics driver offers {} textures per shader; Rawtonic's processing needs {textures}",
                context.limits.max_sampled_textures_per_shader_stage
            ));
        }
        let main_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Main BGL"),
            entries: &main_entries,
        });
        let encode_bgl = encode_bind_group_layout(device, &bind_group_layout_entries);
        // The detail pass writes the cache that the main pass reads.
        let mut detail_entries = bind_group_layout_entries.clone();
        detail_entries.push(wgpu::BindGroupLayoutEntry {
            binding: 15,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::StorageTexture {
                access: wgpu::StorageTextureAccess::WriteOnly,
                format: wgpu::TextureFormat::Rgba32Float,
                view_dimension: wgpu::TextureViewDimension::D2,
            },
            count: None,
        });
        let detail_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Detail BGL"),
            entries: &detail_entries,
        });
        let detail_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Detail Pipeline Layout"),
            bind_group_layouts: &[Some(&detail_bgl)],
            immediate_size: 0,
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Pipeline Layout"),
            bind_group_layouts: &[Some(&main_bgl)],
            immediate_size: 0,
        });
        bind_group_layout_entries[1].ty = wgpu::BindingType::StorageTexture {
            access: wgpu::StorageTextureAccess::WriteOnly,
            format: wgpu::TextureFormat::Rgba32Float,
            view_dimension: wgpu::TextureViewDimension::D2,
        };
        // The high-precision shader declares every 8-bit storage texture as
        // Rgba32Float (`high_precision_shader_source`).
        let high_precision_bgl =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("High Precision Main BGL"),
                entries: &with_analytics_output(
                    &bind_group_layout_entries,
                    wgpu::TextureFormat::Rgba32Float,
                ),
            });
        let high_precision_encode_bgl =
            encode_bind_group_layout(device, &bind_group_layout_entries);
        let high_precision_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("High Precision Pipeline Layout"),
                bind_group_layouts: &[Some(&high_precision_bgl)],
                immediate_size: 0,
            });
        let high_precision_source = high_precision_shader_source(shader_source).replace(
            "override HIGH_PRECISION_OUTPUT: u32 = 0u;",
            "override HIGH_PRECISION_OUTPUT: u32 = 1u;",
        );
        let high_precision_shader = create_shader(
            device,
            "High Precision Image Processing Shader",
            &high_precision_source,
        )?;
        let export_shaders = ExportShaders::new(shader_source, &high_precision_source);
        // Display variants: under a compile limit main passes of the effect
        // passes (`effect_passes`), compiled from the display source with
        // the passes; elsewhere as before.
        let display_shader = match &pass_shader {
            Some(pass_shader) => Arc::clone(pass_shader),
            None => DisplayShader::new(shader_source),
        };
        let effect_passes = pass_shader.map(|pass_shader| {
            Arc::new(effect_passes::EffectPasses::new(
                device,
                &pass_entries,
                pass_shader,
                DisplayShader::with_passes(&high_precision_source, tone_split::here()),
            ))
        });

        // A cold first start waits for the RAW default display variant
        // (seconds on NVIDIA without its shader cache): it compiles before
        // every other pipeline of the processor, which the start gate holds
        // back until it is ready (notes: benchmark-results/
        // windows-gpu-vfio-2026-10-30/COLD-START-OPTIONS.md, B2/D).
        let start_gate = Arc::new(StartGate::default());
        let ahead = compiles_ahead();
        if !ahead && display_variants {
            log::info!(
                "GPU pipelines after the first display variant compile when first needed (compile limit)"
            );
        }
        // Without compiles ahead each background pipeline has its own gate,
        // opened only when a render waits for it.
        let background_gate = || {
            if ahead {
                Arc::clone(&start_gate)
            } else {
                Arc::new(StartGate::default())
            }
        };
        // Display variants compile on demand off the render worker; the
        // common ones start with the processor (see the end of `new`).
        let preview_pipelines: Arc<VariantTable<std::sync::OnceLock<wgpu::ComputePipeline>>> =
            Arc::new(variant_table());
        let preview_failed: Arc<VariantTable<std::sync::atomic::AtomicBool>> =
            Arc::new(variant_table());
        let preview_compilation: Arc<VariantTable<std::sync::OnceLock<()>>> =
            Arc::new(variant_table());
        if display_variants {
            preview_compilation[RAW_DEFAULT_PREVIEW_FEATURES].get_or_init(|| {
                spawn_preview_compile(
                    Arc::clone(device),
                    shader_module.clone(),
                    Arc::clone(&display_shader),
                    pipeline_layout.clone(),
                    RAW_DEFAULT_PREVIEW_FEATURES,
                    Arc::clone(&preview_pipelines),
                    Arc::clone(&preview_failed),
                    None,
                    &start_gate,
                )
            });
        }

        let blur_shader_module =
            create_shader(device, "Blur Shader", include_str!("shaders/blur.wgsl"))?;

        let blur_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Blur BGL"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::StorageTexture {
                        access: wgpu::StorageTextureAccess::WriteOnly,
                        format: wgpu::TextureFormat::Rgba16Float,
                        view_dimension: wgpu::TextureViewDimension::D2,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });

        let blur_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Blur Pipeline Layout"),
            bind_group_layouts: &[Some(&blur_bgl)],
            immediate_size: 0,
        });

        let blur_pipeline = |entry| {
            create_compute_pipeline(
                device,
                &wgpu::ComputePipelineDescriptor {
                    label: Some(entry),
                    layout: Some(&blur_pipeline_layout),
                    module: &blur_shader_module,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    cache: None,
                },
                CompileWeight::Tiny,
            )
        };
        let h_blur_pipeline = blur_pipeline("horizontal_blur")?;
        let v_blur_pipeline = blur_pipeline("vertical_blur")?;
        let colour_grid = [
            blur_pipeline("reduce_colour")?,
            blur_pipeline("grid_horizontal")?,
            blur_pipeline("grid_vertical")?,
            blur_pipeline("expand_colour")?,
        ];

        let blur_params_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Blur Params Buffer"),
            size: std::mem::size_of::<BlurParams>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let flare_shader =
            create_shader(device, "Flare Shader", include_str!("shaders/flare.wgsl"))?;

        let flare_bgl_0 = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Flare BGL 0"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::StorageTexture {
                        access: wgpu::StorageTextureAccess::WriteOnly,
                        format: wgpu::TextureFormat::Rgba16Float,
                        view_dimension: wgpu::TextureViewDimension::D2,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let flare_bgl_1 = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Flare BGL 1"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::StorageTexture {
                        access: wgpu::StorageTextureAccess::WriteOnly,
                        format: wgpu::TextureFormat::Rgba16Float,
                        view_dimension: wgpu::TextureViewDimension::D2,
                    },
                    count: None,
                },
            ],
        });

        let flare_threshold_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("Flare Threshold Layout"),
                bind_group_layouts: &[Some(&flare_bgl_0)],
                immediate_size: 0,
            });

        let flare_ghosts_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Flare Ghosts Layout"),
            bind_group_layouts: &[Some(&flare_bgl_0), Some(&flare_bgl_1)],
            immediate_size: 0,
        });

        let flare_threshold_pipeline = create_compute_pipeline(
            device,
            &wgpu::ComputePipelineDescriptor {
                label: Some("Flare Threshold Pipeline"),
                layout: Some(&flare_threshold_layout),
                module: &flare_shader,
                entry_point: Some("threshold_main"),
                compilation_options: Default::default(),
                cache: None,
            },
            CompileWeight::Tiny,
        )?;

        let flare_ghosts_pipeline = create_compute_pipeline(
            device,
            &wgpu::ComputePipelineDescriptor {
                label: Some("Flare Ghosts Pipeline"),
                layout: Some(&flare_ghosts_layout),
                module: &flare_shader,
                entry_point: Some("ghosts_main"),
                compilation_options: Default::default(),
                cache: None,
            },
            CompileWeight::Tiny,
        )?;

        let flare_params_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Flare Params Buffer"),
            size: std::mem::size_of::<FlareParams>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let flare_tex_desc = wgpu::TextureDescriptor {
            label: Some("Flare Tex"),
            size: wgpu::Extent3d {
                width: FLARE_MAP_SIZE,
                height: FLARE_MAP_SIZE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING,
            view_formats: &[],
        };

        let flare_threshold_texture = device.create_texture(&flare_tex_desc);
        let flare_threshold_view = flare_threshold_texture.create_view(&Default::default());
        let flare_ghosts_texture = device.create_texture(&flare_tex_desc);
        let flare_ghosts_view = flare_ghosts_texture.create_view(&Default::default());
        let flare_final_texture = device.create_texture(&flare_tex_desc);
        let flare_final_view = flare_final_texture.create_view(&Default::default());

        let flare_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Flare Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let chroma_pipelines = ChromaPipelines::new(device)
            .inspect_err(|e| log::error!("Colour noise passes failed: {e}"))
            .ok();

        let layer_sums_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Layer sums BGL"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
                storage_entry(1, true),
                storage_entry(2, true),
                storage_entry(3, false),
            ],
        });
        let layer_sums_pipeline = create_compute_pipeline(
            device,
            &wgpu::ComputePipelineDescriptor {
                label: Some("Layer sums"),
                layout: Some(
                    &device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                        label: Some("Layer sums layout"),
                        bind_group_layouts: &[Some(&layer_sums_bgl)],
                        immediate_size: 0,
                    }),
                ),
                module: &create_shader(
                    device,
                    "Layer sums",
                    include_str!("shaders/layer_sums.wgsl"),
                )?,
                entry_point: Some("main"),
                compilation_options: Default::default(),
                cache: None,
            },
            CompileWeight::Tiny,
        )?;
        let layer_sums_off = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Layer sums (none)"),
            size: (LAYER_SUMS_HEADER * 16) as u64,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });

        // The large pipelines compile in parallel on their own threads, so a
        // cold driver cache (NVIDIA/Linux: 16 s for each general pipeline)
        // does not hold the processor back; a render waits only for the
        // pipeline it needs (`BackgroundPipeline::wait`, `preview_pipeline`).
        let main_pipeline = BackgroundPipeline::compile(device, &background_gate(), {
            let module = shader_module.clone();
            let layout = pipeline_layout.clone();
            move |device| {
                create_compute_pipeline(
                    device,
                    &wgpu::ComputePipelineDescriptor {
                        label: Some("Compute Pipeline"),
                        layout: Some(&layout),
                        module: &module,
                        entry_point: Some("main"),
                        compilation_options: wgpu::PipelineCompilationOptions {
                            constants: &[("EDGE_NR", 0.0), ("LUMA_PROFILE", 0.0)],
                            ..Default::default()
                        },
                        cache: None,
                    },
                    CompileWeight::Heavy,
                )
            }
        });

        // CPU-readback exports encode in their own pass (`render_window`).
        let deferred_pipeline = BackgroundPipeline::compile(device, &background_gate(), {
            let module = high_precision_shader.clone();
            let layout = high_precision_pipeline_layout.clone();
            move |device| {
                create_compute_pipeline(
                    device,
                    &wgpu::ComputePipelineDescriptor {
                        label: Some("Compute Pipeline (deferred output)"),
                        layout: Some(&layout),
                        module: &module,
                        entry_point: Some("main"),
                        compilation_options: wgpu::PipelineCompilationOptions {
                            constants: &[
                                ("HIGH_PRECISION_OUTPUT", 1.0),
                                ("DEFER_OUTPUT", 1.0),
                                ("EDGE_NR", 0.0),
                                ("LUMA_PROFILE", 0.0),
                                LEGACY_DETAIL,
                            ],
                            ..Default::default()
                        },
                        cache: None,
                    },
                    CompileWeight::Heavy,
                )
            }
        });

        let adjustments_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Adjustments Buffer"),
            size: std::mem::size_of::<AllAdjustments>() as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let render_regions_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Render Regions Buffer"),
            size: ((MAX_RENDER_REGIONS + 1) * 16) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let prepared_layers_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Prepared preview layers"),
            size: (std::mem::size_of::<PreparedLayer>() * (MAX_MASKS + 1)) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let curve_luts_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Display curve tables"),
            // Mask layers' curve tables, a camera profile's colour tables,
            // the layers' Luminance tables (shader `LUMINANCE_TABLE_BASE`),
            // then the base colour table (`BASE_COLOUR_TABLE_BASE`), written
            // here once.
            size: (BASE_COLOUR_TABLE_OFFSET + crate::base_colour::ENTRIES) as u64 * 16,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: true,
        });
        {
            let mut range = curve_luts_buffer
                .get_mapped_range_mut(BASE_COLOUR_TABLE_OFFSET as u64 * 16..)
                .map_err(|error| format!("Display curve tables: {error:?}"))?;
            range
                .slice(..)
                .copy_from_slice(bytemuck::cast_slice(&crate::base_colour::gpu_table()));
        }
        curve_luts_buffer.unmap();

        let dummy_texture_desc = wgpu::TextureDescriptor {
            label: Some("Dummy Texture"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        };
        let dummy_blur_texture = device.create_texture(&dummy_texture_desc);
        let dummy_blur_view = dummy_blur_texture.create_view(&Default::default());
        let dummy_level_array_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Dummy level array"),
            format: wgpu::TextureFormat::R32Float,
            ..dummy_texture_desc
        });
        let dummy_level_array_view =
            dummy_level_array_texture.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D2Array),
                ..Default::default()
            });
        // `analytics_output` of renders without analytics: 1 x 1, which `main`
        // leaves alone (8-bit and high-precision layouts).
        let no_analytics_output = [
            wgpu::TextureFormat::Rgba8Unorm,
            wgpu::TextureFormat::Rgba32Float,
        ]
        .map(|format| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some("No analytics output"),
                    format,
                    usage: wgpu::TextureUsages::STORAGE_BINDING,
                    ..dummy_texture_desc
                })
                .create_view(&Default::default())
        });

        // No masks: bind a zero-initialized 1×1 array instead of allocating and
        // uploading two full-size empty layers for every slider frame.
        let empty_mask_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Empty mask array"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 2,
            },
            format: wgpu::TextureFormat::R8Unorm,
            ..dummy_texture_desc
        });
        let empty_mask_view = empty_mask_texture.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });

        let dummy_lut_texture = device.create_texture(&wgpu::TextureDescriptor {
            dimension: wgpu::TextureDimension::D3,
            ..dummy_texture_desc
        });
        let dummy_lut_view = dummy_lut_texture.create_view(&Default::default());
        let dummy_lut_sampler = device.create_sampler(&wgpu::SamplerDescriptor::default());
        let no_lut_shaper = create_buffer_init(
            device,
            &wgpu::util::BufferInitDescriptor {
                label: Some("LUT shaper (none)"),
                contents: bytemuck::cast_slice(&lut_shaper_data(None)),
                usage: wgpu::BufferUsages::STORAGE,
            },
        );

        let no_film_grain = create_buffer_init(
            device,
            &wgpu::util::BufferInitDescriptor {
                label: Some("Film grain tile (none)"),
                contents: bytemuck::cast_slice(&[0u32; 4]),
                usage: wgpu::BufferUsages::STORAGE,
            },
        );

        let clamped_tile_width = max_width.min(TILE_SIZE + TILE_OVERLAP * 2);
        let clamped_tile_height = max_height.min(TILE_SIZE + TILE_OVERLAP * 2);

        let clamped_tile_size = wgpu::Extent3d {
            width: clamped_tile_width,
            height: clamped_tile_height,
            depth_or_array_layers: 1,
        };

        let reusable_texture_desc = wgpu::TextureDescriptor {
            label: None,
            size: clamped_tile_size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING,
            view_formats: &[],
        };

        let ping_pong_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Ping Pong Texture"),
            ..reusable_texture_desc
        });
        let ping_pong_view = ping_pong_texture.create_view(&Default::default());

        let tile_output_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Tile Output Texture"),
            size: clamped_tile_size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::STORAGE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let tile_output_texture_view = tile_output_texture.create_view(&Default::default());

        let processor = Self {
            context,
            blur_bgl,
            colour_grid,
            h_blur_pipeline,
            v_blur_pipeline,
            blur_params_buffer,
            clarity_base: Arc::default(),
            edge_gate: Arc::default(),
            clarity_lower: Arc::default(),
            flare_bgl_0,
            flare_bgl_1,
            flare_threshold_pipeline,
            flare_ghosts_pipeline,
            flare_params_buffer,
            flare_threshold_view,
            flare_ghosts_view,
            flare_final_view,
            flare_sampler,
            relight_depth_cache: Mutex::new(None),
            relight_pattern_cache: Mutex::new(None),
            main_bgl,
            main_pipeline,
            start_gate: Arc::clone(&start_gate),
            compiles_ahead: ahead,
            edge_pipelines: Default::default(),
            profile_pipelines: Default::default(),
            long_curve_pipelines: Default::default(),
            range2_pipelines: (0..MAIN_OUTPUTS)
                .map(|_| {
                    std::array::from_fn(|_| (0..TONE_LEVELS).map(|_| Default::default()).collect())
                })
                .collect(),
            mixer_feature_pipelines: MixerFeaturePipelines::new(),
            structure_v4_general_pipelines: variant_table(),
            clarity_lower_general_pipelines: variant_table(),
            curve_table_loaded: Mutex::new(None),
            detail_bgl,
            detail_layout,
            detail_pipeline: Default::default(),
            detail_compilation: Default::default(),
            detail_wanted: Default::default(),
            preview_pipelines,
            preview_compilation,
            preview_failed,
            layer_sum_pipelines: Arc::new(variant_table()),
            layer_sum_compilation: Arc::new(variant_table()),
            idle_compiles: (display_variants && !ahead).then(|| {
                idle_compiles::IdleCompilesOwner(idle_compiles::IdleCompiles::after_first_frame(
                    Arc::clone(&start_gate),
                ))
            }),
            sharpen_view_pipelines: Arc::new(variant_table()),
            sharpen_view_compilation: variant_table(),
            preview_shader: shader_module,
            display_shader,
            export_shaders,
            preview_layout: pipeline_layout,
            export_pipelines: variant_table(),
            high_precision_export_pipelines: variant_table(),
            effect_passes,
            high_precision_shader,
            high_precision_layout: high_precision_pipeline_layout,
            high_precision_bgl,
            high_precision_pipeline: std::sync::OnceLock::new(),
            high_precision_tile: Default::default(),
            deferred_export_pipelines: variant_table(),
            deferred_pipeline,
            deferred_tile: Default::default(),
            export_detail_tile: Default::default(),
            encode_bgls: [encode_bgl, high_precision_encode_bgl],
            encode_pipelines: Default::default(),
            tile_output_size: clamped_tile_size,
            // On a GPU whose submissions must stay short (an integrated
            // GPU, `set_short_submissions`) display renders take the small
            // tiles too.
            small_export_tiles: small_export_tiles || short_submissions(),
            adjustments_buffer,
            render_regions_buffer,
            prepared_layers_buffer,
            curve_luts_buffer,
            curve_lut_cache: Mutex::new(vec![None; MAX_MASKS + 1]),
            luminance_lut_cache: Mutex::new(vec![None; MAX_MASKS + 1]),
            camera_profile_loaded: Mutex::new(None),
            dummy_blur_view,
            dummy_level_array_view,
            empty_mask_view,
            mask_cache: Mutex::new(None),
            layer_sums_pipeline,
            layer_sums_bgl,
            layer_sums_off,
            layer_sums: Mutex::new(None),
            blur_cache: Mutex::new(BlurCache::default()),
            shared_memory: SHARED_MEMORY.load(std::sync::atomic::Ordering::Acquire),
            readback_pool: ReadbackPool::default(),
            chroma_pipelines,
            tone_proxy_downsample: std::sync::OnceLock::new(),
            pauses_for_foreground: false,
            #[cfg(test)]
            tile_pauses: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(test)]
            force_mask_upload: std::sync::atomic::AtomicBool::new(false),
            #[cfg(test)]
            mask_upload_layers: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(test)]
            mask_upload_bytes: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(test)]
            mask_cache_budget: std::sync::atomic::AtomicUsize::new(MASK_CACHE_BYTES),
            #[cfg(test)]
            force_inline_detail: std::sync::atomic::AtomicBool::new(false),
            #[cfg(test)]
            force_fallback_variant: std::sync::atomic::AtomicBool::new(false),
            #[cfg(test)]
            force_general_display: std::sync::atomic::AtomicBool::new(false),
            #[cfg(test)]
            force_full_preparation: std::sync::atomic::AtomicBool::new(false),
            #[cfg(test)]
            force_exact_curves: std::sync::atomic::AtomicBool::new(false),
            #[cfg(test)]
            force_direct_luminance: std::sync::atomic::AtomicBool::new(false),
            #[cfg(test)]
            force_neutral_rgb_curves: std::sync::atomic::AtomicBool::new(false),
            #[cfg(test)]
            luminance_lut_builds: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(test)]
            force_general_pipeline: std::sync::atomic::AtomicBool::new(false),
            #[cfg(test)]
            force_legacy_curves: std::sync::atomic::AtomicBool::new(false),
            #[cfg(test)]
            force_plain_noise_reduction: std::sync::atomic::AtomicBool::new(false),
            #[cfg(test)]
            force_unprepared_layers: std::sync::atomic::AtomicBool::new(false),
            #[cfg(test)]
            force_export_display: std::sync::atomic::AtomicBool::new(false),
            #[cfg(test)]
            unprepared_layer_pipelines: variant_table(),
            #[cfg(test)]
            legacy_curve_pipelines: variant_table(),
            dummy_lut_view,
            dummy_lut_sampler,
            no_lut_shaper,
            film_grain_tile: std::sync::OnceLock::new(),
            symmetric_film_grain_tile: std::sync::OnceLock::new(),
            no_film_grain,
            ping_pong_view,
            tile_output_texture,
            tile_output_texture_view,
            tile_analytics: std::sync::OnceLock::new(),
            no_analytics_output,
            display_targets: Mutex::new(None),
            scope_reducer: std::sync::OnceLock::new(),
            analytics_readback: std::sync::OnceLock::new(),
            display_frame: Mutex::new(None),
            region_margin: Mutex::new(None),
            display_render_state: Mutex::new(None),
            #[cfg(test)]
            force_full_display_render: std::sync::atomic::AtomicBool::new(false),
            #[cfg(test)]
            last_display_render_pixels: std::sync::atomic::AtomicU64::new(0),
            #[cfg(test)]
            layer_sums_enabled: std::sync::atomic::AtomicBool::new(false),
            #[cfg(test)]
            layer_sum_frames: Default::default(),
            #[cfg(all(target_os = "linux", feature = "test-support"))]
            _test_compiles: test_compiles,
        };
        // RAWs open with the default detail settings: that variant compiles
        // first (above), then `START_PREVIEW_FEATURES`.
        // Without them nothing holds the general pipelines back.
        if !display_variants {
            processor.start_gate.open();
            return Ok(processor);
        }
        if ahead {
            for features in START_PREVIEW_FEATURES {
                processor.compile_preview_variant_after_start(features);
            }
        }
        Ok(processor)
    }

    /// Whether this processor has a compiled RAW default display pipeline.
    pub fn first_display_variant_compiled(&self) -> bool {
        self.preview_pipelines[RAW_DEFAULT_PREVIEW_FEATURES]
            .get()
            .is_some()
    }

    /// For a warm-up run (`rawtonic-app --warm-gpu-cache`): whether every
    /// pipeline a start compiles ahead has settled (compiled or failed) —
    /// the RAW default display variant, the variants after it, the general
    /// pipelines and the detail-cache pass, which the first frame starts
    /// (started here once the RAW default variant is done, as that frame
    /// would). Never blocks.
    pub fn start_pipelines_settled(&self) -> bool {
        let settled = |features: usize| {
            self.preview_pipelines[features].get().is_some()
                || self.preview_failed[features].load(std::sync::atomic::Ordering::Acquire)
        };
        if !settled(RAW_DEFAULT_PREVIEW_FEATURES) {
            return false;
        }
        let detail = self.detail_pipeline[0].get().is_some();
        if !detail {
            self.detail_pipeline();
        }
        // Under a compile limit nothing else is compiled ahead
        // (`compiles_ahead`).
        detail
            && (!self.compiles_ahead
                || (START_PREVIEW_FEATURES.into_iter().all(settled)
                    && self.main_pipeline.get().is_some()
                    && self.deferred_pipeline.get().is_some()))
    }

    fn relight_depth_view(
        &self,
        key: [u32; 4],
        retained: Option<&rawtonic_engine::relight::DepthSurface>,
    ) -> Result<RelightDepthViews, String> {
        let mut cache = self
            .relight_depth_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some((cached, view)) = cache.as_ref()
            && *cached == key
        {
            return Ok(view.clone());
        }
        if key == [0; 4] {
            return Ok(RelightDepthViews {
                legacy: self.dummy_blur_view.clone(),
                camera: self.dummy_blur_view.clone(),
                scene: self.dummy_blur_view.clone(),
            });
        }
        let depth = retained.ok_or("Relight render has no retained depth surface")?;
        // Cache derivatives once per analysis. Camera-space projection amplifies
        // half-float inverse-depth errors, so keep its entire surface in f32.
        // A separate unfilterable binding needs no optional GPU format feature
        // and preserves legacy texture filtering exactly.
        let (surface, scene) = rawtonic_engine::relight::surface_textures(depth);
        let camera = depth.camera.is_some();
        let values: Vec<f16> = if camera {
            Vec::new()
        } else {
            surface.as_raw().iter().map(|v| f16::from_f32(*v)).collect()
        };
        let texture = self.context.device.create_texture_with_data(
            &self.context.queue,
            &wgpu::TextureDescriptor {
                label: Some("Relight depth"),
                size: wgpu::Extent3d {
                    width: surface.width(),
                    height: surface.height(),
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: if camera {
                    wgpu::TextureFormat::Rgba32Float
                } else {
                    wgpu::TextureFormat::Rgba16Float
                },
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::MipMajor,
            if camera {
                bytemuck::cast_slice(surface.as_raw())
            } else {
                bytemuck::cast_slice(&values)
            },
        );
        let view = texture.create_view(&Default::default());
        let views = if camera {
            let scene = scene.map_or_else(
                || view.clone(),
                |scene| {
                    self.context
                        .device
                        .create_texture_with_data(
                            &self.context.queue,
                            &wgpu::TextureDescriptor {
                                label: Some("Relight scene surface"),
                                size: wgpu::Extent3d {
                                    width: scene.width(),
                                    height: scene.height(),
                                    depth_or_array_layers: 1,
                                },
                                mip_level_count: 1,
                                sample_count: 1,
                                dimension: wgpu::TextureDimension::D2,
                                format: wgpu::TextureFormat::Rgba32Float,
                                usage: wgpu::TextureUsages::TEXTURE_BINDING
                                    | wgpu::TextureUsages::COPY_DST,
                                view_formats: &[],
                            },
                            wgpu::util::TextureDataOrder::MipMajor,
                            bytemuck::cast_slice(scene.as_raw()),
                        )
                        .create_view(&Default::default())
                },
            );
            // Camera geometry leaves the legacy slot free: a version-five
            // subject (people normals, matte, normal weight) uses it.
            let legacy = depth.subject.as_ref().map_or_else(
                || self.dummy_blur_view.clone(),
                |subject| {
                    let texels: Vec<f16> = (0..subject.height())
                        .flat_map(|y| (0..subject.width()).map(move |x| (x, y)))
                        .flat_map(|(x, y)| {
                            rawtonic_engine::relight::source::decode_texel(subject, x, y)
                        })
                        .map(f16::from_f32)
                        .collect();
                    self.context
                        .device
                        .create_texture_with_data(
                            &self.context.queue,
                            &wgpu::TextureDescriptor {
                                label: Some("Relight subject"),
                                size: wgpu::Extent3d {
                                    width: subject.width(),
                                    height: subject.height(),
                                    depth_or_array_layers: 1,
                                },
                                mip_level_count: 1,
                                sample_count: 1,
                                dimension: wgpu::TextureDimension::D2,
                                format: wgpu::TextureFormat::Rgba16Float,
                                usage: wgpu::TextureUsages::TEXTURE_BINDING
                                    | wgpu::TextureUsages::COPY_DST,
                                view_formats: &[],
                            },
                            wgpu::util::TextureDataOrder::MipMajor,
                            bytemuck::cast_slice(&texels),
                        )
                        .create_view(&Default::default())
                },
            );
            RelightDepthViews {
                legacy,
                camera: view,
                scene,
            }
        } else {
            RelightDepthViews {
                legacy: view,
                camera: self.dummy_blur_view.clone(),
                scene: self.dummy_blur_view.clone(),
            }
        };
        *cache = Some((key, views.clone()));
        Ok(views)
    }

    fn relight_pattern_view(
        &self,
        key: [u32; 2],
        retained: Option<&image::GrayImage>,
    ) -> Result<wgpu::TextureView, String> {
        let mut cache = self
            .relight_pattern_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some((cached, view)) = cache.as_ref()
            && *cached == key
        {
            return Ok(view.clone());
        }
        if key == [0; 2] {
            return Ok(self.dummy_blur_view.clone());
        }
        let atlas = retained.ok_or("Relight render has no retained pattern atlas")?;
        let texture = self.context.device.create_texture_with_data(
            &self.context.queue,
            &wgpu::TextureDescriptor {
                label: Some("Relight patterns"),
                size: wgpu::Extent3d {
                    width: atlas.width(),
                    height: atlas.height(),
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::R8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::MipMajor,
            atlas.as_raw(),
        );
        let view = texture.create_view(&Default::default());
        *cache = Some((key, view.clone()));
        Ok(view)
    }

    fn create_mask_texture(
        &self,
        width: u32,
        height: u32,
        layers: u32,
        wide: bool,
    ) -> wgpu::Texture {
        create_mask_texture(&self.context.device, width, height, layers, wide)
    }

    fn upload_mask_layer(
        &self,
        texture: &wgpu::Texture,
        layer: usize,
        mask: &MaskBitmap,
        wide: bool,
    ) {
        self.upload_mask_rows(texture, layer, mask, 0, mask.height(), wide);
    }

    fn upload_mask_rows(
        &self,
        texture: &wgpu::Texture,
        layer: usize,
        mask: &MaskBitmap,
        first_row: u32,
        rows: u32,
        wide: bool,
    ) {
        let _written = write_mask_rows(
            &self.context.queue,
            texture,
            layer,
            mask,
            first_row,
            rows,
            wide,
        );
        #[cfg(test)]
        {
            self.mask_upload_layers
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.mask_upload_bytes
                .fetch_add(_written, std::sync::atomic::Ordering::Relaxed);
        }
        #[cfg(feature = "performance-profiling")]
        MASK_UPLOAD_COUNTS.with(|counts| {
            let (layers, rows_sum, bytes) = counts.get();
            counts.set((layers + 1, rows_sum + rows as usize, bytes + _written));
        });
    }

    #[cfg(test)]
    fn mask_cache_retained_bytes(&self) -> usize {
        self.mask_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map_or(0, |cache| cache.bytes)
    }

    fn prepare_mask_texture(
        &self,
        width: u32,
        height: u32,
        masks: &[Arc<MaskBitmap>],
        output_to_display: bool,
        force_full_preparation: bool,
    ) -> Result<(wgpu::TextureView, MaskTextureUpdate), String> {
        #[cfg(feature = "performance-profiling")]
        let _span = MaskUploadSpan::start(masks.len());
        let masks = &masks[..masks.len().min(MAX_MASKS)];
        for (index, mask) in masks.iter().enumerate() {
            if mask.dimensions() != (width, height) {
                return Err(format!(
                    "Mask {index} dimensions ({}x{}) do not match render dimensions ({width}x{height}).",
                    mask.width(),
                    mask.height()
                ));
            }
        }

        #[cfg(test)]
        let force_mask_upload = self
            .force_mask_upload
            .load(std::sync::atomic::Ordering::Relaxed);
        #[cfg(not(test))]
        let force_mask_upload = false;

        if masks.is_empty() && !force_full_preparation {
            if output_to_display && !force_mask_upload {
                *self.mask_cache.lock().unwrap_or_else(|e| e.into_inner()) = None;
            }
            // The shared empty view never changes.
            return Ok((
                self.empty_mask_view.clone(),
                MaskTextureUpdate::Reused(Vec::new()),
            ));
        }

        let layer_count = masks.len().max(2);
        // One 16-bit layer makes the whole array half floats; without one the
        // array stays bytes, as before 16-bit masks.
        let wide = masks.iter().any(|mask| mask.wide().is_some());
        let layer_bytes = (width as usize)
            .checked_mul(height as usize)
            .and_then(|texels| texels.checked_mul(if wide { 2 } else { 1 }))
            .ok_or_else(|| "Mask texture dimensions exceed addressable memory.".to_string())?;
        let texture_bytes = layer_bytes
            .checked_mul(layer_count)
            .ok_or_else(|| "Mask texture array exceeds addressable memory.".to_string())?;
        let view_descriptor = wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        };

        // Preserve the old allocation/copy/upload sequence as an independent
        // pixel oracle and a benchmark baseline with identical shader work.
        #[cfg(test)]
        if force_full_preparation || force_mask_upload {
            let mut data = Vec::with_capacity(texture_bytes);
            for mask in masks {
                if wide {
                    let texels = mask.as_raw().len();
                    data.extend_from_slice(bytemuck::cast_slice(&mask_halves(mask, 0..texels)));
                } else {
                    data.extend_from_slice(mask.as_raw());
                }
            }
            data.resize(texture_bytes, 0);
            let texture = self.context.device.create_texture_with_data(
                &self.context.queue,
                &wgpu::TextureDescriptor {
                    label: Some("Uncached Full Mask Texture Array"),
                    size: wgpu::Extent3d {
                        width,
                        height,
                        depth_or_array_layers: layer_count as u32,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: if wide {
                        MASK_WIDE_FORMAT
                    } else {
                        wgpu::TextureFormat::R8Unorm
                    },
                    usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                    view_formats: &[],
                },
                TextureDataOrder::MipMajor,
                &data,
            );
            self.mask_upload_layers
                .fetch_add(layer_count, std::sync::atomic::Ordering::Relaxed);
            self.mask_upload_bytes
                .fetch_add(texture_bytes, std::sync::atomic::Ordering::Relaxed);
            return Ok((
                texture.create_view(&view_descriptor),
                MaskTextureUpdate::Transient,
            ));
        }

        #[cfg(test)]
        let budget = self
            .mask_cache_budget
            .load(std::sync::atomic::Ordering::Relaxed);
        #[cfg(not(test))]
        let budget = MASK_CACHE_BYTES;

        // Readback jobs use transient textures and cannot evict the foreground
        // entry. Oversized display jobs release it before allocating their array.
        if !output_to_display || texture_bytes > budget {
            if output_to_display {
                *self.mask_cache.lock().unwrap_or_else(|e| e.into_inner()) = None;
            }
            let texture = self.create_mask_texture(width, height, layer_count as u32, wide);
            for (index, mask) in masks.iter().enumerate() {
                self.upload_mask_layer(&texture, index, mask, wide);
            }
            return Ok((
                texture.create_view(&view_descriptor),
                MaskTextureUpdate::Transient,
            ));
        }

        let mut cache = self.mask_cache.lock().unwrap_or_else(|e| e.into_inner());
        let matches_geometry = cache.as_ref().is_some_and(|cache| {
            cache.width == width
                && cache.height == height
                && cache.wide == wide
                && cache.masks.len() == masks.len()
        });
        if !matches_geometry {
            // Actual mask count is part of the identity, including 2 -> 1 when
            // allocation depth stays at two: the unused layer must become zero.
            *cache = None;
            let texture = self.create_mask_texture(width, height, layer_count as u32, wide);
            for (index, mask) in masks.iter().enumerate() {
                self.upload_mask_layer(&texture, index, mask, wide);
            }
            let view = texture.create_view(&view_descriptor);
            *cache = Some(MaskTextureCache {
                texture,
                view,
                width,
                height,
                wide,
                masks: masks.to_vec(),
                bytes: texture_bytes,
            });
            let cache = cache.as_ref().unwrap();
            debug_assert!(cache.bytes <= budget);
            return Ok((cache.view.clone(), MaskTextureUpdate::Rebuilt));
        }
        let cache = cache.as_mut().unwrap();
        let mut bands = vec![None; (height as usize).div_ceil(DIRTY_BAND_ROWS)];
        for (index, mask) in masks.iter().enumerate() {
            if Arc::ptr_eq(&cache.masks[index], mask) {
                continue;
            }
            // A brush stroke usually changes a small part of one layer: upload
            // only its rows and report the pixels a display frame must redo.
            if let Some((top, bottom)) =
                add_changed_layer_bands(&cache.masks[index], mask, &mut bands)
            {
                self.upload_mask_rows(&cache.texture, index, mask, top, bottom - top, wide);
            }
            cache.masks[index] = Arc::clone(mask);
        }
        cache.bytes = texture_bytes;
        debug_assert!(cache.bytes <= budget);
        Ok((
            cache.view.clone(),
            MaskTextureUpdate::Reused(merge_dirty_bands(&bands)),
        ))
    }

    /// The layer sums for a display frame (layer_sums.wgsl), or `None` when
    /// the frame uses the per-layer loop. They are computed when the masks
    /// and layer values repeat (a global slider drag) or only one layer's
    /// values changed since the last frame (a slider moving on that layer,
    /// left out of the sums), and reused while they still apply.
    fn layer_sums_buffer(
        &self,
        summed: Option<SummedLayers>,
        width: u32,
        height: u32,
        masks: &wgpu::TextureView,
        masks_unchanged: bool,
    ) -> Option<(wgpu::Buffer, Option<usize>)> {
        let mut cache = self.layer_sums.lock().unwrap_or_else(|e| e.into_inner());
        let cache = cache.get_or_insert_with(LayerSumsCache::default);
        if !masks_unchanged {
            cache.key.clear();
            cache.previous = None;
            return None;
        }
        let previous = std::mem::replace(&mut cache.previous, summed.clone());
        let summed = summed?;
        let key_of = |plan: &LayerSumsPlan| {
            let mut key = bytemuck::cast_slice::<_, u8>(&plan.bits).to_vec();
            key.extend_from_slice(
                &plan
                    .exclude
                    .map_or(u32::MAX, |(k, _)| k as u32)
                    .to_le_bytes(),
            );
            key.extend_from_slice(&[width, height].map(u32::to_le_bytes).concat());
            key.extend_from_slice(bytemuck::cast_slice(&plan.layers));
            key
        };
        let header = |plan: &LayerSumsPlan| {
            let mut header = [[0u32; 4]; LAYER_SUMS_HEADER];
            header[0] = [plan.bits[0], plan.bits[1], 0, width * height];
            header[1] = [width, 0, 0, 0];
            if let Some((layer, values)) = plan.exclude {
                header[1][1] = layer as u32;
                header[1][2] = 1;
                for (row, values) in header[2..].iter_mut().zip(values) {
                    *row = values.map(f32::to_bits);
                }
            }
            header
        };
        for exclude in [None, cache.exclude] {
            if let Some(plan) = plan_layer_sums(&summed, exclude)
                && let Some(buffer) = cache.buffer.as_ref()
                && cache.key == key_of(&plan)
            {
                // The left-out layer's values change with each frame.
                self.context
                    .queue
                    .write_buffer(buffer, 0, bytemuck::cast_slice(&header(&plan)));
                return Some((buffer.clone(), exclude));
            }
            if exclude.is_none() && cache.exclude.is_none() {
                break;
            }
        }
        // Compute only for a frame like the one before it, both with unchanged
        // masks: a single frame (a stroke, a new recipe) renders faster with
        // the loop.
        let previous = previous?;
        if previous.len() != summed.len() || previous.iter().zip(&summed).any(|(p, c)| p.0 != c.0) {
            return None;
        }
        let mut changed = previous
            .iter()
            .zip(&summed)
            .filter(|(p, c)| p.1 != c.1)
            .map(|(_, c)| c.0);
        let exclude = match (changed.next(), changed.next()) {
            (None, _) => None,
            (Some(layer), None) => Some(layer),
            _ => return None,
        };
        let plan = plan_layer_sums(&summed, exclude)?;
        let pixels = width * height;
        let size = (LAYER_SUMS_HEADER as u64 + plan.vec4_count as u64 * pixels as u64) * 16;
        if size > LAYER_SUMS_BYTES || size > self.context.limits.max_storage_buffer_binding_size {
            return None;
        }
        let header = header(&plan);
        let key = key_of(&plan);
        let device = &self.context.device;
        let queue = &self.context.queue;
        let buffer = match cache.buffer.take() {
            Some(old) if old.size() == size => old,
            _ => device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Layer sums"),
                size,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
        };
        queue.write_buffer(&buffer, 0, bytemuck::cast_slice(&header));
        let params = [
            width,
            height,
            plan.layer_count,
            plan.vec4_count,
            LAYER_SUMS_HEADER as u32,
            pixels,
            0,
            0,
        ];
        let params_buffer = create_buffer_init(
            device,
            &wgpu::util::BufferInitDescriptor {
                label: Some("Layer sums params"),
                contents: bytemuck::cast_slice(&params),
                usage: wgpu::BufferUsages::STORAGE,
            },
        );
        let layers_buffer = create_buffer_init(
            device,
            &wgpu::util::BufferInitDescriptor {
                label: Some("Layer sums layers"),
                // A binding cannot be empty (only the left-out layer is summed).
                contents: bytemuck::cast_slice(if plan.layers.is_empty() {
                    &[[0.0f32; 4]][..]
                } else {
                    &plan.layers
                }),
                usage: wgpu::BufferUsages::STORAGE,
            },
        );
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Layer sums"),
            layout: &self.layer_sums_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(masks),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: params_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: layers_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: buffer.as_entire_binding(),
                },
            ],
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.layer_sums_pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.dispatch_workgroups(width.div_ceil(8), height.div_ceil(8), 1);
        }
        gpu_submit::submit(
            device,
            queue,
            "layer sums",
            u64::from(width) * u64::from(height),
            Some(encoder.finish()),
        );
        cache.buffer = Some(buffer.clone());
        cache.key = key;
        cache.exclude = exclude;
        Some((buffer, exclude))
    }

    fn display_targets(&self, width: u32, height: u32) -> Arc<DisplayTargets> {
        let mut cached = self
            .display_targets
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(targets) = cached.as_ref()
            && targets.width == width
            && targets.height == height
        {
            return Arc::clone(targets);
        }
        let device = &self.context.device;
        let descriptor = wgpu::TextureDescriptor {
            label: Some("Current display working output"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        };
        let working_texture = device.create_texture(&descriptor);
        let analytics_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Current display analytics"),
            ..descriptor
        });
        let output_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Current display output"),
            ..descriptor
        });
        let output_texture_view = output_texture.create_view(&Default::default());
        let targets = Arc::new(DisplayTargets {
            width,
            height,
            working_texture,
            analytics_texture,
            output_texture,
            output_texture_view,
        });
        // An in-flight frame/bind group may still retain the prior output until
        // presentation completes; the processor itself drops its old pair here.
        *cached = Some(Arc::clone(&targets));
        targets
    }

    #[cfg(test)]
    fn test_analytics_texture(&self) -> wgpu::Texture {
        self.display_targets
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .analytics_texture
            .clone()
    }

    #[cfg(test)]
    fn test_working_texture(&self) -> wgpu::Texture {
        self.display_targets
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .working_texture
            .clone()
    }

    /// The colour pickers' sample: the mean of [`preview_sample_roi`] in the
    /// shown frame, in sRGB 0–255 (see [`Self::sample_display_patch`]).
    pub fn sample_display_color(
        &self,
        path: &str,
        source: &Arc<DynamicImage>,
        load: usize,
        render: usize,
        x: f64,
        y: f64,
    ) -> Result<Option<[f64; 3]>, String> {
        Ok(self
            .sample_display_patch(path, source, load, render, x, y)?
            .and_then(|patch| patch.mean))
    }

    /// The pixels of the shown display frame around a point (normalised to
    /// the displayed, cropped photograph) for the picker loupe and the
    /// pointer readout: [`preview_sample_roi`] (11 × 11 display pixels, the
    /// block the colour pickers average), clipped to the part of the frame
    /// that was rendered. One readback of at most 484 bytes; the frame never
    /// leaves the GPU. `None` when the frame is not the current one of
    /// `path` or the point is outside the rendered part.
    pub fn sample_display_patch(
        &self,
        path: &str,
        source: &Arc<DynamicImage>,
        load: usize,
        render: usize,
        x: f64,
        y: f64,
    ) -> Result<Option<DisplayPatch>, String> {
        // Hold neither lock during the readback: the next frame may be bound
        // meanwhile (the targets stay alive through the Arc).
        let (targets, frame_roi, region, texture) = {
            let frame = self
                .display_frame
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            let Some(frame) = frame
                .as_ref()
                .filter(|frame| frame.identity.matches(path, source, load, render))
            else {
                return Ok(None);
            };
            let targets = self
                .display_targets
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            let Some(targets) = targets.as_ref() else {
                return Ok(None);
            };
            // A different-size render may already have replaced the targets
            // before it binds the next frame.
            if frame.region.is_some()
                && (frame.texture.width, frame.texture.height) != (targets.width, targets.height)
            {
                return Ok(None);
            }
            (Arc::clone(targets), frame.roi, frame.region, frame.texture)
        };
        let (width, height) = region.unwrap_or((targets.width, targets.height));
        let origin = if region.is_some() {
            (texture.x, texture.y)
        } else {
            (0, 0)
        };
        let Some(block) = preview_sample_roi(width, height, x, y) else {
            return Ok(None);
        };
        let center = sample_center(width, height, x, y);
        let Some(read) = intersect_roi(block, frame_roi).filter(|read| {
            (read.x..read.x + read.width).contains(&center.0)
                && (read.y..read.y + read.height).contains(&center.1)
        }) else {
            return Ok(None);
        };
        let raw = read_texture_data_roi(
            &self.context.device,
            &self.context.queue,
            &targets.output_texture,
            wgpu::Origin3d {
                x: read.x - origin.0,
                y: read.y - origin.1,
                z: 0,
            },
            wgpu::Extent3d {
                width: read.width,
                height: read.height,
                depth_or_array_layers: 1,
            },
            4,
        )?;
        Ok(Some(display_patch(
            self.context.display_space,
            &raw,
            read,
            block,
            center,
            (width, height),
        )))
    }

    /// The tile `main` writes its `analytics_output` to, as large as the
    /// 8-bit output tile.
    fn tile_analytics(&self) -> &(wgpu::Texture, wgpu::TextureView) {
        self.tile_analytics.get_or_init(|| {
            let texture = self
                .context
                .device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some("Tile Analytics Texture"),
                    size: self.tile_output_texture.size(),
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_SRC,
                    view_formats: &[],
                });
            let view = texture.create_view(&Default::default());
            (texture, view)
        })
    }

    fn high_precision_tile(&self, tile_size: u32) -> &HighPrecisionTile {
        self.high_precision_tile[float_tile_index(tile_size)]
            .get_or_init(|| self.float_tile("High Precision Tile Output Texture", tile_size))
    }

    /// The tile a deferred main pass writes (`DEFER_OUTPUT`).
    fn deferred_tile(&self, tile_size: u32) -> &HighPrecisionTile {
        self.deferred_tile[float_tile_index(tile_size)]
            .get_or_init(|| self.float_tile("Deferred Tile Texture", tile_size))
    }

    /// The detail stage of an export's tile (`export_detail_pass`).
    fn export_detail_tile(&self, tile_size: u32) -> &HighPrecisionTile {
        self.export_detail_tile[float_tile_index(tile_size)]
            .get_or_init(|| self.float_tile("Export Detail Tile", tile_size))
    }

    /// The size of a render's tiles: [`EXPORT_TILE_SIZE`] on processors for
    /// exports when the blurs have their whole radius at tile seams (the
    /// bytes do not depend on the tiles then), else [`TILE_SIZE`].
    fn render_tile_size(
        &self,
        adjustments: &crate::image_processing::PreparedAdjustments,
        display: bool,
    ) -> u32 {
        // A kept region's tiles: large ones hold less overlap. The driver
        // that needs short submissions (`short_submissions`) is Windows'.
        let kept = cfg!(target_os = "macos")
            && display
            && adjustments.photo_placement.is_some()
            && region_room(self.shared_memory).is_some()
            && adjustments.region_frame.is_none_or(|f| !f.margin);
        if self.small_export_tiles && adjustments.whole_blur_radius && !kept {
            EXPORT_TILE_SIZE
        } else {
            TILE_SIZE
        }
    }

    /// `encode_deferred` into an 8-bit or a high-precision output tile.
    fn encode_pipeline(&self, high_precision: bool) -> Result<&wgpu::ComputePipeline, String> {
        self.encode_pipelines[usize::from(high_precision)]
            .get_or_init(|| {
                let device = &self.context.device;
                let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("Encode Deferred Pipeline Layout"),
                    bind_group_layouts: &[Some(&self.encode_bgls[usize::from(high_precision)])],
                    immediate_size: 0,
                });
                let (shader, constants): (_, &[(&str, f64)]) = if high_precision {
                    (
                        &self.high_precision_shader,
                        MainOutput::SixteenBit.constants(),
                    )
                } else {
                    (&self.preview_shader, MainOutput::EightBit.constants())
                };
                create_compute_pipeline(
                    device,
                    &wgpu::ComputePipelineDescriptor {
                        label: Some("Encode Deferred"),
                        layout: Some(&layout),
                        module: shader,
                        entry_point: Some("encode_deferred"),
                        compilation_options: wgpu::PipelineCompilationOptions {
                            constants,
                            ..Default::default()
                        },
                        cache: None,
                    },
                    CompileWeight::Heavy,
                )
            })
            .as_ref()
            .map_err(Clone::clone)
    }

    /// A float tile for tiles of `tile_size`, at most the processor's.
    fn float_tile(&self, label: &str, tile_size: u32) -> HighPrecisionTile {
        let side = tile_size + TILE_OVERLAP * 2;
        let texture = self
            .context
            .device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: self.tile_output_size.width.min(side),
                    height: self.tile_output_size.height.min(side),
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba32Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::STORAGE_BINDING
                    | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
        let view = texture.create_view(&Default::default());
        HighPrecisionTile { texture, view }
    }

    /// Uploads a camera profile's colour tables (display and export), once
    /// per profile and photo.
    fn update_camera_profile_tables(&self, global: &crate::image_processing::GlobalAdjustments) {
        let key = global.camera_profile[1];
        if key == 0 {
            return;
        }
        let mut loaded = self
            .camera_profile_loaded
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if *loaded == Some(key) {
            return;
        }
        if let Some(table) = crate::camera_profile::tables(key)
            && !table.is_empty()
            && table.len() <= crate::camera_profile::TABLE_CAPACITY
        {
            self.context.queue.write_buffer(
                &self.curve_luts_buffer,
                (CURVE_LUT_SAMPLES * (MAX_MASKS + 1) * 16) as u64,
                bytemuck::cast_slice(&table),
            );
            *loaded = Some(key);
        }
    }

    /// Display only. Tables are rebuilt for layers whose curves changed; a layer
    /// whose table fails the tolerance check keeps the exact evaluator.
    fn update_curve_luts(&self, layers: &mut [PreparedLayer], mask_count: usize) {
        #[cfg(test)]
        let disabled = self
            .force_exact_curves
            .load(std::sync::atomic::Ordering::Relaxed);
        #[cfg(not(test))]
        let disabled = false;
        let mut cache = self
            .curve_lut_cache
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        for (index, layer) in layers.iter_mut().enumerate().skip(1).take(mask_count) {
            // Neutral RGB curves are skipped (exactly), not sampled.
            if disabled || !layer.has_curves() || layer.rgb_curves_skipped() {
                layer.set_curve_lut(false);
                continue;
            }
            let enabled = match &cache[index] {
                Some((key, enabled)) if key.as_slice() == layer.curve_key() => *enabled,
                _ => {
                    let table = curve_lut(layer);
                    if let Some(table) = &table {
                        self.context.queue.write_buffer(
                            &self.curve_luts_buffer,
                            (index * CURVE_LUT_SAMPLES * 16) as u64,
                            bytemuck::cast_slice(table),
                        );
                    }
                    cache[index] = Some((layer.curve_key().to_vec(), table.is_some()));
                    table.is_some()
                }
            };
            layer.set_curve_lut(enabled);
        }
    }

    /// Display only. The Luminance curves read their sampled tables, or
    /// their prepared segments where a table fails the tolerance check;
    /// tables are rebuilt for layers whose Luminance curve changed.
    /// While the clipping warnings show, the curve stays the direct Hermite
    /// of exports: a pixel a hair from a warning's threshold then gets the
    /// same mark as before (the table can move it by a fraction of a level).
    fn update_luminance_luts(
        &self,
        layers: &mut [PreparedLayer],
        mask_count: usize,
        show_clipping: u32,
    ) {
        let warnings = show_clipping != 0
            && !is_sharpen_view(show_clipping)
            && crate::image_processing::color_range_view_index(show_clipping).is_none();
        #[cfg(test)]
        let direct = warnings
            || self
                .force_direct_luminance
                .load(std::sync::atomic::Ordering::Relaxed);
        #[cfg(not(test))]
        let direct = warnings;
        let mut cache = self
            .luminance_lut_cache
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        for (index, layer) in layers.iter_mut().enumerate().take(mask_count + 1) {
            layer.set_prepared_luminance(!direct);
            if direct || !layer.has_luminance() {
                layer.set_luminance_lut(false);
                continue;
            }
            let enabled = match &cache[index] {
                Some((key, enabled)) if key.as_slice() == layer.luminance_key() => *enabled,
                _ => {
                    let table = luminance_lut(layer);
                    #[cfg(test)]
                    self.luminance_lut_builds
                        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if let Some(table) = &table {
                        self.context.queue.write_buffer(
                            &self.curve_luts_buffer,
                            ((LUMINANCE_LUT_OFFSET + index * LUMINANCE_LUT_WORDS) * 16) as u64,
                            bytemuck::cast_slice(table),
                        );
                    }
                    cache[index] = Some((layer.luminance_key().to_vec(), table.is_some()));
                    table.is_some()
                }
            };
            layer.set_luminance_lut(enabled);
        }
    }

    /// Under a compile limit, starts what the first photo of a session
    /// needs while the app still starts: the idle plan of a new RAW edit
    /// (`new_raw_edit`, `idle_compiles::planned_jobs`), in its helper
    /// process beside the RAW default display variant, and that edit's
    /// detail-cache passes. `tonemapper_override`: the look Preferences set
    /// for every RAW, if any. On a computer's first
    /// session the plan started only 3 s after the first photo was shown,
    /// so the minute or more a photographer spends in the Library first
    /// (an import) was lost: Basic-panel edits right after opening waited
    /// 15–44 s on a Radeon 680M, and the first Glow frame 6.5 s for two
    /// detail-cache passes (G76/WSMOKE18). The first photo shown replaces
    /// the plan if its own differs.
    ///
    /// Without a compile limit the variant every Basic-panel edit of that
    /// edit renders with (`idle_compiles::serving_features`) compiles after
    /// the first display variant, beside the ones `START_PREVIEW_FEATURES`
    /// holds: on a fresh NVIDIA driver cache (RTX 3080, Linux) a
    /// photographer who edits at once otherwise waited for each edit's own
    /// variant until the all-features one was ready (first Highlights
    /// 1.2 s; 8.5 s before the tone split; notes:
    /// benchmark-results/few1-2026-11-16).
    pub fn compile_ahead_for_new_raw(&self, tonemapper_override: Option<u32>) {
        let adjustments = &new_raw_edit(tonemapper_override);
        let Some(idle) = &self.idle_compiles else {
            if self.compiles_ahead {
                let features = preview_features(adjustments);
                self.compile_preview_variant_after_start(idle_compiles::serving_features(
                    features,
                    adjustments,
                ));
            }
            return;
        };
        log::info!(
            "GPU idle compiles planned at start for a new RAW edit (+{:.2} s since start)",
            since_start()
        );
        idle.0.plan(preview_features(adjustments), adjustments, || {
            self.idle_target()
        });
        // The detail-cache passes of a RAW: before its noise is measured
        // (a preview: no response 8) and after. A first session compiled
        // both when the first edit needed them (5.8–6.5 s on a Radeon 680M,
        // G76/WSMOKE18, WCOLD1).
        // After the first frame has its pipelines (`IdleCompiles::started`):
        // beside the RAW default variant they took the small compile slot
        // between its pipelines (G76/WCC4).
        // The measured RAW's first: a frame reads it from the first one on
        // (its noise is measured while it loads), and the window may end
        // before that frame asks for it (the RAW default variant settled).
        self.detail_pipelines_after_start(&[detail_level(adjustments), 0], Arc::clone(&idle.0));
    }

    /// What an idle compile needs (`idle_compiles`).
    fn idle_target(&self) -> idle_compiles::IdleTarget {
        idle_compiles::IdleTarget {
            device: Arc::clone(&self.context.device),
            shader: self.preview_shader.clone(),
            display: Arc::clone(&self.display_shader),
            layout: self.preview_layout.clone(),
            pipelines: Arc::clone(&self.preview_pipelines),
            compilation: Arc::clone(&self.preview_compilation),
            failed: Arc::clone(&self.preview_failed),
            layer_sums: Arc::clone(&self.layer_sum_pipelines),
            layer_sum_compilation: Arc::clone(&self.layer_sum_compilation),
        }
    }

    /// The display variant for `adjustments`; `on_screen`: a frame for the
    /// window (its features plan the idle compiles, `idle_compiles`).
    /// The pipeline of a display-shader frame, and whether it is a display
    /// variant (with `effect_passes` a main pass, which the finish pass
    /// follows) and not a general pipeline standing in.
    fn preview_readback_pipeline<'a>(
        &'a self,
        adjustments: &AllAdjustments,
        output_to_display: bool,
        shader: ReadbackShader<'a>,
    ) -> Result<(&'a wgpu::ComputePipeline, bool), String> {
        let ReadbackShader::PreviewPinned(pin) = shader else {
            return self.preview_pipeline(adjustments, output_to_display);
        };
        if let Some((layout, pipeline, variant)) = pin.selected.get() {
            if layout != &self.main_bgl {
                return Err(PREVIEW_PROCESSOR_CHANGED.to_string());
            }
            return Ok((pipeline, *variant));
        }
        let (pipeline, variant) = self.preview_pipeline(adjustments, output_to_display)?;
        let _ = pin
            .selected
            .set((self.main_bgl.clone(), pipeline.clone(), variant));
        Ok((pipeline, variant))
    }

    fn preview_pipeline(
        &self,
        adjustments: &AllAdjustments,
        on_screen: bool,
    ) -> Result<(&wgpu::ComputePipeline, bool), String> {
        let features = preview_features(adjustments);
        let idle = self.idle_compiles.as_ref().map(|owner| &owner.0);
        if on_screen && let Some(idle) = idle {
            idle.frame();
            // The start's detail passes compile the one this frame will
            // read first (`detail_pipelines_after_start`): a reopened
            // recipe may read another than a new RAW edit's, and the
            // window can end before the frame's tiles ask for it.
            if !idle.started() {
                self.detail_wanted[detail_slot_of(adjustments)].set();
            }
        }
        // Idle compiles wait while it does at the start (`StartWindow`;
        // `render_window` ends the window once the frame has every pipeline).
        let _waits = idle.filter(|_| on_screen).map(|idle| idle.frame_waits());
        #[cfg(test)]
        if self
            .force_legacy_curves
            .load(std::sync::atomic::Ordering::Relaxed)
        {
            return Ok((
                self.legacy_curve_pipelines[features]
                    .get()
                    .expect("prepare the matching legacy curve variant before comparing"),
                false,
            ));
        }
        #[cfg(test)]
        if self
            .force_unprepared_layers
            .load(std::sync::atomic::Ordering::Relaxed)
        {
            return Ok((
                self.unprepared_layer_pipelines[features]
                    .get()
                    .expect("prepare the previous direct-curve variant before comparing"),
                false,
            ));
        }
        #[cfg(test)]
        if self
            .force_fallback_variant
            .load(std::sync::atomic::Ordering::Relaxed)
        {
            return Ok((
                self.preview_pipelines[ALL_PREVIEW_FEATURES]
                    .get()
                    .expect("compile the all-features variant before comparing"),
                true,
            ));
        }
        #[cfg(test)]
        let general_display = self
            .force_general_display
            .load(std::sync::atomic::Ordering::Relaxed);
        #[cfg(not(test))]
        let general_display = false;
        // The sharpening or clipping view while Option drags a Sharpening or
        // tone slider: its own variant; until that is compiled the frame
        // shows the photo (`render`).
        if !general_display
            && uses_view_variant(adjustments.global.show_clipping)
            && let Some(pipeline) = self.sharpen_view_pipeline(sharpen_view_features(features))
        {
            return Ok((pipeline, true));
        }
        // Even the all-enabled variant uses direct curve reads for display.
        // Until this variant is compiled, the all-enabled one (a superset,
        // compiled from processor creation) renders the frame; the general
        // shader only before that, as it is far slower with many layers,
        // and only one with the noise passes this recipe needs (the
        // variants have them all): the first frame of a noisy photo must
        // not differ from the next.
        let served = || {
            self.preview_pipelines
                .supersets(features)
                .any(|pipeline| pipeline.get().is_some())
        };
        // Under a compile limit a frame may wait for the idle compile that
        // runs now (a superset of its features) instead of queueing its own
        // behind it; shown as a compile the photo waits for.
        let mut waits_for_idle = None;
        // At the start a frame within the RAW default variant waits for
        // that one while it compiles (`start_variant_covers`).
        let mut waits_for_start = false;
        // Under a compile limit a frame no planned variant covers compiles
        // the variant its export renders with (`export_display_features`, a
        // superset): the export then compiles nothing, and the photo's later
        // Basic-panel edits stay on it.
        let own = if idle.is_some() {
            export_display_features(adjustments)
        } else {
            features
        };
        if !general_display && self.preview_pipelines[features].get().is_none() {
            match idle {
                // A compiled superset serves the frame, and keeps serving
                // it: its own variant is not compiled at all. In idle time
                // those compiles held the slot for 23–126 s each after every
                // slider move, and the next edit's compile waited behind
                // them (G76/WGT14: Blacks 220 s, with repeated memory
                // pressure on a 15 GB Radeon 680M laptop).
                Some(_) if served() => {}
                // At the start the RAW default variant compiles already and
                // covers it: the frame waits for that, and no planned
                // superset is rushed beside it (`StartWindow`).
                Some(idle) if !idle.started() && self.start_variant_covers(features) => {
                    waits_for_start = true;
                }
                // Glow on a never-edited photo too, although its own
                // variant is small (9–12 s on a Radeon 680M): compiling it
                // stops the helper, whose compile then starts over, so the
                // next Basic-panel edit waited 45 s more (G76/WCOLD2); the
                // wait for the helper is at most its one compile, and every
                // later edit finds the variant (coordinator decision
                // 2026-11-14). It counts as a pending compile, so the
                // window shows that graphics are being prepared.
                Some(idle) if idle.covering(features).is_some() => {
                    waits_for_idle = Some(PendingCompile::new());
                }
                // No planned variant covers it (Halation or Grain): its own
                // compiles in a helper process too where there are helpers,
                // not in the app (`IdleCompiles::for_frame`). A small one
                // compiles here beside a helper as before.
                Some(idle)
                    if !small_display_variant(own)
                        && self.preview_compilation[own].get().is_none()
                        && idle.for_frame(own, || self.idle_target()) =>
                {
                    waits_for_idle = Some(PendingCompile::new());
                }
                _ => self.compile_preview_variant(own),
            }
            // Another photo than a default RAW: the compiles held back at
            // start may serve it sooner.
            if features != RAW_DEFAULT_PREVIEW_FEATURES {
                self.start_gate.open();
            }
        }
        // Right after start several may still compile: the first one ready
        // that covers these features renders (an idle feature changes no
        // pixel). A variant that fails is never set: the general pipeline
        // for the recipe renders then, so this ends.
        let mut waits = None;
        loop {
            if let Some(pipeline) = self.preview_pipelines[features]
                .get()
                .or_else(|| {
                    self.preview_pipelines
                        .supersets(features)
                        .find_map(std::sync::OnceLock::get)
                })
                .filter(|_| !general_display)
            {
                if on_screen && let Some(idle) = idle {
                    idle.plan(features, adjustments, || self.idle_target());
                }
                return Ok((pipeline, true));
            }
            // The RAW default variant failed: the frame's own compiles.
            if waits_for_start
                && self.preview_failed[RAW_DEFAULT_PREVIEW_FEATURES]
                    .load(std::sync::atomic::Ordering::Acquire)
            {
                waits_for_start = false;
                self.compile_preview_variant(own);
                continue;
            }
            // The idle compile ended without serving this frame (it
            // failed): the frame's own variant compiles now.
            if waits_for_idle.is_some()
                && idle.is_some_and(|idle| idle.covering(features).is_none())
                && !served()
            {
                waits_for_idle = None;
                self.compile_preview_variant(own);
                continue;
            }
            if let Some(general) = self.compiled_general_pipeline(adjustments) {
                return general.map(|pipeline| (pipeline, false));
            }
            if self.preview_failed[own].load(std::sync::atomic::Ordering::Acquire) {
                return self
                    .general_pipeline(adjustments, MainOutput::EightBit)
                    .map(|pipeline| (pipeline, false));
            }
            // A newer request replaces this frame while it waits: the next
            // one renders as soon as its own variant is there, often at once
            // (the effect turned off again, another photo). The compile goes
            // on; a helper's job no frame asks for any more moves to idle
            // time (`IdleCompiles::for_frame`). Only renders that may skip
            // ask (`frame_supersession`), never an export.
            if frame_supersession::superseded() {
                return Err(FRAME_SUPERSEDED.to_string());
            }
            // Nothing compiled covers the frame: it waits.
            waits.get_or_insert_with(compile_waits::CompileWait::new);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    /// The 8-bit `general_pipeline` for `adjustments` if it is compiled
    /// already (without waiting or compiling), else `None`.
    fn compiled_general_pipeline(
        &self,
        adjustments: &AllAdjustments,
    ) -> Option<Result<&wgpu::ComputePipeline, String>> {
        let edge = edge_noise_reduction(adjustments);
        let profile = adjustments.global.luma_noise_profile[0][0] > 0.0;
        if needs_feature_pipeline(adjustments) {
            let long = adjustments.global.region_curve_active[1] != 0;
            let hsl = hsl_v2(adjustments);
            let presence = presence_v3(adjustments);
            let structure_v4 = structure_v4(adjustments);
            let clarity_lower = clarity_lower(adjustments);
            let dehaze = dehaze_v2(adjustments);
            let dehaze3 = dehaze_v3(adjustments);
            let slot = if clarity_lower {
                &self.clarity_lower_general_pipelines[clarity_lower_slot(
                    mixer_feature_slot(
                        0,
                        vibrance_level(adjustments),
                        tone_level(adjustments),
                        sharpen_level(adjustments),
                        relight_range_level(adjustments),
                        long,
                        profile,
                        edge,
                        hsl,
                        presence,
                        dehaze,
                        dehaze3,
                    ),
                    structure_v4,
                )]
            } else if structure_v4 {
                &self.structure_v4_general_pipelines[mixer_feature_slot(
                    0,
                    vibrance_level(adjustments),
                    tone_level(adjustments),
                    sharpen_level(adjustments),
                    relight_range_level(adjustments),
                    long,
                    profile,
                    edge,
                    hsl,
                    presence,
                    dehaze,
                    dehaze3,
                )]
            } else if hsl || presence || dehaze || dehaze3 {
                &self.mixer_feature_pipelines[mixer_feature_slot(
                    0,
                    vibrance_level(adjustments),
                    tone_level(adjustments),
                    sharpen_level(adjustments),
                    relight_range_level(adjustments),
                    long,
                    profile,
                    edge,
                    hsl,
                    presence,
                    dehaze,
                    dehaze3,
                )]
            } else {
                &range2_tone_slots(
                    &self.range2_pipelines[0][vibrance_level(adjustments)][tone_level(adjustments)],
                )[sharpen_level(adjustments)][relight_range_level(adjustments)][usize::from(long)]
                    [usize::from(profile)][usize::from(edge)]
            };
            return match slot.get() {
                Some(Some(pipeline)) => Some(Ok(pipeline)),
                Some(None) => Some(Err("Feature pipeline unavailable".to_string())),
                None => None,
            };
        }
        if adjustments.global.region_curve_active[1] != 0 {
            // Only the curve-table pipeline renders this recipe (or reports
            // that it failed); never the plain one.
            return match self.long_curve_pipelines[0][usize::from(profile)][usize::from(edge)].get()
            {
                Some(Some(pipeline)) => Some(Ok(pipeline)),
                Some(None) => Some(Err("Curve table pipeline unavailable".to_string())),
                None => None,
            };
        }
        let with_pass = if profile {
            Some(&self.profile_pipelines[0][usize::from(edge)])
        } else if edge {
            Some(&self.edge_pipelines[0])
        } else {
            None
        };
        match with_pass.map(std::sync::OnceLock::get) {
            Some(Some(Some(pipeline))) => Some(Ok(pipeline)),
            // The plain pipeline would render without the pass.
            Some(None) => None,
            // It failed: `general_pipeline` uses the plain one too.
            Some(Some(None)) | None => self.main_pipeline.get(),
        }
    }

    /// The display variant reading the layer sums, or `None` while it
    /// compiles off the render worker (the frame uses the per-layer loop).
    fn layer_sum_pipeline(&self, features: usize) -> Option<&wgpu::ComputePipeline> {
        if let Some(pipeline) = self.layer_sum_pipelines[features].get() {
            return Some(pipeline);
        }
        // Under a compile limit in idle time (`idle_compiles`): it would
        // hold the compile slot for as long as a display variant.
        if let Some(idle) = &self.idle_compiles {
            idle.0
                .later(idle_compiles::IdleJob::LayerSums(features), || {
                    self.idle_target()
                });
            return None;
        }
        self.layer_sum_compilation[features].get_or_init(|| {
            let pipelines = Arc::clone(&self.layer_sum_pipelines);
            let device = Arc::clone(&self.context.device);
            let shader = self.preview_shader.clone();
            let display = Arc::clone(&self.display_shader);
            let layout = self.preview_layout.clone();
            spawn_device_thread("pipeline-compile", move || {
                match create_preview_pipeline(
                    &device,
                    &shader,
                    Some(&display),
                    &layout,
                    features,
                    true,
                    true,
                    true,
                    false,
                ) {
                    Ok(pipeline) => {
                        let _ = pipelines[features].set(pipeline);
                    }
                    Err(error) => log::error!(
                        "Layer sums variant {features} unavailable; using the per-layer loop: {error}"
                    ),
                }
            });
        });
        None
    }

    /// Whether this frame can show the sharpening view (starts compiling its
    /// variant if not).
    fn sharpen_view_ready(&self, adjustments: &AllAdjustments) -> bool {
        #[cfg(test)]
        if self
            .force_general_display
            .load(std::sync::atomic::Ordering::Relaxed)
            || self
                .force_fallback_variant
                .load(std::sync::atomic::Ordering::Relaxed)
        {
            return false;
        }
        self.sharpen_view_pipeline(sharpen_view_features(preview_features(adjustments)))
            .is_some()
    }

    /// The display variant with the sharpening view, or `None` while it
    /// compiles off the render worker (the frame shows the photo until then)
    /// or if it failed.
    fn sharpen_view_pipeline(&self, features: usize) -> Option<&wgpu::ComputePipeline> {
        if let Some(pipeline) = self.sharpen_view_pipelines[features].get() {
            return Some(pipeline);
        }
        self.sharpen_view_compilation[features].get_or_init(|| {
            let pipelines = Arc::clone(&self.sharpen_view_pipelines);
            let device = Arc::clone(&self.context.device);
            let shader = self.preview_shader.clone();
            let display = Arc::clone(&self.display_shader);
            let layout = self.preview_layout.clone();
            spawn_device_thread("pipeline-compile", move || {
                let started = std::time::Instant::now();
                match create_sharpen_view_pipeline(&device, &shader, &display, &layout, features) {
                    Ok(pipeline) => {
                        let _ = pipelines[features].set(pipeline);
                        log::info!(
                            "Sharpening view variant {features} compiled in {:.2} s",
                            started.elapsed().as_secs_f64()
                        );
                        if let Some(ready) = SHARPEN_VIEW_READY.get() {
                            ready();
                        }
                    }
                    Err(error) => {
                        log::error!("Sharpening view variant {features} unavailable: {error}")
                    }
                }
            });
        });
        None
    }

    /// Compile a display variant off the render worker (once).
    fn compile_preview_variant(&self, features: usize) {
        self.compile_preview_variant_gated(features, None);
    }

    /// Whether the RAW default display variant, started with the processor,
    /// compiles now (or is compiled) and covers `features`: in the start
    /// window a frame waits for it rather than rush a planned superset
    /// beside it (`idle_compiles::StartWindow`).
    fn start_variant_covers(&self, features: usize) -> bool {
        small_display_variant(features)
            && self.preview_compilation[RAW_DEFAULT_PREVIEW_FEATURES]
                .get()
                .is_some()
            && !self.preview_failed[RAW_DEFAULT_PREVIEW_FEATURES]
                .load(std::sync::atomic::Ordering::Acquire)
    }

    /// Compile a display variant once the start gate opens (see `StartGate`).
    fn compile_preview_variant_after_start(&self, features: usize) {
        self.compile_preview_variant_gated(features, Some(Arc::clone(&self.start_gate)));
    }

    fn compile_preview_variant_gated(&self, features: usize, gate: Option<Arc<StartGate>>) {
        self.preview_compilation[features].get_or_init(|| {
            spawn_preview_compile(
                Arc::clone(&self.context.device),
                self.preview_shader.clone(),
                Arc::clone(&self.display_shader),
                self.preview_layout.clone(),
                features,
                Arc::clone(&self.preview_pipelines),
                Arc::clone(&self.preview_failed),
                gate,
                &self.start_gate,
            )
        });
    }

    /// The pass that fills the detail cache, or `None` while it compiles off
    /// the render worker (frames compute the detail stage inline until then)
    /// or if it failed validation.
    fn detail_pipeline(&self) -> Option<&wgpu::ComputePipeline> {
        self.detail_pipeline_for(0)
    }

    /// `detail_pipeline` with the sharpening code of `sharpen_level`: 0
    /// (responses up to 6's), 1 (response 7's Masking), 2 (response 8).
    fn detail_pipeline_for(&self, level: usize) -> Option<&wgpu::ComputePipeline> {
        self.detail_pipeline_slot(level)
    }

    /// The detail cache's pass for the mask view (`detail_slot_of`).
    #[cfg(test)]
    fn mask_view_detail_pipeline(&self, sharpen_v8: bool) -> Option<&wgpu::ComputePipeline> {
        self.detail_pipeline_slot(3 + usize::from(sharpen_v8))
    }

    /// Slot 0 plain, 1 with response 7's Masking, 2 with response 8, 3 the
    /// mask view (response 7's code), 4 the mask view with response 8's;
    /// 5–9 the same with colour noise version 12's code (`DETAIL_V12_SLOT`);
    /// 10–19 the same with manual CA version 2's sampling (`DETAIL_CA_SLOT`).
    fn detail_pipeline_slot(&self, slot: usize) -> Option<&wgpu::ComputePipeline> {
        if self.detail_pipeline[slot].get().is_none() {
            self.detail_wanted[slot].set();
            self.detail_compilation[slot].get_or_init(|| {
                let pipeline = Arc::clone(&self.detail_pipeline[slot]);
                let device = Arc::clone(&self.context.device);
                let shader = self.preview_shader.clone();
                let layout = self.detail_layout.clone();
                spawn_device_thread("pipeline-compile", move || {
                    #[cfg(test)]
                    DETAIL_COMPILES_STARTED.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let _ = pipeline.set(compile_detail_pipeline(&device, &shader, &layout, slot));
                });
            });
        }
        self.detail_pipeline[slot].get().and_then(Option::as_ref)
    }

    /// Compiles the detail-cache passes of `slots` (`detail_pipeline_slot`)
    /// not compiled or compiling yet, one after another on one thread, once
    /// `start` has started (`IdleCompiles::wait_started`); a frame that asks
    /// for one before computes the detail stage inline. In the order of
    /// `slots`, but the passes a frame has asked for by then go first and as
    /// compiles a frame waits for (`small_slot`), the others ahead of use: on a cold Radeon 680M the
    /// pass a never-edited RAW's frames read (response 8) could come second,
    /// 7–10 s after the first frame, so a drag 3.5 s after that frame still
    /// computed the detail stage inline (37 ms a frame; G76/WQA4, WCC6).
    fn detail_pipelines_after_start(
        &self,
        slots: &[usize],
        start: Arc<idle_compiles::IdleCompiles>,
    ) {
        let mut claimed = Vec::new();
        for &slot in slots {
            if self.detail_pipeline[slot].get().is_none() {
                self.detail_compilation[slot].get_or_init(|| claimed.push(slot));
            }
        }
        if claimed.is_empty() {
            return;
        }
        let pipelines: Vec<_> = claimed
            .iter()
            .map(|&slot| {
                (
                    slot,
                    Arc::clone(&self.detail_pipeline[slot]),
                    Arc::clone(&self.detail_wanted[slot]),
                )
            })
            .collect();
        let device = Arc::clone(&self.context.device);
        let shader = self.preview_shader.clone();
        let layout = self.detail_layout.clone();
        spawn_device_thread("pipeline-compile", move || {
            if !start.wait_started() {
                return;
            }
            let mut pipelines = pipelines;
            while !pipelines.is_empty() {
                let next = pipelines
                    .iter()
                    .position(|(_, _, wanted)| wanted.is_set())
                    .unwrap_or(0);
                let (slot, pipeline, wanted) = pipelines.remove(next);
                // Ahead of use until a frame asks for it, also while it
                // waits for the small slot.
                let _ahead = AheadCompile::new();
                let _wanted = WantedHere::new(wanted);
                #[cfg(test)]
                {
                    DETAIL_COMPILES_STARTED.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    DETAIL_COMPILE_ORDER
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(slot);
                }
                let _ = pipeline.set(compile_detail_pipeline(&device, &shader, &layout, slot));
            }
        });
    }

    /// The detail pass an export of `adjustments` renders its detail stage
    /// with (`export_detail_pass`), compiled here if it is not yet (an export
    /// cannot wait for frames to bring it); `None` if it does not apply or
    /// failed, and the export then computes the stage in the main pass.
    fn export_detail_pipeline(
        &self,
        adjustments: &crate::image_processing::PreparedAdjustments,
    ) -> Option<&wgpu::ComputePipeline> {
        if !export_detail_pass(adjustments) {
            return None;
        }
        let slot = detail_level(adjustments);
        self.detail_pipeline[slot]
            .get_or_init(|| {
                compile_detail_pipeline(
                    &self.context.device,
                    &self.preview_shader,
                    &self.detail_layout,
                    slot,
                )
            })
            .as_ref()
    }

    /// CPU output preserves the general curve arithmetic, including identity
    /// interpolation rounding. Only absent effects with exact early returns are
    /// specialized away. Not bit-equal to the general pipeline: on Metal the
    /// three public bench RAWs differ by one code in about 0.001 % of pixels
    /// (8- and 16-bit, measured 2026-10-20), so switching an export between
    /// the two changes its bytes. Compile synchronously because exports need
    /// this result.
    fn export_pipeline(
        &self,
        adjustments: &crate::image_processing::PreparedAdjustments,
        output: MainOutput,
    ) -> Result<&wgpu::ComputePipeline, String> {
        self.export_pipeline_with(adjustments, output, false)
    }

    /// `export_pipeline`, without the detail stage's code if `detail_pass`
    /// (`export_detail_pass`).
    fn export_pipeline_with(
        &self,
        adjustments: &crate::image_processing::PreparedAdjustments,
        output: MainOutput,
        detail_pass: bool,
    ) -> Result<&wgpu::ComputePipeline, String> {
        // Folded only under a compile limit (AMD's Windows Vulkan driver):
        // elsewhere the driver gets the whole shader with the variant's
        // constants as before, because the folded module, the same math,
        // still compiled to different bytes in 24 of 326 exports on NVIDIA
        // Vulkan (1-7 codes in a few pixels) and 94 of 280 on Metal (G76/
        // WCC6 preservation), and exports stay byte-identical across changes.
        let folded = compile_limited();
        let Some(features) = export_variant(adjustments, folded, detail_pass) else {
            return self.general_pipeline(adjustments, output);
        };
        let pipelines = match output {
            MainOutput::EightBit => &self.export_pipelines,
            MainOutput::SixteenBit => &self.high_precision_export_pipelines,
            MainOutput::Deferred => &self.deferred_export_pipelines,
        };
        let slot = &pipelines[features];
        let created = if folded {
            self.folded_export_pipeline(slot, features, output)?
        } else {
            let (shader, layout) = self.main_module(output);
            slot.get_or_init(|| {
                create_preview_pipeline(
                    &self.context.device,
                    shader,
                    None,
                    layout,
                    features,
                    true,
                    false,
                    false,
                    output == MainOutput::Deferred,
                )
                .inspect_err(|error| {
                    log::error!(
                        "Specialized export variant {features} unavailable; using the general shader: {error}"
                    )
                })
                .ok()
            })
        };
        match created.as_ref() {
            Some(pipeline) => Ok(pipeline),
            // The general pipeline with the noise passes the recipe needs.
            None if adjustments.specialized_export || needs_feature_pipeline(adjustments) => {
                self.general_pipeline(adjustments, output)
            }
            None => self.plain_pipeline(output),
        }
    }

    /// An export render of the whole photo into each of `outputs`
    /// (`render_window`): one main pass for all of them, except under a
    /// compile limit, where each 8-bit output renders on its own with the
    /// display variant as a single 8-bit export does
    /// (`exports_with_display_variant`), so its bytes do not depend on the
    /// recipes exported beside it. Pixels, width and height per output, in
    /// `outputs` order.
    #[allow(clippy::too_many_arguments)]
    fn render_export_outputs(
        &self,
        input_texture_view: &wgpu::TextureView,
        width: u32,
        height: u32,
        request: RenderRequest,
        chroma: Option<(&wgpu::TextureView, &wgpu::TextureView)>,
        uploaded_masks: Option<&UploadedMasks>,
        outputs: &[RenderOutput],
        streams: &mut [Option<RowStream<'_>>],
    ) -> Result<Vec<(RenderedPixels, u32, u32)>, String> {
        let run = |request: RenderRequest,
                   outputs: &[RenderOutput],
                   streams: &mut [Option<RowStream<'_>>]| {
            self.render_window(
                input_texture_view,
                width,
                height,
                Roi {
                    x: 0,
                    y: 0,
                    width,
                    height,
                },
                request,
                false,
                RenderOutputPrecision::EightBit,
                ReadbackShader::Export,
                chroma,
                None,
                uploaded_masks,
                outputs,
                streams,
                false,
                None,
                None,
            )
        };
        let alone = outputs
            .iter()
            .map(|output| {
                output.precision == RenderOutputPrecision::EightBit
                    && request.adjustments.global.region_curve_active[1] == 0
                    && self.prefer_display_for_exports()
            })
            .collect::<Vec<_>>();
        let mut rendered: Vec<Option<(RenderedPixels, u32, u32)>> =
            outputs.iter().map(|_| None).collect();
        for (index, output) in outputs.iter().enumerate() {
            if !alone[index] {
                continue;
            }
            let mut adjustments = request.adjustments.clone();
            adjustments.uniforms.global.output_space = output.output_space;
            adjustments.uniforms.global.output_matrix = output.output_matrix;
            let (pixels, out_w, out_h, _, _) = run(
                RenderRequest {
                    adjustments,
                    mask_bitmaps: request.mask_bitmaps,
                    lut: request.lut.clone(),
                    roi: request.roi,
                },
                &[],
                &mut [streams.get_mut(index).and_then(Option::take)],
            )?;
            let pixels = pixels
                .into_iter()
                .next()
                .ok_or("An export render returned no pixels.")?;
            rendered[index] = Some((pixels, out_w, out_h));
        }
        let shared: Vec<RenderOutput> = outputs
            .iter()
            .zip(&alone)
            .filter(|(_, alone)| !**alone)
            .map(|(output, _)| *output)
            .collect();
        if !shared.is_empty() {
            let mut shared_streams: Vec<_> = streams
                .iter_mut()
                .zip(&alone)
                .filter(|(_, alone)| !**alone)
                .map(|(stream, _)| stream.take())
                .collect();
            let (pixels, out_w, out_h, _, _) = run(request, &shared, &mut shared_streams)?;
            let mut pixels = pixels.into_iter();
            for (slot, _) in rendered
                .iter_mut()
                .zip(&alone)
                .filter(|(_, alone)| !**alone)
            {
                let pixels = pixels
                    .next()
                    .ok_or("An export render returned too few outputs.")?;
                *slot = Some((pixels, out_w, out_h));
            }
        }
        rendered
            .into_iter()
            .map(|output| output.ok_or_else(|| "An export output was not rendered.".to_string()))
            .collect()
    }

    /// Under a compile limit exports reuse the editor's display variants.
    /// Elsewhere exports use their own variants.
    ///
    /// No `renderVersion` gates this, so existing edits take it too
    /// (coordinator decision, G76/WCC7 option 1). A compile limit exists only
    /// on AMD's Windows Vulkan driver. Released builds (up to 0.1.0-alpha.13)
    /// exported there with the unfolded export variant: a RAW default in
    /// ~98 s, a many-feature edit not at all (compiled for minutes, then lost
    /// the device, G76/WGT16). Those bytes were already given up, unreleased,
    /// when folded export variants replaced it there (WCC6, coordinator
    /// option A; they differ from the unfolded ones by a few codes), so no
    /// recipe version can bring them back on that driver; a version key here
    /// would keep only WCC6's unreleased folded bytes. Gating it everywhere
    /// instead would change new edits' exports on every driver for no gain.
    fn prefer_display_for_exports(&self) -> bool {
        #[cfg(test)]
        let forced = self
            .force_export_display
            .load(std::sync::atomic::Ordering::Relaxed);
        #[cfg(not(test))]
        let forced = false;
        forced || compile_limited()
    }

    /// The display variant an export renders with under a compile
    /// limit (`export_display_features`), compiled here if this processor
    /// has none yet: a compile of the same module the editor's processor
    /// made is answered by the pipeline cache. The Radeon 680M's driver
    /// compiled WGT16's export variant for 116 s into 9.3 GB beside the
    /// editor's 38 s for its display variant (G76/WGT18: 112 s to the file,
    /// 11 GB peak); exports and display frames now share one. If it fails to
    /// compile, the export variant renders.
    fn export_display_pipeline(
        &self,
        adjustments: &crate::image_processing::PreparedAdjustments,
        output: MainOutput,
    ) -> Result<(&wgpu::ComputePipeline, bool), String> {
        let features = export_display_features(adjustments);
        log::info!("GPU export renders with display variant {features}");
        if let Some(pipeline) = self.wait_for_display_variant(features) {
            return Ok((pipeline, true));
        }
        log::error!(
            "Display variant {features} unavailable for an export; using the export variant"
        );
        self.export_pipeline(adjustments, output)
            .map(|pipeline| (pipeline, false))
    }

    /// Display variant `features`, compiled here if this processor has none
    /// yet; `None` if it failed to compile.
    fn wait_for_display_variant(&self, features: usize) -> Option<&wgpu::ComputePipeline> {
        let mut waits = None;
        loop {
            if let Some(pipeline) = self.preview_pipelines[features].get() {
                return Some(pipeline);
            }
            if self.preview_failed[features].load(std::sync::atomic::Ordering::Acquire) {
                return None;
            }
            self.compile_preview_variant(features);
            waits.get_or_insert_with(compile_waits::CompileWait::new);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    /// The display variant the tone proxy's probes of `adjustments` (the
    /// edit itself) render with on a processor made under a compile limit:
    /// the one the edit's own picture renders with, so a probe never adds a
    /// compile. As an export variant of its own the guard probe of raised
    /// Shadows was 226k inlined expressions, over `EXPORT_INLINED_CEILING`,
    /// and every other probe a cold compile the preview waited for
    /// (GUARDCAP1). An export (`for_export`) takes the variant its recipe
    /// names (`export_display_features`), so its measures do not depend on
    /// the session; a preview any compiled one that covers the edit, as its
    /// frame does. `None` without a compile limit, and if the variant failed
    /// to compile: the probe then takes its export variant.
    fn probe_variant(
        &self,
        adjustments: &crate::image_processing::PreparedAdjustments,
        for_export: bool,
    ) -> Result<Option<ProbeVariant>, String> {
        if !self.display_shader.probe_output() || self.effect_passes.is_none() {
            return Ok(None);
        }
        #[cfg(test)]
        if processor_turns::HELD.with(std::cell::Cell::get) > 0
            && !self.probes_compiled(adjustments)
        {
            COLD_PROBES.with(|cold| cold.set(cold.get() + 1));
        }
        let features = export_display_features(adjustments);
        let mut pipeline = None;
        if !for_export {
            // The photo's own variant, not a view's (`show_clipping`).
            let mut photo = boxed_uniforms(adjustments);
            photo.global.show_clipping = 0;
            let (frame, variant) = self.preview_pipeline(&photo, false)?;
            // A general pipeline standing in has no float output.
            pipeline = variant.then_some(frame);
        }
        Ok(pipeline
            .or_else(|| self.wait_for_display_variant(features))
            .map(|pipeline| ProbeVariant {
                pipeline: pipeline.clone(),
                features,
            }))
    }

    /// Whether a preview's probes of `adjustments` render at once
    /// (`probe_variant`): always but under a compile limit, where a display
    /// variant that covers the photo has to be compiled, with Glow or
    /// Halation the terms pass too.
    fn probes_compiled(&self, adjustments: &crate::image_processing::PreparedAdjustments) -> bool {
        if !self.display_shader.probe_output() {
            return true;
        }
        let photo = export_display_features(adjustments);
        self.preview_pipelines
            .supersets(preview_features(adjustments))
            .any(|pipeline| pipeline.get().is_some())
            && (!effect_passes::EffectPasses::terms_wanted(preview_features(adjustments))
                || self
                    .effect_passes
                    .as_ref()
                    .is_some_and(|passes| passes.terms_compiled(photo)))
    }

    /// Whether the probes of `adjustments` render now without a compile, or
    /// with one nothing can bring ahead (a variant that failed to compile).
    fn probes_ready(
        &self,
        adjustments: &crate::image_processing::PreparedAdjustments,
        for_export: bool,
    ) -> Result<bool, String> {
        if compile_limited() {
            return self.ask_probe_variant(adjustments, for_export);
        }
        Ok(self.missing_probe_variants(adjustments).is_empty())
    }

    /// Asks once for the display variant the probes of `adjustments` render
    /// with, a preview's as its frame would, and with Glow or Halation for
    /// the terms pass, without waiting: whether the probes compile nothing
    /// now (a variant that failed to compile is not made again).
    fn ask_probe_variant(
        &self,
        adjustments: &crate::image_processing::PreparedAdjustments,
        for_export: bool,
    ) -> Result<bool, String> {
        let Some(passes) = self
            .effect_passes
            .as_ref()
            .filter(|_| self.display_shader.probe_output())
        else {
            return Ok(true);
        };
        // Superseded at once: a compile is started or joined and not waited
        // for. `None` while it runs.
        fn ask<T>(compile: impl FnOnce() -> Result<T, String>) -> Result<Option<T>, String> {
            match frame_supersession::supersedable(|| true, compile) {
                Ok(compiled) => Ok(Some(compiled)),
                Err(error) if is_superseded(&error) => Ok(None),
                Err(error) => Err(error),
            }
        }
        let features = export_display_features(adjustments);
        let mut compiled = false;
        if !for_export {
            let mut photo = boxed_uniforms(adjustments);
            photo.global.show_clipping = 0;
            match ask(|| self.preview_pipeline(&photo, false))? {
                // The general pipeline shows the photo; the probes need the
                // variant.
                Some((_, variant)) => compiled = variant,
                None => return Ok(false),
            }
        }
        if !compiled && self.preview_pipelines[features].get().is_none() {
            if self.preview_failed[features].load(std::sync::atomic::Ordering::Acquire) {
                return Ok(true);
            }
            self.compile_preview_variant(features);
            return Ok(false);
        }
        if !effect_passes::EffectPasses::terms_wanted(preview_features(adjustments)) {
            return Ok(true);
        }
        ask(|| passes.terms_pipeline(&self.context.device, features, false))
            .map(|terms| terms.is_some())
    }

    /// Export variant `features` folded (`display_variant_ir`: without the
    /// branches its constants and its tone bits decide), in `slot`; a
    /// variant over `EXPORT_INLINED_CEILING` is refused with a clear error
    /// instead of minutes of compiling that may lose the device.
    fn folded_export_pipeline<'a>(
        &self,
        slot: &'a std::sync::OnceLock<Option<wgpu::ComputePipeline>>,
        features: usize,
        output: MainOutput,
    ) -> Result<&'a Option<wgpu::ComputePipeline>, String> {
        let (shader, layout) = self.main_module(output);
        let constants =
            variant_constants(features, true, false, false, output == MainOutput::Deferred);
        let make_module = || {
            self.export_shaders
                .get(
                    output.high_precision(),
                    features & SHADOWS_V13_FEATURE != 0,
                    features & WHITES_V12_FEATURE != 0,
                )
                .variant_module(&constants)
        };
        // Made before the slot's compile so that the size can refuse it.
        let module = slot.get().is_none().then(make_module);
        if let Some(Ok(module)) = &module {
            let inlined = crate::display_variant_ir::inlined_size(module);
            if refuses_export(inlined) {
                log::error!(
                    "Export variant {features}: {inlined} inlined expressions, over the compile limit's {EXPORT_INLINED_CEILING}; not compiled"
                );
                return Err(rawtonic_runtime::gpu_memory::GPU_EXPORT_TOO_COMPLEX.to_string());
            }
        }
        Ok(slot.get_or_init(|| {
            compile_variant_module(
                &self.context.device,
                shader,
                module.unwrap_or_else(make_module),
                layout,
                &format!("Export variant {features}"),
                &constants,
            )
            .inspect_err(|error| {
                log::error!(
                    "Specialized export variant {features} unavailable; using the general shader: {error}"
                )
            })
            .ok()
        }))
    }

    /// The shader module and pipeline layout of `output`'s main pass.
    fn main_module(&self, output: MainOutput) -> (&wgpu::ShaderModule, &wgpu::PipelineLayout) {
        if output.high_precision() {
            (&self.high_precision_shader, &self.high_precision_layout)
        } else {
            (&self.preview_shader, &self.preview_layout)
        }
    }

    /// The general pipeline without the edge pass or the noise profile.
    fn plain_pipeline(&self, output: MainOutput) -> Result<&wgpu::ComputePipeline, String> {
        match output {
            MainOutput::EightBit => self.main_pipeline.wait(),
            MainOutput::SixteenBit => self
                .high_precision_pipeline
                .get_or_init(|| {
                    self.compile_general(
                        "High Precision Compute Pipeline",
                        output,
                        &[("EDGE_NR", 0.0), ("LUMA_PROFILE", 0.0)],
                    )
                })
                .as_ref()
                .map_err(Clone::clone),
            MainOutput::Deferred => self.deferred_pipeline.wait(),
        }
    }

    /// Compiles `main` for `output` with `constants` besides its own.
    fn compile_general(
        &self,
        label: &str,
        output: MainOutput,
        constants: &[(&str, f64)],
    ) -> Result<wgpu::ComputePipeline, String> {
        let (shader, layout) = self.main_module(output);
        let constants: Vec<(&str, f64)> = output
            .constants()
            .iter()
            .copied()
            .chain(output.high_precision().then_some(LEGACY_DETAIL))
            .chain(constants.iter().copied())
            .collect();
        create_compute_pipeline(
            &self.context.device,
            &wgpu::ComputePipelineDescriptor {
                label: Some(label),
                layout: Some(layout),
                module: shader,
                entry_point: Some("main"),
                compilation_options: wgpu::PipelineCompilationOptions {
                    constants: &constants,
                    ..Default::default()
                },
                cache: None,
            },
            CompileWeight::Heavy,
        )
    }

    /// The general pipeline for `adjustments`: with the luminance noise
    /// reduction's edge-preserving pass for noisy photos (see
    /// `LUMA_NR_EDGE_NOISE_START`), else the one compiled without it.
    fn general_pipeline(
        &self,
        adjustments: &AllAdjustments,
        output: MainOutput,
    ) -> Result<&wgpu::ComputePipeline, String> {
        if needs_feature_pipeline(adjustments) {
            return self.range2_pipeline(adjustments, output);
        }
        if adjustments.global.region_curve_active[1] != 0 {
            return self.long_curve_pipeline(adjustments, output);
        }
        #[cfg(test)]
        if self
            .force_plain_noise_reduction
            .load(std::sync::atomic::Ordering::Relaxed)
        {
            return self.plain_pipeline(output);
        }
        let edge = edge_noise_reduction(adjustments);
        let edge_nr = if edge { 1.0 } else { 0.0 };
        if adjustments.global.luma_noise_profile[0][0] > 0.0 {
            return match self.profile_pipelines[output.index()][usize::from(edge)]
                .get_or_init(|| {
                    self.compile_general(
                        "Compute Pipeline (luminance noise profile)",
                        output,
                        &[("EDGE_NR", edge_nr), ("LUMA_PROFILE", 1.0)],
                    )
                    .inspect_err(|error| {
                        log::error!("Luminance noise profile pipeline unavailable: {error}")
                    })
                    .ok()
                })
                .as_ref()
            {
                Some(pipeline) => Ok(pipeline),
                None => self.plain_pipeline(output),
            };
        }
        if !edge {
            return self.plain_pipeline(output);
        }
        match self.edge_pipelines[output.index()]
            .get_or_init(|| {
                self.compile_general(
                    "Compute Pipeline (edge-preserving noise reduction)",
                    output,
                    &[("EDGE_NR", 1.0), ("LUMA_PROFILE", 0.0)],
                )
                .inspect_err(|error| {
                    log::error!("Edge-preserving noise reduction unavailable: {error}")
                })
                .ok()
            })
            .as_ref()
        {
            Some(pipeline) => Ok(pipeline),
            None => self.plain_pipeline(output),
        }
    }

    /// `general_pipeline` for recipes whose global curves come from their
    /// table (`LONG_CURVES`); separate pipelines, so the others' exports
    /// keep their bits.
    fn long_curve_pipeline(
        &self,
        adjustments: &AllAdjustments,
        output: MainOutput,
    ) -> Result<&wgpu::ComputePipeline, String> {
        let edge = edge_noise_reduction(adjustments);
        let profile = adjustments.global.luma_noise_profile[0][0] > 0.0;
        let on = |enabled: bool| if enabled { 1.0 } else { 0.0 };
        match self.long_curve_pipelines[output.index()][usize::from(profile)][usize::from(edge)]
            .get_or_init(|| {
                self.compile_general(
                    "Compute Pipeline (curve table)",
                    output,
                    &[
                        ("EDGE_NR", on(edge)),
                        ("LUMA_PROFILE", on(profile)),
                        ("LONG_CURVES", 1.0),
                    ],
                )
                .inspect_err(|error| log::error!("Curve table pipeline unavailable: {error}"))
                .ok()
            })
            .as_ref()
        {
            Some(pipeline) => Ok(pipeline),
            // The plain pipeline would render only the first 16 points.
            None => Err("Curve table pipeline unavailable".to_string()),
        }
    }

    /// `general_pipeline` for recipes with a range-2 Relight light or
    /// response 7's Masking, with the curve table and noise passes the recipe
    /// needs; separate pipelines, so the others' exports keep their bits.
    fn range2_pipeline(
        &self,
        adjustments: &AllAdjustments,
        output: MainOutput,
    ) -> Result<&wgpu::ComputePipeline, String> {
        let edge = edge_noise_reduction(adjustments);
        let profile = adjustments.global.luma_noise_profile[0][0] > 0.0;
        let long = adjustments.global.region_curve_active[1] != 0;
        let level = relight_range_level(adjustments);
        let sharpen = sharpen_level(adjustments);
        let tone = tone_level(adjustments);
        let vibrance = vibrance_level(adjustments);
        let hsl = hsl_v2(adjustments);
        let presence = presence_v3(adjustments);
        let structure_v4 = structure_v4(adjustments);
        let clarity_lower = clarity_lower(adjustments);
        let dehaze = dehaze_v2(adjustments);
        let dehaze3 = dehaze_v3(adjustments);
        let on = |enabled: bool| if enabled { 1.0 } else { 0.0 };
        let slot = if clarity_lower {
            &self.clarity_lower_general_pipelines[clarity_lower_slot(
                mixer_feature_slot(
                    output.index(),
                    vibrance,
                    tone,
                    sharpen,
                    level,
                    long,
                    profile,
                    edge,
                    hsl,
                    presence,
                    dehaze,
                    dehaze3,
                ),
                structure_v4,
            )]
        } else if structure_v4 {
            &self.structure_v4_general_pipelines[mixer_feature_slot(
                output.index(),
                vibrance,
                tone,
                sharpen,
                level,
                long,
                profile,
                edge,
                hsl,
                presence,
                dehaze,
                dehaze3,
            )]
        } else if hsl || presence || dehaze || dehaze3 {
            &self.mixer_feature_pipelines[mixer_feature_slot(
                output.index(),
                vibrance,
                tone,
                sharpen,
                level,
                long,
                profile,
                edge,
                hsl,
                presence,
                dehaze,
                dehaze3,
            )]
        } else {
            &range2_tone_slots(&self.range2_pipelines[output.index()][vibrance][tone])[sharpen]
                [level][usize::from(long)][usize::from(profile)][usize::from(edge)]
        };
        match slot
            .get_or_init(|| {
                self.compile_general(
                    "Compute Pipeline (relight range 2, sharpening 7)",
                    output,
                    &[
                        ("EDGE_NR", on(edge)),
                        ("LUMA_PROFILE", on(profile)),
                        ("LONG_CURVES", on(long)),
                        ("RELIGHT_RANGE2", on(level >= 1)),
                        ("RELIGHT_RANGE3", on(level >= 2)),
                        ("RELIGHT_RANGE4", on(level >= 3)),
                        ("SHARPEN_V7", on(sharpen == 1)),
                        ("SHARPEN_V8", on(sharpen == 2)),
                        ("WHITES_V12", on(tone & 1 != 0)),
                        ("SHADOWS_V13", on(tone & 2 != 0)),
                        ("HIGHLIGHTS_V14", on(tone & 4 != 0)),
                        ("VIBRANCE_V2", on(vibrance >= 1)),
                        ("VIBRANCE_V3", on(vibrance == 2)),
                        ("BLACKS_V16", on(tone & 8 != 0)),
                        ("SHADOWS_V19", on(tone & 16 != 0)),
                        ("SHADOWS_V20", on(tone & 32 != 0)),
                        ("WHITES_V22", on(tone & 64 != 0)),
                        ("ANCHOR_V23", on(tone & 128 != 0)),
                        ("BASE_COLOUR", on(tone & 256 != 0)),
                        ("HIGHLIGHTS_V24", on(tone & 512 != 0)),
                        ("COLOR_NR_V12", on(tone & 1024 != 0)),
                        ("PATH_TO_WHITE", on(tone & 2048 != 0)),
                        ("EDGE_LEVEL_V25", on(tone & 4096 != 0)),
                        ("SHADOWS_EXPOSURE_V26", on(tone & 8192 != 0)),
                        ("SCENE_LOOK_FIRST", on(tone & 16384 != 0)),
                        ("CA_SUBPIXEL", on(tone & 32768 != 0)),
                        ("SHADOWS_V27", on(tone & 65536 != 0)),
                        ("SHADOWS_V28", on(tone & 131072 != 0)),
                        ("HSL_V2", on(hsl)),
                        ("PRESENCE_V3", on(presence)),
                        ("STRUCTURE_V4", on(structure_v4)),
                        ("CLARITY_LOWER", on(clarity_lower)),
                        ("DEHAZE_V2", on(dehaze)),
                        ("DEHAZE_V3", on(dehaze3)),
                    ],
                )
                .inspect_err(|error| log::error!("Feature pipeline unavailable: {error}"))
                .ok()
            })
            .as_ref()
        {
            Some(pipeline) => Ok(pipeline),
            // The plain pipeline would render the lights in the first ranges
            // and response 7's Masking as response 5's.
            None => Err("Feature pipeline unavailable".to_string()),
        }
    }

    /// Writes the global curve table into `curve_luts_buffer`'s first slot
    /// unless it is there already.
    fn update_curve_table(&self, table: &Arc<Vec<[f32; 4]>>) {
        let mut loaded = self
            .curve_table_loaded
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if loaded
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, table) || current == table)
        {
            return;
        }
        self.context
            .queue
            .write_buffer(&self.curve_luts_buffer, 0, bytemuck::cast_slice(table));
        *loaded = Some(Arc::clone(table));
    }

    /// Test shorthand for the exact export shader on readback jobs.
    #[cfg(test)]
    fn run(
        &self,
        input_texture_view: &wgpu::TextureView,
        width: u32,
        height: u32,
        request: RenderRequest,
        output_to_display: bool,
        output_precision: RenderOutputPrecision,
    ) -> Result<(RenderedPixels, u32, u32, u32, u32), String> {
        self.run_with_shader(
            input_texture_view,
            width,
            height,
            request,
            output_to_display,
            output_precision,
            ReadbackShader::Export,
            None,
        )
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    fn run_with_shader(
        &self,
        input_texture_view: &wgpu::TextureView,
        width: u32,
        height: u32,
        request: RenderRequest,
        output_to_display: bool,
        output_precision: RenderOutputPrecision,
        readback_shader: ReadbackShader,
        chroma: Option<(&wgpu::TextureView, &wgpu::TextureView)>,
    ) -> Result<(RenderedPixels, u32, u32, u32, u32), String> {
        self.run_in_window(
            input_texture_view,
            width,
            height,
            Roi {
                x: 0,
                y: 0,
                width,
                height,
            },
            request,
            output_to_display,
            output_precision,
            readback_shader,
            chroma,
            None,
            None,
        )
    }

    /// Renders a `width` x `height` photo whose input texture (and mask
    /// bitmaps) hold only `window` of it. The output is `request.roi`, which
    /// must lie in the window far enough from its edges that every read stays
    /// inside it (see [`plan_render_windows`]); the pixels then equal those of
    /// a render from the whole photo. Light flare needs the photo's
    /// `flare_samples` ([`create_flare_samples_texture`]) then.
    #[allow(clippy::too_many_arguments)]
    fn run_in_window(
        &self,
        input_texture_view: &wgpu::TextureView,
        width: u32,
        height: u32,
        window: Roi,
        request: RenderRequest,
        output_to_display: bool,
        output_precision: RenderOutputPrecision,
        readback_shader: ReadbackShader,
        chroma: Option<(&wgpu::TextureView, &wgpu::TextureView)>,
        flare_samples: Option<&wgpu::TextureView>,
        uploaded_masks: Option<&UploadedMasks>,
    ) -> Result<(RenderedPixels, u32, u32, u32, u32), String> {
        let (mut pixels, out_width, out_height, x, y) = self.render_window(
            input_texture_view,
            width,
            height,
            window,
            request,
            output_to_display,
            output_precision,
            readback_shader,
            chroma,
            flare_samples,
            uploaded_masks,
            &[],
            &mut [],
            false,
            None,
            None,
        )?;
        Ok((pixels.remove(0), out_width, out_height, x, y))
    }

    /// A tone proxy probe render of `adjustments` on a downsampled proxy
    /// source (`width` × `height`), read back as 16-bit RGBA; with display
    /// variant `variant` (`probe_variant`) or its own export variant.
    fn render_tone_probe(
        &self,
        proxy_view: &wgpu::TextureView,
        width: u32,
        height: u32,
        adjustments: crate::image_processing::PreparedAdjustments,
        variant: Option<&ProbeVariant>,
        step_blurs: Option<&Mutex<BlurCache>>,
    ) -> Result<Vec<u16>, String> {
        let (mut pixels, ..) = self.render_window(
            proxy_view,
            width,
            height,
            Roi {
                x: 0,
                y: 0,
                width,
                height,
            },
            RenderRequest {
                adjustments,
                mask_bitmaps: &[],
                lut: None,
                roi: None,
            },
            false,
            RenderOutputPrecision::SixteenBit,
            ReadbackShader::Export,
            None,
            None,
            None,
            &[],
            &mut [],
            false,
            variant,
            step_blurs,
        )?;
        let RenderedPixels::U16(pixels) = pixels.remove(0) else {
            return Err("The tone proxy render returned no 16-bit pixels.".to_string());
        };
        Ok(pixels)
    }

    /// The tone proxy measures `adjustments` still needs: tone version 29's
    /// Whites/Blacks anchors `(H, T)` on `tone`, tone version 30's guard step
    /// on `guard` (downsampled proxy sources with their sizes,
    /// `tone_proxy::dims` and `tone_proxy::GUARD_LONG_EDGE`). The guard reads
    /// the edit with its Whites and Blacks, so it is measured after the
    /// anchors, with them. `for_export`: `probe_variant`.
    fn measure_tone_proxy_on_views(
        &self,
        adjustments: &crate::image_processing::PreparedAdjustments,
        tone: Option<(&wgpu::TextureView, u32, u32)>,
        guard: Option<(&wgpu::TextureView, u32, u32)>,
        for_export: bool,
    ) -> Result<crate::image_processing::ToneProxyMeasures, String> {
        Ok(self
            .probe_tone_proxy_on_views(adjustments, tone, guard, for_export, &|| true)?
            .measures())
    }

    /// The GPU part of [`Self::measure_tone_proxy_on_views`]: the anchors
    /// and the guard probe's renders, without the CPU guard search. Ends
    /// with [`FRAME_SUPERSEDED`] between two of them once `wanted` is false.
    fn probe_tone_proxy_on_views(
        &self,
        adjustments: &crate::image_processing::PreparedAdjustments,
        tone: Option<(&wgpu::TextureView, u32, u32)>,
        guard: Option<(&wgpu::TextureView, u32, u32)>,
        for_export: bool,
        wanted: &dyn Fn() -> bool,
    ) -> Result<ToneProxyProbes, String> {
        let variant = if adjustments.uniforms.needs_tone_proxy() {
            self.probe_variant(adjustments, for_export)?
        } else {
            None
        };
        let variant = variant.as_ref();
        probe_tone_proxy(
            adjustments,
            &mut || self.probe_anchors(adjustments, tone, variant, None),
            &mut |with_anchors, pass| {
                still_wanted(wanted)?;
                self.probe_guard(with_anchors, guard, pass, variant, None)
            },
        )
    }

    /// Tone version 29's anchors, one probe render on `tone` with
    /// `variant` (`probe_variant`).
    fn probe_anchors(
        &self,
        adjustments: &crate::image_processing::PreparedAdjustments,
        tone: Option<(&wgpu::TextureView, u32, u32)>,
        variant: Option<&ProbeVariant>,
        step_blurs: Option<&Mutex<BlurCache>>,
    ) -> Result<(f64, f64), String> {
        let (view, width, height) =
            tone.ok_or_else(|| "The Whites/Blacks anchors need a proxy.".to_string())?;
        let proxy = crate::tone_proxy::build_proxy_adjustments(adjustments);
        let pixels = self.render_tone_probe(view, width, height, proxy, variant, step_blurs)?;
        crate::tone_proxy::anchors_from_u16_rgba(&pixels)
            .ok_or_else(|| "The Whites/Blacks anchor render has no finite pixel.".to_string())
    }

    /// Pass `pass` (0 or 1) of tone version 30's guard probe on `guard`
    /// with `variant` (`probe_variant`).
    fn probe_guard(
        &self,
        with_anchors: &crate::image_processing::PreparedAdjustments,
        guard: Option<(&wgpu::TextureView, u32, u32)>,
        pass: u32,
        variant: Option<&ProbeVariant>,
        step_blurs: Option<&Mutex<BlurCache>>,
    ) -> Result<GuardPass, String> {
        let (view, width, height) =
            guard.ok_or_else(|| "The Highlights/Shadows guard needs a proxy.".to_string())?;
        let probe = crate::tone_proxy::build_guard_adjustments(with_anchors, pass);
        Ok(GuardPass {
            pixels: self.render_tone_probe(view, width, height, probe, variant, step_blurs)?,
            width,
            height,
        })
    }

    /// The tone proxy measures on a CPU image (the whole photo), downsampled
    /// here; on this already locked processor. `for_export`:
    /// `probe_variant`.
    fn measure_tone_proxy_on_cpu_image(
        &self,
        image: &DynamicImage,
        adjustments: &crate::image_processing::PreparedAdjustments,
        for_export: bool,
    ) -> Result<crate::image_processing::ToneProxyMeasures, String> {
        let u = &adjustments.uniforms;
        let tone = u
            .needs_whites_blacks_anchors()
            .then(|| {
                upload_tone_proxy(
                    &self.context,
                    &crate::tone_proxy::area_downsample_cpu(image),
                )
            })
            .transpose()?;
        let guard = u
            .needs_highlights_shadows_guard()
            .then(|| {
                upload_tone_proxy(
                    &self.context,
                    &crate::tone_proxy::area_downsample_cpu_to(
                        image,
                        crate::tone_proxy::GUARD_LONG_EDGE,
                    ),
                )
            })
            .transpose()?;
        self.measure_tone_proxy_on_views(
            adjustments,
            tone.as_ref().map(|i| (&i.view, i.width, i.height)),
            guard.as_ref().map(|i| (&i.view, i.width, i.height)),
            for_export,
        )
    }

    /// The specialized export variants of `adjustments`' tone proxy probe
    /// renders (`probe_tone_proxy_on_views`) this processor has not compiled
    /// yet. The guard probes' variants are planned without the anchors,
    /// which set no feature; a variant planned wrong only compiles in the
    /// render, as before. None under a compile limit, where the probes take
    /// a display variant (`probe_variant`).
    fn missing_probe_variants(
        &self,
        adjustments: &crate::image_processing::PreparedAdjustments,
    ) -> Vec<ProbeVariantCompile> {
        if compile_limited() {
            return Vec::new();
        }
        let u = &adjustments.uniforms;
        let mut probes = Vec::new();
        if u.needs_whites_blacks_anchors() {
            probes.push(crate::tone_proxy::build_proxy_adjustments(adjustments));
        }
        if u.needs_highlights_shadows_guard() {
            for pass in [0, 1] {
                probes.push(crate::tone_proxy::build_guard_adjustments(
                    adjustments,
                    pass,
                ));
            }
        }
        let (shader, layout) = self.main_module(MainOutput::SixteenBit);
        let mut missing: Vec<ProbeVariantCompile> = Vec::new();
        for mut probe in probes {
            // As `render_window` prepares a probe's request: no look
            // table, no chroma pyramid.
            probe.uniforms.global.has_lut = 0;
            set_anchor_v23_segments(&mut probe.uniforms);
            probe.uniforms.global.color_noise[0] = 0.0;
            let Some(features) = export_variant(&probe, false, export_detail_pass(&probe)) else {
                continue;
            };
            if self.high_precision_export_pipelines[features]
                .get()
                .is_none()
                && !missing.iter().any(|m| m.features == features)
            {
                missing.push(ProbeVariantCompile {
                    device: Arc::clone(&self.context.device),
                    shader: shader.clone(),
                    layout: layout.clone(),
                    features,
                });
            }
        }
        missing
    }

    /// Keeps `pipeline`, compiled for `variant` without this processor, as
    /// its own export variant; not if the processor was replaced meanwhile.
    fn keep_probe_variant(&self, variant: &ProbeVariantCompile, pipeline: wgpu::ComputePipeline) {
        let (shader, layout) = self.main_module(MainOutput::SixteenBit);
        if Arc::ptr_eq(&self.context.device, &variant.device)
            && *shader == variant.shader
            && *layout == variant.layout
        {
            // Compiled meanwhile by a render: that one stays.
            let _ = self.high_precision_export_pipelines[variant.features].set(Some(pipeline));
        }
    }

    /// The whole photo `input_view` (`width` × `height`) downsampled on the
    /// GPU to `long_edge` (kept in `slot`), or the photo itself where it is
    /// no larger.
    fn tone_proxy_view<'a>(
        &self,
        slot: &'a mut Option<crate::tone_proxy::ToneProxyInput>,
        input_view: &'a wgpu::TextureView,
        width: u32,
        height: u32,
        long_edge: u32,
    ) -> Result<(&'a wgpu::TextureView, u32, u32), String> {
        let (pw, ph) = crate::tone_proxy::dims_to(width, height, long_edge);
        if (pw, ph) == (width, height) {
            return Ok((input_view, pw, ph));
        }
        if slot.is_none() {
            let downsample = self
                .tone_proxy_downsample
                .get_or_init(|| crate::tone_proxy::DownsamplePipeline::new(&self.context.device));
            *slot = Some(upload_tone_proxy(
                &self.context,
                &downsample.run(&self.context, input_view, width, height, long_edge)?,
            )?);
        }
        let input = slot.as_ref().expect("proxy input just set");
        Ok((&input.view, input.width, input.height))
    }

    /// The tone proxy measures of the whole photo `input_view` (`width` ×
    /// `height`), downsampled on the GPU (or proxies cached for it).
    /// `for_export`: `probe_variant`.
    fn measure_tone_proxy_from_view(
        &self,
        input_view: &wgpu::TextureView,
        width: u32,
        height: u32,
        adjustments: &crate::image_processing::PreparedAdjustments,
        cached: Option<&mut crate::tone_proxy::ToneProxyCache>,
        for_export: bool,
    ) -> Result<crate::image_processing::ToneProxyMeasures, String> {
        Ok(self
            .probe_tone_proxy_from_view(input_view, width, height, adjustments, cached, for_export)?
            .measures())
    }

    /// The GPU part of [`Self::measure_tone_proxy_from_view`], without the
    /// CPU guard search.
    fn probe_tone_proxy_from_view(
        &self,
        input_view: &wgpu::TextureView,
        width: u32,
        height: u32,
        adjustments: &crate::image_processing::PreparedAdjustments,
        cached: Option<&mut crate::tone_proxy::ToneProxyCache>,
        for_export: bool,
    ) -> Result<ToneProxyProbes, String> {
        let u = &adjustments.uniforms;
        let (mut own_tone, mut own_guard) = (None, None);
        let (tone_slot, guard_slot) = match cached {
            Some(cache) => (&mut cache.input, &mut cache.guard_input),
            None => (&mut own_tone, &mut own_guard),
        };
        let tone = if u.needs_whites_blacks_anchors() {
            Some(self.tone_proxy_view(
                tone_slot,
                input_view,
                width,
                height,
                crate::tone_proxy::LONG_EDGE,
            )?)
        } else {
            None
        };
        let guard = if u.needs_highlights_shadows_guard() {
            Some(self.tone_proxy_view(
                guard_slot,
                input_view,
                width,
                height,
                crate::tone_proxy::GUARD_LONG_EDGE,
            )?)
        } else {
            None
        };
        self.probe_tone_proxy_on_views(adjustments, tone, guard, for_export, &|| true)
    }

    /// The key `adjustments`' tone proxy measures are cached under
    /// (`ToneProxyCache`). `for_export`: `probe_variant`.
    fn tone_proxy_key(
        &self,
        adjustments: &crate::image_processing::PreparedAdjustments,
        for_export: bool,
    ) -> u64 {
        let key = crate::tone_proxy::measures_key(adjustments);
        if !for_export || !self.display_shader.probe_output() {
            return key;
        }
        // Two recipes of one photo can share the measures' inputs but
        // not the display variant that measures them: each export takes
        // its own, as when it renders alone.
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        (key, export_display_features(adjustments)).hash(&mut hasher);
        hasher.finish()
    }

    /// Sets the tone proxy measures of `adjustments` (tone version 29's
    /// Whites/Blacks tables, tone version 30's guard step) from the image
    /// `cache` holds (the whole photo), measured once per recipe state they
    /// depend on. `for_export`: `probe_variant`.
    fn ensure_tone_proxy_cached(
        &self,
        cache: &mut GpuImageCache,
        adjustments: &mut crate::image_processing::PreparedAdjustments,
        for_export: bool,
    ) -> Result<(), String> {
        if !crate::tone_proxy::needs_proxy(&adjustments.uniforms) {
            return Ok(());
        }
        let key = self.tone_proxy_key(adjustments, for_export);
        let proxy_cache = cache.tone_proxy.get_or_insert_default();
        let measures = match proxy_cache.get(key) {
            Some(measures) => measures,
            None => {
                let measures = self.measure_tone_proxy_from_view(
                    &cache.texture_view,
                    cache.width,
                    cache.height,
                    adjustments,
                    Some(&mut **proxy_cache),
                    for_export,
                )?;
                proxy_cache.insert(key, measures);
                measures
            }
        };
        adjustments.uniforms.set_tone_proxy(measures);
        Ok(())
    }

    /// [`Self::run_in_window`], or with `outputs` an export render that runs
    /// the main pass once (`DEFER_OUTPUT`) and encodes it for each output
    /// (`encode_deferred`); then `output_precision` and the request's output
    /// space are not used. One rendering per output, in order, then with
    /// `readback_analytics` (an 8-bit CPU readback) its `analytics_output`.
    /// Display frames always write theirs to the display targets. `probe`:
    /// the display variant a tone proxy probe renders with
    /// (`probe_variant`). `step_blurs`: the fields a background render's
    /// steps share (`MeasuredSource`).
    #[allow(clippy::too_many_arguments)]
    fn render_window(
        &self,
        input_texture_view: &wgpu::TextureView,
        width: u32,
        height: u32,
        window: Roi,
        request: RenderRequest,
        output_to_display: bool,
        output_precision: RenderOutputPrecision,
        readback_shader: ReadbackShader,
        chroma: Option<(&wgpu::TextureView, &wgpu::TextureView)>,
        flare_samples: Option<&wgpu::TextureView>,
        uploaded_masks: Option<&UploadedMasks>,
        outputs: &[RenderOutput],
        streams: &mut [Option<RowStream<'_>>],
        readback_analytics: bool,
        probe: Option<&ProbeVariant>,
        step_blurs: Option<&Mutex<BlurCache>>,
    ) -> Result<(Vec<RenderedPixels>, u32, u32, u32, u32), String> {
        // A frame for the window holds idle compiles back at the start until
        // it has every pipeline it needs, its effect passes' too
        // (`StartWindow`).
        let first_frame = self
            .idle_compiles
            .as_ref()
            .filter(|_| output_to_display)
            .map(|idle| (&idle.0, idle.0.frame_waits()));
        let mut request = request;
        if request.lut.is_none() {
            // A recipe whose LUT file did not load renders without it, not
            // through the empty placeholder table (black). From RapidRAW
            // e814aa962 (Timon Käch, AGPL-3.0).
            request.adjustments.uniforms.global.has_lut = 0;
        }
        set_anchor_v23_segments(&mut request.adjustments.uniforms);
        let tile_size = self.render_tile_size(&request.adjustments, output_to_display);
        if chroma.is_none() {
            // No chroma pyramid: the cross-bilateral colour noise reduction.
            request.adjustments.uniforms.global.color_noise[0] = 0.0;
        }
        let whole_photo = window
            == Roi {
                x: 0,
                y: 0,
                width,
                height,
            };
        if !whole_photo && request.roi.is_none() {
            return Err("A render from a photo window needs a region.".to_string());
        }
        // Tone version 29's Whites/Blacks: a whole photo whose caller did
        // not measure the anchors measures them here; a window cannot
        // (they belong to the whole photo) and renders without.
        if whole_photo && crate::tone_proxy::needs_proxy(&request.adjustments.uniforms) {
            let measures = self.measure_tone_proxy_from_view(
                input_texture_view,
                width,
                height,
                &request.adjustments,
                None,
                readback_shader == ReadbackShader::Export,
            )?;
            request.adjustments.uniforms.set_tone_proxy(measures);
        }
        // Tone version 29's anchor probe and tone version 30's guard probe
        // store measures, not colours: read back as written.
        let anchor_probe = matches!(
            request.adjustments.global.output_space[3],
            crate::image_processing::WHITES_BLACKS_PROBE
                | crate::image_processing::HLSH_GUARD_PROBE
        );
        // The flare map reads the whole photo: windows bring its samples.
        let flare_source = if whole_photo {
            Some(input_texture_view)
        } else {
            flare_samples
        };
        if request.adjustments.global.flare_amount > 0.0 && flare_source.is_none() {
            return Err(FLARE_WINDOW_ERROR.to_string());
        }
        let source_window = [window.x, window.y, width, height];
        // Under a compile limit an 8-bit export renders with the editor's
        // display variant (`export_display_pipeline`), its output written by
        // the main pass as display frames write theirs.
        let export_display = readback_shader == ReadbackShader::Export
            && !output_to_display
            && !anchor_probe
            && outputs.is_empty()
            && output_precision == RenderOutputPrecision::EightBit
            && request.adjustments.global.region_curve_active[1] == 0
            && self.prefer_display_for_exports();
        // Other compile-limited exports use the display main pass and
        // write float colours for the finish pass to encode.
        let export_with_display_finish = readback_shader == ReadbackShader::Export
            && !output_to_display
            && !anchor_probe
            && !export_display
            && self.effect_passes.is_some()
            && self.prefer_display_for_exports();
        let display_shader = output_to_display
            || export_display
            || export_with_display_finish
            || probe.is_some()
            || (matches!(
                readback_shader,
                ReadbackShader::Display
                    | ReadbackShader::Checked(_)
                    | ReadbackShader::Preview
                    | ReadbackShader::PreviewPinned(_)
            ) && output_precision == RenderOutputPrecision::EightBit);
        let retain_intermediates = output_to_display
            || (matches!(
                readback_shader,
                ReadbackShader::Preview | ReadbackShader::PreviewPinned(_)
            ) && output_precision == RenderOutputPrecision::EightBit);
        let device = &self.context.device;
        let queue = &self.context.queue;
        // A placed display frame owns just the output rectangle. Shader
        // coordinates and tile origins stay in the whole photo.
        let target = display_extent(width, height, &request);
        let display_targets =
            output_to_display.then(|| self.display_targets(target.width, target.height));
        let scale = (width.min(height) as f32) / 1080.0;
        const MAX_MASK_BINDINGS: u32 = 1;
        // Thumbnail/export work must not evict the source-dependent preview
        // intermediates immediately after the editor saves a released slider.
        let background_blur_cache = Mutex::new(BlurCache::default());
        let blur_cache = if retain_intermediates {
            &self.blur_cache
        } else {
            step_blurs.unwrap_or(&background_blur_cache)
        };
        // Only a whole preview raises the budget: a region of a photo leaves
        // the tiles of every place it was panned over behind, which a larger
        // budget would only keep longer.
        let blur_budget = if request.adjustments.photo_placement.is_none() {
            blur_cache_budget(width, height, self.shared_memory)
        } else {
            BLUR_CACHE_BYTES
        };
        let blur_pixels = u64::from(window.width) * u64::from(window.height);
        // A region leaves the caches of whole previews behind.
        let region_kept = region_room(self.shared_memory).filter(|_| {
            output_to_display
                && request.adjustments.photo_placement.is_some()
                && request.adjustments.whole_blur_radius
        });
        let blur_room = BlurRoom {
            bytes: match region_kept {
                Some(room) => room,
                // One input's fields at a time.
                None if !retain_intermediates => 0,
                None if request.adjustments.photo_placement.is_none() => {
                    blur_cache_room(self.shared_memory)
                }
                None => 0,
            },
            role: match (region_kept, request.adjustments.region_frame) {
                (None, _) => CacheRole::Whole,
                (Some(_), None) => CacheRole::Drag,
                (Some(_), Some(_)) => CacheRole::Settled,
            },
        };
        if region_kept.is_some() {
            blur_cache.lock().unwrap_or_else(|e| e.into_inner()).render += 1;
        }

        #[cfg(test)]
        let force_full_preparation = self
            .force_full_preparation
            .load(std::sync::atomic::Ordering::Relaxed);
        #[cfg(not(test))]
        let force_full_preparation = false;
        #[cfg(test)]
        let force_general_pipeline = self
            .force_general_pipeline
            .load(std::sync::atomic::Ordering::Relaxed);
        #[cfg(not(test))]
        let force_general_pipeline = false;
        let force_general_pipeline = force_general_pipeline
            || matches!(readback_shader, ReadbackShader::Checked(check) if check.general);
        // The sharpening and clipping views only with their own display
        // variant: until that is compiled (or on any other path) the frame
        // shows the photo, and the detail pass and its cache key must not
        // produce the mask marks. The clipping view shows that side's
        // clipping warning meanwhile, which every variant draws.
        let view = request.adjustments.uniforms.global.show_clipping;
        if uses_view_variant(view)
            && !(display_shader
                && !force_full_preparation
                && !force_general_pipeline
                && self.sharpen_view_ready(&request.adjustments.uniforms))
        {
            request.adjustments.uniforms.global.show_clipping = match view {
                crate::image_processing::CLIPPING_VIEW_HIGHLIGHTS => {
                    crate::image_processing::SHOW_CLIPPING_HIGHLIGHTS
                }
                crate::image_processing::CLIPPING_VIEW_SHADOWS => {
                    crate::image_processing::SHOW_CLIPPING_SHADOWS
                }
                _ => 0,
            };
        }
        if output_precision == RenderOutputPrecision::SixteenBit && output_to_display {
            return Err(
                "High-precision GPU output is only supported for CPU-readback renders.".to_string(),
            );
        }

        // A CPU-readback export encodes its output in its own pass, as the
        // outputs of one render for several do, so both give the same bytes
        // on every backend (NVIDIA compiled the gamut mapping inside `main`
        // differently from `encode_deferred`). Not versioned: Metal's bytes do
        // not change, and on NVIDIA only `renderVersion` 4 (gamut mapping, in
        // no release yet) changes, whose single exports did not match its
        // exports of several outputs before.
        let own_output;
        let outputs = if outputs.is_empty()
            && !output_to_display
            && readback_shader == ReadbackShader::Export
            && !export_display
            // The anchor probe stores its bits from `main` itself.
            && !anchor_probe
        {
            own_output = [RenderOutput {
                precision: output_precision,
                output_space: request.adjustments.global.output_space,
                output_matrix: request.adjustments.global.output_matrix,
            }];
            &own_output[..]
        } else {
            outputs
        };
        let deferred = !outputs.is_empty();
        if deferred && (output_to_display || readback_shader != ReadbackShader::Export) {
            return Err("Several outputs of one render are only made for exports.".to_string());
        }
        let high_precision_tile =
            (!deferred && probe.is_none() && output_precision == RenderOutputPrecision::SixteenBit)
                .then(|| self.high_precision_tile(tile_size));
        let high_precision_layout = deferred || high_precision_tile.is_some();
        if readback_analytics && (output_to_display || high_precision_layout) {
            return Err("Analytics read back only 8-bit CPU renders.".to_string());
        }
        // Display frames keep their analytics image with the working texture.
        let analytics_tile =
            (output_to_display || readback_analytics).then(|| self.tile_analytics());
        // An export with its detail stage in the detail pass and the main
        // pass's variant without it (`export_detail_pass`).
        let export_detail = (readback_shader == ReadbackShader::Export
            && !output_to_display
            && !export_display
            && !export_with_display_finish
            && probe.is_none()
            && !force_full_preparation
            && !force_general_pipeline)
            .then(|| self.export_detail_pipeline(&request.adjustments))
            .flatten();
        let detail_pass = export_detail.is_some();
        // Whether the pipeline is a display variant: with the effect passes
        // a main pass, which the finish pass follows.
        let mut display_variant = false;
        let probe_tile = probe
            .and(self.effect_passes.as_ref())
            .map(|passes| passes.colour_tile(self));
        let (
            mut output_pipeline,
            output_bgl,
            output_tile_texture,
            output_tile_view,
            bytes_per_pixel,
        ) = if let Some((probe, tile)) = probe.zip(probe_tile) {
            // The main pass stores the probe in the float colour tile
            // (`with_probe_output`), not in its 8-bit output.
            display_variant = true;
            (
                &probe.pipeline,
                &self.main_bgl,
                &tile.texture,
                &self.tile_output_texture_view,
                16,
            )
        } else if deferred {
            let tile = self.deferred_tile(tile_size);
            (
                if force_full_preparation || force_general_pipeline {
                    self.general_pipeline(&request.adjustments, MainOutput::Deferred)?
                } else if export_with_display_finish {
                    let (pipeline, variant) =
                        self.export_display_pipeline(&request.adjustments, MainOutput::Deferred)?;
                    display_variant = variant;
                    pipeline
                } else {
                    self.export_pipeline_with(
                        &request.adjustments,
                        MainOutput::Deferred,
                        detail_pass,
                    )?
                },
                &self.high_precision_bgl,
                &tile.texture,
                &tile.view,
                16,
            )
        } else if let Some(high_precision_tile) = high_precision_tile {
            (
                if force_full_preparation || force_general_pipeline {
                    self.general_pipeline(&request.adjustments, MainOutput::SixteenBit)?
                } else {
                    self.export_pipeline_with(
                        &request.adjustments,
                        MainOutput::SixteenBit,
                        detail_pass,
                    )?
                },
                &self.high_precision_bgl,
                &high_precision_tile.texture,
                &high_precision_tile.view,
                16,
            )
        } else {
            // A 16-bit render needs no 8-bit pipeline (nor waits for one).
            let pipeline = if export_display && !force_full_preparation && !force_general_pipeline {
                let (pipeline, variant) =
                    self.export_display_pipeline(&request.adjustments, MainOutput::EightBit)?;
                display_variant = variant;
                pipeline
            } else if display_shader && !force_full_preparation && !force_general_pipeline {
                let (pipeline, variant) = self.preview_readback_pipeline(
                    &request.adjustments,
                    output_to_display,
                    readback_shader,
                )?;
                display_variant = variant;
                pipeline
            } else if !output_to_display && !force_full_preparation && !force_general_pipeline {
                self.export_pipeline_with(&request.adjustments, MainOutput::EightBit, detail_pass)?
            } else {
                self.general_pipeline(&request.adjustments, MainOutput::EightBit)?
            };
            (
                pipeline,
                &self.main_bgl,
                &self.tile_output_texture,
                &self.tile_output_texture_view,
                4,
            )
        };

        let bounds = request.roi.unwrap_or(Roi {
            x: 0,
            y: 0,
            width,
            height,
        });
        let out_width = bounds.width;
        let out_height = bounds.height;
        // A part of a region dithers as one render of the whole region.
        let region_frame = request.adjustments.region_frame;
        let dither_origin = region_frame.map_or((bounds.x, bounds.y), |f| (f.x, f.y));
        // A piece of a pan margin leaves the kept tiles and the state of the
        // frame it belongs to as they are.
        let margin_piece = region_frame.is_some_and(|f| f.margin);
        // Taken before any work so that a failed frame never leaves a state
        // describing pixels the working texture no longer holds.
        let previous_display_state = if output_to_display {
            self.display_render_state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take()
        } else {
            None
        };
        // Depth key in xy, imported-pattern atlas key in zw (relight.rs).
        let [depth_low, depth_high, pattern_low, pattern_high] =
            request.adjustments.global.relight_depth;
        let relight_depth_view = self.relight_depth_view(
            [depth_low, depth_high, 0, 0],
            request.adjustments.relight_surface.as_deref(),
        )?;
        let relight_pattern_view = self.relight_pattern_view(
            [pattern_low, pattern_high],
            request.adjustments.relight_patterns.as_deref(),
        )?;
        let (mask_texture_view, mask_update) = match uploaded_masks {
            Some(masks) => {
                if !request.mask_bitmaps.is_empty()
                    || output_to_display
                    || (masks.width, masks.height) != (window.width, window.height)
                {
                    return Err(
                        "Uploaded masks need a readback render of their size without bitmaps."
                            .to_string(),
                    );
                }
                debug_assert!(masks.count <= MAX_MASKS);
                (masks.view.clone(), MaskTextureUpdate::Transient)
            }
            None => self.prepare_mask_texture(
                window.width,
                window.height,
                request.mask_bitmaps,
                retain_intermediates,
                force_full_preparation,
            )?,
        };
        // Test oracles switch shaders, curves or uploads without changing the
        // request, so they always render and never seed a later partial frame.
        #[cfg(test)]
        let test_override = force_full_preparation
            || force_general_pipeline
            || [
                &self.force_mask_upload,
                &self.force_exact_curves,
                &self.force_direct_luminance,
                &self.force_neutral_rgb_curves,
                &self.force_legacy_curves,
                &self.force_unprepared_layers,
                &self.force_full_display_render,
                &self.force_plain_noise_reduction,
                &self.force_general_display,
            ]
            .iter()
            .any(|flag| flag.load(std::sync::atomic::Ordering::Relaxed));
        #[cfg(not(test))]
        let test_override = false;
        let display_state =
            (output_to_display && !test_override && mask_update != MaskTextureUpdate::Transient)
                .then(|| DisplayRenderState {
                    input: input_texture_view.clone(),
                    targets: Arc::downgrade(display_targets.as_ref().unwrap()),
                    dimensions: (width, height),
                    bounds,
                    adjustments: boxed_uniforms(&request.adjustments.uniforms),
                    curve_table: request.adjustments.curve_table.clone(),
                    lut: request.lut.as_ref().map(Arc::downgrade),
                    lut_file_stage: request.adjustments.lut_file_stage,
                    pipeline: output_pipeline.clone(),
                    mask_layers: request.mask_bitmaps.len().min(MAX_MASKS),
                    drag_effects: request.adjustments.drag_effects,
                });
        // Restrict this frame to the changed mask pixels when everything else
        // matches the previous complete frame. `Some` without regions skips work.
        let dirty: Option<Vec<Roi>> = match (&previous_display_state, &display_state, &mask_update)
        {
            (Some(previous), Some(current), MaskTextureUpdate::Reused(changed))
                if !margin_piece && previous.matches(current) =>
            {
                Some(
                    changed
                        .iter()
                        .filter_map(|changed| intersect_roi(*changed, bounds))
                        .collect(),
                )
            }
            _ => None,
        };
        #[cfg(any(test, feature = "performance-profiling"))]
        let rendered_pixels =
            dirty
                .as_ref()
                .map_or(bounds.width as u64 * bounds.height as u64, |regions| {
                    regions
                        .iter()
                        .map(|region| region.width as u64 * region.height as u64)
                        .sum()
                });
        #[cfg(test)]
        self.last_display_render_pixels
            .store(rendered_pixels, std::sync::atomic::Ordering::Relaxed);
        #[cfg(feature = "performance-profiling")]
        if output_to_display {
            log::info!(
                "[PERF] {}",
                serde_json::json!({
                    "stage": "display_region", "partial": dirty.is_some(),
                    "pixels": rendered_pixels, "of": bounds.width as u64 * bounds.height as u64
                })
            );
        }

        let (lut_texture_view, lut_sampler) = if let Some(lut_arc) = &request.lut {
            let lut_data = &lut_arc.data;
            let size = lut_arc.size;
            let mut rgba_lut_data_f16 = Vec::with_capacity(lut_data.len() / 3 * 4);
            for chunk in lut_data.as_chunks::<3>().0 {
                rgba_lut_data_f16.push(f16::from_f32(chunk[0]));
                rgba_lut_data_f16.push(f16::from_f32(chunk[1]));
                rgba_lut_data_f16.push(f16::from_f32(chunk[2]));
                rgba_lut_data_f16.push(f16::ONE);
            }
            let lut_texture = device.create_texture_with_data(
                queue,
                &wgpu::TextureDescriptor {
                    label: Some("LUT 3D Texture"),
                    size: wgpu::Extent3d {
                        width: size,
                        height: size,
                        depth_or_array_layers: size,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D3,
                    format: wgpu::TextureFormat::Rgba16Float,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                    view_formats: &[],
                },
                TextureDataOrder::MipMajor,
                bytemuck::cast_slice(&rgba_lut_data_f16),
            );
            let view = lut_texture.create_view(&Default::default());
            let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
                address_mode_u: wgpu::AddressMode::ClampToEdge,
                address_mode_v: wgpu::AddressMode::ClampToEdge,
                address_mode_w: wgpu::AddressMode::ClampToEdge,
                mag_filter: wgpu::FilterMode::Nearest,
                min_filter: wgpu::FilterMode::Nearest,
                ..Default::default()
            });
            (view, sampler)
        } else {
            (self.dummy_lut_view.clone(), self.dummy_lut_sampler.clone())
        };
        let lut_shaper = request
            .lut
            .as_ref()
            .and_then(|lut| lut.stage(request.adjustments.lut_file_stage))
            .map(|shaper| {
                create_buffer_init(
                    device,
                    &wgpu::util::BufferInitDescriptor {
                        label: Some("LUT shaper"),
                        contents: bytemuck::cast_slice(&lut_shaper_data(Some(shaper))),
                        usage: wgpu::BufferUsages::STORAGE,
                    },
                )
            });
        let lut_shaper = lut_shaper.as_ref().unwrap_or(&self.no_lut_shaper);
        let grain_version =
            GrainVersion::from_uniform(request.adjustments.uniforms.global.grain_version);
        let film_grain =
            if grain_version.film() && request.adjustments.uniforms.global.grain_amount > 0.0 {
                let symmetric = grain_version.symmetric();
                let tile = if symmetric {
                    &self.symmetric_film_grain_tile
                } else {
                    &self.film_grain_tile
                };
                tile.get_or_init(|| {
                    create_buffer_init(
                        device,
                        &wgpu::util::BufferInitDescriptor {
                            label: Some("Film grain tile"),
                            contents: bytemuck::cast_slice(&film_grain_tile_data(symmetric)),
                            usage: wgpu::BufferUsages::STORAGE,
                        },
                    )
                })
            } else {
                &self.no_film_grain
            };

        // Borrowed, and every changed copy below on the heap: the block is
        // about 250 KB, and each copy on this frame shrank the stack the
        // driver has below it (gap G74).
        let adjustments: &AllAdjustments = &request.adjustments.uniforms;
        self.update_camera_profile_tables(&adjustments.global);
        if let Some(table) = &request.adjustments.curve_table {
            self.update_curve_table(table);
        }
        let mut layer_sums_buffer = self.layer_sums_off.clone();
        // Whether the frame's pipeline reads the layers' sums.
        let mut summed_variant = false;
        if display_shader {
            let mut layers = prepare_layers(adjustments);
            #[cfg(test)]
            if self
                .force_neutral_rgb_curves
                .load(std::sync::atomic::Ordering::Relaxed)
            {
                layers
                    .iter_mut()
                    .for_each(PreparedLayer::evaluate_neutral_rgb_curves);
            }
            if export_display || export_with_display_finish || probe.is_some() {
                // Exports evaluate every curve exactly: the display's
                // curve tables are approximations within a tolerance. A
                // global curve sampled into a table (> 16 points; only the
                // deferred path) reads the export's own table
                // (`update_curve_table`), as its general pipeline does.
                for layer in &mut layers {
                    layer.set_curve_lut(false);
                }
                layers[0].set_curve_lut(request.adjustments.curve_table.is_some());
            } else {
                self.update_curve_luts(&mut layers, adjustments.mask_count as usize);
                layers[0].set_curve_lut(request.adjustments.curve_table.is_some());
                // Display frames only: the prepared Luminance curve differs
                // from the exports' direct Hermite in the last bits.
                self.update_luminance_luts(
                    &mut layers,
                    adjustments.mask_count as usize,
                    adjustments.global.show_clipping,
                );
            }
            queue.write_buffer(
                &self.prepared_layers_buffer,
                0,
                bytemuck::cast_slice(&layers),
            );
            // Retained masks only: the sums are kept for the frames after.
            if mask_update != MaskTextureUpdate::Transient {
                let masks_unchanged = mask_update == MaskTextureUpdate::Reused(Vec::new());
                // Only the specialised display variants have a sums variant.
                #[cfg(test)]
                let enabled = self
                    .layer_sums_enabled
                    .load(std::sync::atomic::Ordering::Relaxed);
                #[cfg(not(test))]
                let enabled = true;
                let specialised = enabled
                    && display_shader
                    && !export_display
                    && !export_with_display_finish
                    && probe.is_none()
                    && !force_full_preparation
                    && !force_general_pipeline
                    && !test_override
                    // The sharpening view's variant reads the layers one by one.
                    && !uses_view_variant(adjustments.global.show_clipping);
                // A frame with nothing to render needs no sums.
                let renders = dirty.as_ref().is_none_or(|regions| !regions.is_empty());
                let summed = (specialised && renders)
                    .then(|| summed_layers(adjustments, &layers))
                    .flatten();
                let pipeline = summed
                    .as_ref()
                    .and_then(|_| self.layer_sum_pipeline(preview_features(adjustments)));
                let sums = self.layer_sums_buffer(
                    summed,
                    window.width,
                    window.height,
                    &mask_texture_view,
                    masks_unchanged,
                );
                if let (Some(pipeline), Some((buffer, _exclude))) = (pipeline, sums) {
                    output_pipeline = pipeline;
                    layer_sums_buffer = buffer;
                    summed_variant = true;
                    display_variant = true;
                    #[cfg(test)]
                    for (counter, counts) in
                        self.layer_sum_frames.iter().zip([true, _exclude.is_some()])
                    {
                        if counts {
                            counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        }
                    }
                }
            }
        }
        if let ReadbackShader::Checked(check) = readback_shader {
            check.specialised.set(display_variant);
        }
        // Glow and halation's terms pass before the main pass of a display
        // variant (`effect_passes`), with the sliders' sums the main pass
        // takes.
        let passes = self.effect_passes.as_ref().filter(|_| display_variant);
        // A main pass split at the tone stage runs after its parts
        // (`tone_split`).
        let split_parts = passes
            .and_then(|_| self.display_shader.tone_split())
            .and_then(|split| split.of(output_pipeline));
        let terms_pass = match passes {
            Some(passes)
                if effect_passes::EffectPasses::terms_wanted(preview_features(adjustments)) =>
            {
                Some((
                    passes.terms_pipeline(
                        device,
                        // A probe takes the terms pass of its picture.
                        probe.map_or_else(
                            || export_display_features(&request.adjustments),
                            |probe| probe.features,
                        ),
                        summed_variant,
                    )?,
                    passes,
                ))
            }
            _ => None,
        };
        // A drag's frame: the terms once per 2 x 2 pixels (G76/GRN3).
        let half_terms = terms_pass.is_some() && request.adjustments.drag_effects.half_terms;
        // Its blocks: 4 x 4 pixels in a large frame (G76/GRN4), as a shift
        // (0: per pixel).
        let terms_shift = if half_terms {
            effect_passes::terms_block_shift(width, height, adjustments)
        } else {
            0
        };
        // The finish pass after a main pass, into the tile the frame or
        // export reads (`output_tile_view`): with grain, which the main
        // pass does not hold, and for an export whose outputs are encoded
        // in passes of their own (the main pass writes the 8-bit tile).
        // Every other frame finishes in its main pass, as one pass does. A
        // probe (`output_space.w`) ends the main pass before grain.
        let grain =
            adjustments.global.grain_amount != 0.0 && adjustments.global.output_space[3] == 0;
        // A drag's film grain once per 2 x 2 pixels (G76/GRN3), in a frame
        // that finishes into the 8-bit tile.
        let half_grain = passes.is_some()
            && grain
            && !deferred
            && adjustments.global.grain_version >= 3
            && request.adjustments.drag_effects.half_grain;
        // Its blocks: 4 x 4 pixels in a small frame (G76/GRN6), as a shift.
        let grain_shift = if half_grain {
            effect_passes::grain_block_shift(width, height)
        } else {
            0
        };
        // The largest block of the frame, in which the smaller nest.
        let block_shift = terms_shift.max(grain_shift);
        let finish_pass = match passes {
            Some(passes) if grain || deferred => Some((
                passes.finish_pipeline(
                    device,
                    grain,
                    deferred,
                    half_grain,
                    crate::image_processing::is_clipping_view(adjustments.global.show_clipping),
                )?,
                passes.colour_tile(self),
                passes.views(self, adjustments.global.show_clipping != 0),
                passes,
            )),
            _ => None,
        };
        if let Some((idle, waits)) = first_frame {
            idle.frame_served();
            drop(waits);
        }
        // Only now, with every pass of this frame there: started before the
        // frame's own finish pass, the terms passes it does not use took the
        // small compile slot that pass waits for (G76/WCC5).
        if let Some(passes) = passes.filter(|_| output_to_display) {
            passes.compile_ahead(device, export_display_features(&request.adjustments));
        }
        let blur_requirements = if force_full_preparation {
            [true; 5]
        } else {
            required_blurs(adjustments)
        };
        if let Some(flare_source) = flare_source.filter(|_| adjustments.global.flare_amount > 0.0) {
            let mut encoder = device.create_command_encoder(&Default::default());

            let aspect_ratio = if height > 0 {
                width as f32 / height as f32
            } else {
                1.0
            };
            let f_params = FlareParams {
                amount: adjustments.global.flare_amount,
                is_raw: adjustments.global.is_raw_image,
                exposure: adjustments.global.exposure,
                brightness: adjustments.global.brightness,
                contrast: adjustments.global.contrast,
                // The whole Whites, a phone DNG's default included (kept out of
                // `whites` from tone version 29, `phone_defaults`).
                whites: adjustments.global.whites
                    + if adjustments.global.phone_defaults != 0 {
                        rawtonic_engine::baseline_exposure::PHONE_WHITES
                    } else {
                        0.0
                    },
                aspect_ratio,
                gathered: u32::from(!whole_photo),
                source_width: width,
                source_height: height,
                _pad: [0; 2],
            };
            queue.write_buffer(&self.flare_params_buffer, 0, bytemuck::bytes_of(&f_params));

            let bg0 = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Flare BG0"),
                layout: &self.flare_bgl_0,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(flare_source),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&self.flare_threshold_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: self.flare_params_buffer.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::Sampler(&self.flare_sampler),
                    },
                ],
            });

            {
                let mut cpass = encoder.begin_compute_pass(&Default::default());
                cpass.set_pipeline(&self.flare_threshold_pipeline);
                cpass.set_bind_group(0, &bg0, &[]);
                cpass.dispatch_workgroups(FLARE_MAP_SIZE / 16, FLARE_MAP_SIZE / 16, 1);
            }

            let bg0_ghosts = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Flare BG0 Ghosts"),
                layout: &self.flare_bgl_0,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(flare_source),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&self.flare_final_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: self.flare_params_buffer.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::Sampler(&self.flare_sampler),
                    },
                ],
            });

            let bg1 = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Flare BG1"),
                layout: &self.flare_bgl_1,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&self.flare_threshold_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&self.flare_ghosts_view),
                    },
                ],
            });

            {
                let mut cpass = encoder.begin_compute_pass(&Default::default());
                cpass.set_pipeline(&self.flare_ghosts_pipeline);
                cpass.set_bind_group(0, &bg0_ghosts, &[]);
                cpass.set_bind_group(1, &bg1, &[]);
                cpass.dispatch_workgroups(FLARE_MAP_SIZE / 16, FLARE_MAP_SIZE / 16, 1);
            }

            gpu_submit::submit(device, queue, "flare", 0, Some(encoder.finish()));
        }

        let output_len = if output_to_display {
            0
        } else {
            (out_width * out_height * 4) as usize
        };
        // A streamed output holds one band of a tile's height.
        let band_len = (tile_size * out_width * 4) as usize;
        let mut streams = streams.iter_mut().map(Option::take);
        let mut stream_of = || streams.next().flatten();
        let pixels_of = |precision, stream: &Option<RowStream>| {
            let len = if stream.is_some() {
                band_len.min(output_len)
            } else {
                output_len
            };
            match precision {
                RenderOutputPrecision::EightBit => RenderedPixels::U8(vec![0u8; len]),
                RenderOutputPrecision::SixteenBit => RenderedPixels::U16(vec![0u16; len]),
            }
        };
        let mut targets = if deferred {
            outputs
                .iter()
                .map(|output| {
                    let high_precision = output.precision == RenderOutputPrecision::SixteenBit;
                    let (texture, view, bytes_per_pixel) = if high_precision {
                        let tile = self.high_precision_tile(tile_size);
                        (&tile.texture, &tile.view, 16)
                    } else {
                        (&self.tile_output_texture, &self.tile_output_texture_view, 4)
                    };
                    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("Encode Deferred Bind Group"),
                        layout: &self.encode_bgls[usize::from(high_precision)],
                        entries: &[
                            wgpu::BindGroupEntry {
                                binding: 1,
                                resource: wgpu::BindingResource::TextureView(view),
                            },
                            wgpu::BindGroupEntry {
                                binding: 2,
                                resource: self.adjustments_buffer.as_entire_binding(),
                            },
                            wgpu::BindGroupEntry {
                                binding: 16,
                                resource: self.render_regions_buffer.as_entire_binding(),
                            },
                            wgpu::BindGroupEntry {
                                binding: 25,
                                resource: wgpu::BindingResource::TextureView(output_tile_view),
                            },
                        ],
                    });
                    let stream = stream_of();
                    Ok(TileTarget {
                        texture,
                        bytes_per_pixel,
                        pixels: pixels_of(output.precision, &stream),
                        pending: None,
                        encode: Some((self.encode_pipeline(high_precision)?, bind_group, *output)),
                        stream,
                        band_start: 0,
                    })
                })
                .collect::<Result<Vec<_>, String>>()?
        } else {
            let stream = stream_of();
            vec![TileTarget {
                texture: output_tile_texture,
                bytes_per_pixel,
                pixels: pixels_of(output_precision, &stream),
                pending: None,
                encode: None,
                stream,
                band_start: 0,
            }]
        };
        if readback_analytics && let Some((texture, _)) = analytics_tile {
            targets.push(TileTarget {
                texture,
                bytes_per_pixel: 4,
                pixels: pixels_of(RenderOutputPrecision::EightBit, &None),
                pending: None,
                encode: None,
                stream: None,
                band_start: 0,
            });
        }

        let whole_tile_inputs = !output_to_display
            && readback_shader == ReadbackShader::Export
            && request.roi.is_some();
        let start_tile_x = bounds.x / tile_size;
        let start_tile_y = bounds.y / tile_size;
        let end_tile_x = (bounds.x + bounds.width).div_ceil(tile_size);
        let end_tile_y = (bounds.y + bounds.height).div_ceil(tile_size);

        // Blur rows beyond the ping-pong texture's (`BlurParams::blurred_rows`),
        // for the largest radius (Clarity's base 40).
        let mut tall_ping_pong: Option<wgpu::TextureView> = None;
        // Only Clarity version 2, raised Shadows of tone version 6 and
        // lowered Whites of tone version 10 read the blurs' mean log
        // luminance (alpha); only Clarity the large blur
        // beyond the tile; its rows there are exact on
        // every render version (older ones read no blur beyond the tile).
        let reach = clarity_reach(adjustments, scale);
        let small_reach = small_blur_reach(adjustments, scale);
        let log_alpha = reach > 0 || raises_shadows(adjustments) || lowers_whites(adjustments);
        // Tone version 6 stores the small blur's mean log luminance against
        // the log luminance of its colour (blur.wgsl, flag bit 2): in deep
        // shadows the absolute value kept only 0.008 EV in 16 bits, which
        // raised Shadows' level turned into steps on smooth gradients.
        let relative_log = log_alpha;
        // Raised Shadows of tone version 19 also reads the tonal blur's mean
        // log luminance (shader.wgsl `shadows_v19_level`), stored as the
        // small blur's is.
        let tonal_log = raises_shadows(adjustments);
        let largest_beyond = ((40.0 * scale).ceil() as u32 + reach)
            .max((8.0 * scale).ceil() as u32 + small_reach)
            .saturating_sub(TILE_OVERLAP);
        // Clarity version 4 reads its base from the block field, made once
        // for the input and kept with the blurs (`clarity_base`); Dehaze and
        // Glow also need the large blur's colour at every pixel.
        let large_colour = large_blur_colour(adjustments);
        let clarity_passes = if (clarity_v4(adjustments) || dehaze_level_field(adjustments))
            && blur_requirements[3]
        {
            let compile_device = Arc::clone(device);
            let passes = self.clarity_base.get_or_make(move || {
                // In its own error scopes: on a compile thread the
                // render's do not reach it (`gpu_scoped`).
                gpu_scoped(&compile_device, || {
                    clarity_base::ClarityBasePasses::new(&compile_device)
                })
                .and_then(|passes| passes)
            })?;
            Some(passes.as_ref().map_err(Clone::clone)?)
        } else {
            None
        };
        // Version 5 reads level fields of the same blocks (`clarity_base`).
        let clarity_levels = level_fields(adjustments).then_some(clarity_base::CLARITY_LEVEL_SHAPE);
        let clarity_field = if let Some(passes) = clarity_passes {
            let large_radius =
                (40.0 * scale).ceil().max(1.0) as u32 * clarity_levels.map_or(1, |l| l.reach);
            let srgb_input = adjustments.global.is_raw_image != 1;
            let mut cache = blur_cache.lock().unwrap_or_else(|e| e.into_inner());
            cache.turn_to(input_texture_view, blur_pixels, blur_room);
            let field = match &cache.clarity_field {
                Some(field)
                    if !force_full_preparation
                        && clarity_base::ClarityBasePasses::matches(
                            field,
                            window,
                            large_radius,
                            srgb_input,
                            clarity_levels,
                        ) =>
                {
                    field.clone()
                }
                _ => passes.field(
                    device,
                    queue,
                    input_texture_view,
                    window,
                    large_radius,
                    srgb_input,
                    clarity_levels,
                )?,
            };
            cache.clarity_field = Some(field.clone());
            Some(field)
        } else {
            None
        };
        // Tone version 25's side level reads its gate (`edge_gate`), made
        // once for the input and kept with the blurs.
        let edge_gate = if edge_level_v25(adjustments)
            && adjustments.global.is_raw_image == 1
            && edge_gate::wanted()
        {
            let compile_device = Arc::clone(device);
            let passes = self.edge_gate.get_or_make(move || {
                gpu_scoped(&compile_device, || {
                    edge_gate::EdgeGatePasses::new(&compile_device)
                })
                .and_then(|passes| passes)
                .inspect_err(|error| {
                    log::warn!(
                        "Edge gate unavailable; tone version 25 side levels read all their samples: {error}"
                    );
                })
            })?;
            // A gate that failed to compile leaves every side level open
            // (the placeholder): the same pixels, only slower.
            passes.as_ref().ok().map(|passes| {
                // The input texture holds `window` of the photo.
                let size = (window.width, window.height);
                let reach = edge_gate::reach_blocks(width, height);
                let mut cache = blur_cache.lock().unwrap_or_else(|e| e.into_inner());
                cache.turn_to(input_texture_view, blur_pixels, blur_room);
                let gate = match &cache.edge_gate {
                    Some(gate) if !force_full_preparation && gate.matches(size, reach) => {
                        gate.clone()
                    }
                    _ => passes.field(device, queue, input_texture_view, size, reach),
                };
                cache.edge_gate = Some(gate.clone());
                gate
            })
        } else {
            None
        };
        // Tone version 27's raised Shadows reads its level from level fields
        // of the input (`clarity_base`'s `SHADOWS_LEVEL_SHAPE`), made once
        // for the input and kept with the blurs; a pass per tile leaves the
        // level in the tonal blur's alpha (`run_blur`).
        let shadows_region =
            if raises_shadows(adjustments) && blur_requirements[1] && blur_requirements[2] {
                let compile_device = Arc::clone(device);
                let passes = self.clarity_base.get_or_make(move || {
                    gpu_scoped(&compile_device, || {
                        clarity_base::ClarityBasePasses::new(&compile_device)
                    })
                    .and_then(|passes| passes)
                })?;
                let passes = passes.as_ref().map_err(Clone::clone)?;
                let pass = passes.shadows_pass(device)?;
                let radius = clarity_base::shadows_level_radius(scale);
                let srgb_input = adjustments.global.is_raw_image != 1;
                let shape = Some(clarity_base::SHADOWS_LEVEL_SHAPE);
                let mut cache = blur_cache.lock().unwrap_or_else(|e| e.into_inner());
                cache.turn_to(input_texture_view, blur_pixels, blur_room);
                let field = match &cache.shadows_field {
                    Some(field)
                        if !force_full_preparation
                            && clarity_base::ClarityBasePasses::matches(
                                field, window, radius, srgb_input, shape,
                            ) =>
                    {
                        field.clone()
                    }
                    _ => passes.field(
                        device,
                        queue,
                        input_texture_view,
                        window,
                        radius,
                        srgb_input,
                        shape,
                    )?,
                };
                cache.shadows_field = Some(field.clone());
                Some((pass, field))
            } else {
                None
            };
        // Structure version 4's medium-scale level fields (fixed σ = 17 px in
        // source pixels, scaled by `detail_scale` on previews), made once for
        // the input and read directly in `main` (`apply_structure_v4`).
        let texture_field = if structure_v4(adjustments) {
            let compile_device = Arc::clone(device);
            let passes = self.clarity_base.get_or_make(move || {
                gpu_scoped(&compile_device, || {
                    clarity_base::ClarityBasePasses::new(&compile_device)
                })
                .and_then(|passes| passes)
            })?;
            let passes = passes.as_ref().map_err(Clone::clone)?;
            let detail_scale = if adjustments.global.detail_scale > 0.0 {
                adjustments.global.detail_scale
            } else {
                1.0
            };
            let radius = clarity_base::texture_level_radius(detail_scale);
            let srgb_input = adjustments.global.is_raw_image != 1;
            let shape = Some(clarity_base::TEXTURE_LEVEL_SHAPE);
            let mut cache = blur_cache.lock().unwrap_or_else(|e| e.into_inner());
            cache.turn_to(input_texture_view, blur_pixels, blur_room);
            let field = match &cache.texture_field {
                Some(field)
                    if !force_full_preparation
                        && clarity_base::ClarityBasePasses::matches(
                            field, window, radius, srgb_input, shape,
                        ) =>
                {
                    field.clone()
                }
                _ => passes.field(
                    device,
                    queue,
                    input_texture_view,
                    window,
                    radius,
                    srgb_input,
                    shape,
                )?,
            };
            cache.texture_field = Some(field.clone());
            Some(field)
        } else {
            None
        };
        // Lowered Clarity's fields (`clarity_lower`), made once for the
        // input and read directly in `main` (`clarity_lower_gain`).
        let clarity_lower_field = if clarity_lower(adjustments) {
            let compile_device = Arc::clone(device);
            let passes = self.clarity_lower.get_or_make(move || {
                gpu_scoped(&compile_device, || {
                    clarity_lower::ClarityLowerPasses::new(&compile_device)
                })
                .and_then(|passes| passes)
            })?;
            let passes = passes.as_ref().map_err(Clone::clone)?;
            let long = width.max(height);
            let srgb_input = adjustments.global.is_raw_image != 1;
            let mut cache = blur_cache.lock().unwrap_or_else(|e| e.into_inner());
            cache.turn_to(input_texture_view, blur_pixels, blur_room);
            let field = match &cache.clarity_lower_field {
                Some(field)
                    if !force_full_preparation && field.matches(window, long, srgb_input) =>
                {
                    field.clone()
                }
                _ => passes.field(device, queue, input_texture_view, window, long, srgb_input),
            };
            cache.clarity_lower_field = Some(field.clone());
            Some(field)
        } else {
            None
        };
        // The most of a tile a render's own blur textures cover.
        let blur_span = if margin_piece {
            (tile_size.min(bounds.width), tile_size.min(bounds.height))
        } else {
            (tile_size, tile_size)
        };
        // The tonal blur before that pass replaces its alpha, as large as a
        // tile's input region.
        let mut tonal_target: Option<wgpu::TextureView> = None;
        // At least four blocks per sigma. Legacy Clarity can read
        // the large blur itself (colour or log), so keep it full size.
        let wide_radius = (40.0 * scale).ceil() as u32;
        let grid_colour = wide_radius >= 64
            && large_colour
            && (clarity_field.is_some()
                || (adjustments.global.clarity == 0.0
                    && adjustments
                        .mask_adjustments
                        .iter()
                        .take(adjustments.mask_count as usize)
                        .all(|m| m.clarity == 0.0)));
        let wanted_large = match (&clarity_field, large_colour, clarity_levels.is_some()) {
            (None, _, _) if grid_colour => LargeBlur::ColourGrid,
            (None, _, _) => LargeBlur::Full,
            (Some(_), false, false) => LargeBlur::Field,
            (Some(_), true, false) => LargeBlur::FieldAndColour,
            (Some(_), false, true) => LargeBlur::LevelField,
            (Some(_), true, true) => LargeBlur::LevelFieldAndColour,
        };
        // The large blur's colour before the field joins it (version 4 with
        // Dehaze or Glow), as large as a tile's input region.
        let mut large_colour_target: Option<wgpu::TextureView> = None;
        // Only the fields this recipe reads take the tiles' room: a field the
        // frame does not read stays in the cache (a reset or a before/after
        // comparison keeps it for the frame that reads it again, TEXMEM1
        // review r2) and does not push the tiles out (review r1). See
        // `BlurCache::field_bytes`.
        let field_bytes = {
            let block =
                |field: Option<&clarity_base::Field>| field.map_or(0, clarity_base::Field::bytes);
            block(clarity_field.as_ref())
                + block(shadows_region.as_ref().map(|(_, field)| field))
                + block(texture_field.as_ref())
                + edge_gate.as_ref().map_or(0, edge_gate::Field::bytes)
                + clarity_lower_field
                    .as_ref()
                    .map_or(0, clarity_lower::Field::bytes)
        };
        let overlap = if region_kept.is_some() && !margin_piece {
            region_overlap(adjustments, scale, block_shift)
        } else {
            TILE_OVERLAP
        };
        {
            let mut cache = blur_cache.lock().unwrap_or_else(|e| e.into_inner());
            // Without fields, the first tile used to switch inputs only
            // after the detail decision, charging the wrong partner.
            if region_kept.is_some() {
                cache.turn_to(input_texture_view, blur_pixels, blur_room);
            }
            cache.field_bytes = field_bytes;
        }
        let kept_tiles = |cache: &BlurCache, piece: Option<usize>| match region_kept {
            Some(room) => cache.region_tile_budget(room, piece),
            None => cache.tile_budget(blur_budget),
        };
        // Display frames cache the detail stage with the blurs when every tile
        // of the frame fits the cache budget together, the fields' room taken
        // off first: a tile cached beside a field the budget never saw was
        // memory above it (TEXMEM1).
        let detail_fits =
            display_cache_bytes(
                width,
                height,
                tile_size,
                overlap,
                blur_requirements
                    .iter()
                    .filter(|&&required| required)
                    .count(),
                // A settled frame leaves room for the next drag as before.
                // A drag renders just its visible rectangle.
                (blur_room.role == CacheRole::Drag && block_shift == 0).then_some(bounds),
            ) <= kept_tiles(&blur_cache.lock().unwrap_or_else(|e| e.into_inner()), None)
                && !margin_piece;
        for tile_y in start_tile_y..end_tile_y {
            for tile_x in start_tile_x..end_tile_x {
                let x_start_unclamped = tile_x * tile_size;
                let y_start_unclamped = tile_y * tile_size;

                let x_start = x_start_unclamped.max(bounds.x);
                let y_start = y_start_unclamped.max(bounds.y);
                let x_end = (x_start_unclamped + tile_size)
                    .min(bounds.x + bounds.width)
                    .min(width);
                let y_end = (y_start_unclamped + tile_size)
                    .min(bounds.y + bounds.height)
                    .min(height);

                let tile_width = x_end - x_start;
                let tile_height = y_end - y_start;
                // Partial frames keep the full frame's tile and blur geometry, so
                // every re-rendered pixel matches the complete render exactly.
                let tile_rect = Roi {
                    x: x_start,
                    y: y_start,
                    width: tile_width,
                    height: tile_height,
                };
                let retained_regions: Vec<Roi> = match &dirty {
                    None => vec![tile_rect],
                    Some(regions) => regions
                        .iter()
                        // A drag's frame re-renders whole blocks: a changed
                        // pixel changes its block's terms and grain
                        // (G76/GRN3).
                        .map(|region| match block_shift {
                            0 => Some(*region),
                            shift => {
                                intersect_roi(effect_passes::whole_blocks(*region, shift), bounds)
                            }
                        })
                        .filter_map(|region| intersect_roi(region?, tile_rect))
                        .collect(),
                };
                if retained_regions.is_empty() {
                    continue;
                }
                // The tiles before stay in this processor's textures and
                // buffers, which no other render uses meanwhile.
                if self.pauses_for_foreground && !output_to_display {
                    let _waits = compile_waits::TurnWait::between_tiles();
                    let _paused = processor_turns::TURNS.pause_for_foreground();
                    #[cfg(test)]
                    if _paused {
                        self.tile_pauses
                            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    }
                }

                // An export's region reads each tile's input as the whole
                // render does, and only its own pixels are rendered from it:
                // its pixels (the dither, keyed on the input's coordinates,
                // included) are those of the whole render. Other regions read
                // from their own corner (display frames, previews; the
                // windows of a large photo follow the tiles anyway).
                let (read_x, read_y, read_x_end, read_y_end) = if whole_tile_inputs {
                    (
                        x_start_unclamped,
                        y_start_unclamped,
                        (x_start_unclamped + tile_size).min(width),
                        (y_start_unclamped + tile_size).min(height),
                    )
                } else {
                    (x_start, y_start, x_end, y_end)
                };
                let (input_x_start, input_x_end) = tile_span(read_x, read_x_end, width, overlap);
                let (input_y_start, input_y_end) = tile_span(read_y, read_y_end, height, overlap);
                let input_width = input_x_end - input_x_start;
                let input_height = input_y_end - input_y_start;

                let input_texture_size = wgpu::Extent3d {
                    width: input_width,
                    height: input_height,
                    depth_or_array_layers: 1,
                };

                let whole_blur_radius = request.adjustments.whole_blur_radius;
                let geometry = [
                    width,
                    height,
                    input_x_start,
                    input_y_start,
                    input_width,
                    input_height,
                    overlap,
                    u32::from(whole_blur_radius),
                    reach | (small_reach << 16),
                    // The mean log luminance linearises sRGB input
                    // (`BlurParams::flags` bit 1), so one input texture
                    // rendered as a RAW and as an sRGB image keeps a tile
                    // for each.
                    u32::from(log_alpha)
                        | (u32::from(relative_log) << 1)
                        | (u32::from(adjustments.global.is_raw_image != 1) << 2)
                        | (u32::from(tonal_log) << 3)
                        // The tonal blur's alpha holds tone version 27's
                        // raised Shadows level instead (bit 5: version 28's
                        // unbounded dark-area form).
                        | (u32::from(shadows_region.is_some()) << 4)
                        | (u32::from(shadows_region.is_some() && raises_shadows(adjustments)) << 5),
                ];
                let mut cache = blur_cache.lock().unwrap_or_else(|e| e.into_inner());
                cache.turn_to(input_texture_view, blur_pixels, blur_room);
                let mut tile = if let Some(index) = cache
                    .tiles
                    .iter()
                    .position(|t| t.geometry == geometry && t.output == tile_rect)
                {
                    let tile = cache.tiles.remove(index).unwrap();
                    cache.bytes -= tile.bytes;
                    tile
                } else {
                    BlurTile {
                        geometry,
                        output: tile_rect,
                        views: Default::default(),
                        large: LargeBlur::Full,
                        detail: None,
                        bytes: 0,
                        render: 0,
                    }
                };
                if margin_piece {
                    // Its own blurs, freed with it, count too.
                    let blurs = blur_requirements.iter().filter(|&&wanted| wanted).count()
                        + usize::from(shadows_region.is_some())
                        + usize::from(clarity_field.is_some() && large_colour);
                    // The wide colour grid's two textures (`run_blur`).
                    let grid = if grid_colour && blur_requirements[3] {
                        let pad = 2 * ((wide_radius as usize + 4) / 8 + 1);
                        let side = |input: u32| (input as usize + 7).div_ceil(8) + pad;
                        2 * side(input_width) * side(input_height) * 8
                    } else {
                        0
                    };
                    let own = input_width as usize * input_height as usize * 8 * blurs + grid;
                    let budget = kept_tiles(&cache, Some(own));
                    cache.free_tiles(budget);
                }
                let mut run_blur = |index: usize, base_radius: f32| -> Option<wgpu::TextureView> {
                    if !blur_requirements[index] {
                        return None;
                    }
                    let large = index == 3;
                    if !force_full_preparation
                        && let Some(view) = &tile.views[index]
                        && (!large || tile.large == wanted_large)
                    {
                        return Some(view.clone());
                    }
                    let output_view = tile.views[index].get_or_insert_with(|| {
                        tile.bytes += input_width as usize * input_height as usize * 8;
                        device
                            .create_texture(&wgpu::TextureDescriptor {
                                label: Some("Cached blur tile"),
                                size: input_texture_size,
                                mip_level_count: 1,
                                sample_count: 1,
                                dimension: wgpu::TextureDimension::D2,
                                format: wgpu::TextureFormat::Rgba16Float,
                                usage: wgpu::TextureUsages::TEXTURE_BINDING
                                    | wgpu::TextureUsages::STORAGE_BINDING,
                                view_formats: &[],
                            })
                            .create_view(&Default::default())
                    });
                    let output_view = output_view.clone();
                    let field = clarity_field.as_ref().filter(|_| large);
                    let region = shadows_region.as_ref().filter(|_| index == 1);
                    if large {
                        tile.large = wanted_large;
                    }
                    let upsample = |colour: Option<&wgpu::TextureView>| {
                        if let (Some(field), Some(passes)) = (field, clarity_passes) {
                            passes.upsample(
                                device,
                                queue,
                                field,
                                input_texture_view,
                                (input_x_start, input_y_start),
                                (input_width, input_height),
                                colour,
                                &self.dummy_blur_view,
                                &output_view,
                            );
                        }
                    };
                    if field.is_some() && !large_colour {
                        upsample(None);
                        return Some(output_view);
                    }
                    // Version 4 with Dehaze or Glow: the colour blur first,
                    // without the mean log luminance the field replaces.
                    let blur_target = if field.is_some() {
                        large_colour_target
                            .get_or_insert_with(|| {
                                device
                                    .create_texture(&wgpu::TextureDescriptor {
                                        label: Some("Large blur colour"),
                                        size: wgpu::Extent3d {
                                            width: (blur_span.0 + 2 * TILE_OVERLAP).min(width),
                                            height: (blur_span.1 + 2 * TILE_OVERLAP).min(height),
                                            depth_or_array_layers: 1,
                                        },
                                        mip_level_count: 1,
                                        sample_count: 1,
                                        dimension: wgpu::TextureDimension::D2,
                                        format: wgpu::TextureFormat::Rgba16Float,
                                        usage: wgpu::TextureUsages::TEXTURE_BINDING
                                            | wgpu::TextureUsages::STORAGE_BINDING,
                                        view_formats: &[],
                                    })
                                    .create_view(&Default::default())
                            })
                            .clone()
                    } else if region.is_some() {
                        // Tone version 27 with raised Shadows: the tonal
                        // blur first, then the level joins its colour.
                        tonal_target
                            .get_or_insert_with(|| {
                                device
                                    .create_texture(&wgpu::TextureDescriptor {
                                        label: Some("Tonal blur before the Shadows level"),
                                        size: wgpu::Extent3d {
                                            width: (blur_span.0 + 2 * TILE_OVERLAP).min(width),
                                            height: (blur_span.1 + 2 * TILE_OVERLAP).min(height),
                                            depth_or_array_layers: 1,
                                        },
                                        mip_level_count: 1,
                                        sample_count: 1,
                                        dimension: wgpu::TextureDimension::D2,
                                        format: wgpu::TextureFormat::Rgba16Float,
                                        usage: wgpu::TextureUsages::TEXTURE_BINDING
                                            | wgpu::TextureUsages::STORAGE_BINDING,
                                        view_formats: &[],
                                    })
                                    .create_view(&Default::default())
                            })
                            .clone()
                    } else {
                        output_view.clone()
                    };
                    let radius = (base_radius * scale).ceil().max(1.0) as u32;
                    // Trimming the stored result must not trim any input
                    // rows, even for a blur sampled outside the tile.
                    let beyond = TILE_OVERLAP - overlap
                        + blur_rows_beyond(index, radius, whole_blur_radius, reach, small_reach);
                    let rows_above = beyond.min(input_y_start);
                    let blurred_rows = input_height + rows_above + beyond.min(height - input_y_end);
                    let ping_pong_view = if !(large && grid_colour)
                        && blurred_rows > self.tile_output_size.height
                    {
                        &*tall_ping_pong.get_or_insert_with(|| {
                            device
                                .create_texture(&wgpu::TextureDescriptor {
                                    label: Some("Tall Ping Pong Texture"),
                                    size: wgpu::Extent3d {
                                        width: self.tile_output_size.width,
                                        height: self.tile_output_size.height + 2 * largest_beyond,
                                        depth_or_array_layers: 1,
                                    },
                                    mip_level_count: 1,
                                    sample_count: 1,
                                    dimension: wgpu::TextureDimension::D2,
                                    format: wgpu::TextureFormat::Rgba16Float,
                                    usage: wgpu::TextureUsages::TEXTURE_BINDING
                                        | wgpu::TextureUsages::STORAGE_BINDING,
                                    view_formats: &[],
                                })
                                .create_view(&Default::default())
                        })
                    } else {
                        &self.ping_pong_view
                    };

                    let params = BlurParams {
                        radius,
                        tile_offset_x: input_x_start,
                        tile_offset_y: input_y_start,
                        input_width,
                        input_height,
                        source_x: window.x,
                        source_y: window.y,
                        full_width: width,
                        full_height: height,
                        rows_above,
                        blurred_rows,
                        flags: u32::from(
                            log_alpha
                                && (index == 2
                                    || (index == 3 && field.is_none())
                                    || (index == 1 && tonal_log)),
                        ) | (u32::from(adjustments.global.is_raw_image != 1) << 1)
                            | (u32::from(
                                relative_log && (index == 2 || (index == 1 && tonal_log)),
                            ) << 2),
                    };
                    queue.write_buffer(&self.blur_params_buffer, 0, bytemuck::bytes_of(&params));

                    let mut blur_encoder = device.create_command_encoder(&Default::default());

                    let mut dispatch = |pipeline: &wgpu::ComputePipeline,
                                        input: &wgpu::TextureView,
                                        output: &wgpu::TextureView,
                                        x,
                                        y| {
                        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                            label: Some("Blur"),
                            layout: &self.blur_bgl,
                            entries: &[
                                wgpu::BindGroupEntry {
                                    binding: 0,
                                    resource: wgpu::BindingResource::TextureView(input),
                                },
                                wgpu::BindGroupEntry {
                                    binding: 1,
                                    resource: wgpu::BindingResource::TextureView(output),
                                },
                                wgpu::BindGroupEntry {
                                    binding: 2,
                                    resource: self.blur_params_buffer.as_entire_binding(),
                                },
                            ],
                        });
                        let mut pass = blur_encoder.begin_compute_pass(&Default::default());
                        pass.set_pipeline(pipeline);
                        pass.set_bind_group(0, &group, &[]);
                        pass.dispatch_workgroups(x, y, 1);
                    };
                    if large && grid_colour {
                        // Photo-aligned blocks, the radius on the grid and
                        // one extra neighbour for interpolation (blur.wgsl).
                        let pad = (radius + 4) / 8 + 1;
                        let w = (input_x_start % 8 + input_width).div_ceil(8) + 2 * pad;
                        let h = (input_y_start % 8 + input_height).div_ceil(8) + 2 * pad;
                        let buffer = || {
                            device
                                .create_texture(&wgpu::TextureDescriptor {
                                    label: Some("Wide colour grid"),
                                    size: wgpu::Extent3d {
                                        width: w,
                                        height: h,
                                        depth_or_array_layers: 1,
                                    },
                                    mip_level_count: 1,
                                    sample_count: 1,
                                    dimension: wgpu::TextureDimension::D2,
                                    format: wgpu::TextureFormat::Rgba16Float,
                                    usage: wgpu::TextureUsages::TEXTURE_BINDING
                                        | wgpu::TextureUsages::STORAGE_BINDING,
                                    view_formats: &[],
                                })
                                .create_view(&Default::default())
                        };
                        let (a, b) = (buffer(), buffer());
                        let (x, y) = (w.div_ceil(8), h.div_ceil(8));
                        let [reduce, horizontal, vertical, expand] = &self.colour_grid;
                        dispatch(reduce, input_texture_view, &a, x, y);
                        dispatch(horizontal, &a, &b, x, y);
                        dispatch(vertical, &b, &a, x, y);
                        dispatch(
                            expand,
                            &a,
                            &blur_target,
                            input_width.div_ceil(16),
                            input_height.div_ceil(16),
                        );
                    } else {
                        dispatch(
                            &self.h_blur_pipeline,
                            input_texture_view,
                            ping_pong_view,
                            input_width.div_ceil(16),
                            blurred_rows.div_ceil(16),
                        );
                        dispatch(
                            &self.v_blur_pipeline,
                            ping_pong_view,
                            &blur_target,
                            input_width.div_ceil(16),
                            input_height.div_ceil(16),
                        );
                    }

                    gpu_submit::submit(
                        device,
                        queue,
                        "tile blur",
                        u64::from(input_width) * u64::from(blurred_rows),
                        Some(blur_encoder.finish()),
                    );
                    if field.is_some() {
                        upsample(Some(&blur_target));
                    }
                    if let (Some((pass, field)), Some(small)) = (region, tile.views[2].as_ref()) {
                        pass.level(
                            device,
                            queue,
                            field,
                            input_texture_view,
                            (input_x_start, input_y_start),
                            (input_width, input_height),
                            &blur_target,
                            small,
                            &output_view,
                            overlap,
                            raises_shadows(adjustments),
                        );
                    }
                    Some(output_view)
                };

                let sharpness_blur = run_blur(0, 1.0);
                // The small blur before the tonal one: tone version 27's
                // raised Shadows level reads it (`shadows_region`).
                let clarity_blur = run_blur(2, 8.0);
                let tonal_blur = run_blur(1, 3.5);
                let structure_blur = run_blur(3, 40.0);
                let nr_blur = run_blur(4, 2.0);
                // Display frames cache the detail stage with the blurs if all
                // their tiles fit the cache budget (`detail_fits`).
                // 32-bit floats: 16-bit rounding flipped strongly saturated
                // channels near zero by up to 220 levels after Vibrance.
                let detail_bytes = input_width as usize * input_height as usize * 16;
                let detail_key = DetailKey::of(&adjustments.global);
                #[cfg(test)]
                let force_inline_detail = self
                    .force_inline_detail
                    .load(std::sync::atomic::Ordering::Relaxed);
                #[cfg(not(test))]
                let force_inline_detail = false;
                // An export builds the stage of every tile in the pass.
                let detail_pipeline = export_detail.or_else(|| {
                    (retain_intermediates
                        && !force_full_preparation
                        && !force_inline_detail
                        && detail_fits
                        && DetailKey::active(&adjustments.global)
                        && tile.bytes
                            + if tile.detail.is_some() {
                                0
                            } else {
                                detail_bytes
                            }
                            <= kept_tiles(&cache, None))
                    .then(|| self.detail_pipeline_slot(detail_slot_of(adjustments)))
                    .flatten()
                });
                let mut build_detail = false;
                let detail_view = match (detail_pipeline, tile.detail.take()) {
                    // An export's tiles are not kept: one texture serves
                    // them all (wgpu clears a new one before its first use).
                    (Some(_), previous) if export_detail.is_some() => {
                        tile.detail = previous;
                        build_detail = true;
                        Some(self.export_detail_tile(tile_size).view.clone())
                    }
                    (None, previous) => {
                        tile.detail = previous;
                        None
                    }
                    (Some(_), Some((key, view))) if key == detail_key => {
                        tile.detail = Some((key, view.clone()));
                        Some(view)
                    }
                    (Some(_), previous) => {
                        let view = previous.map(|(_, view)| view).unwrap_or_else(|| {
                            tile.bytes += detail_bytes;
                            device
                                .create_texture(&wgpu::TextureDescriptor {
                                    label: Some("Cached detail tile"),
                                    size: input_texture_size,
                                    mip_level_count: 1,
                                    sample_count: 1,
                                    dimension: wgpu::TextureDimension::D2,
                                    format: wgpu::TextureFormat::Rgba32Float,
                                    usage: wgpu::TextureUsages::TEXTURE_BINDING
                                        | wgpu::TextureUsages::STORAGE_BINDING,
                                    view_formats: &[],
                                })
                                .create_view(&Default::default())
                        });
                        tile.detail = Some((detail_key, view.clone()));
                        build_detail = true;
                        Some(view)
                    }
                };
                // The fields take their room first (`tile_budget`): a tile
                // kept beside them was drawn from memory the budget counts
                // (TEXMEM1).
                let budget = kept_tiles(&cache, None);
                if region_kept.is_some() {
                    // Never a tile of this frame for another of it: each
                    // would push out the one the next frame needs first.
                    tile.render = cache.render;
                    cache.free_tiles(budget.saturating_sub(tile.bytes));
                }
                while region_kept.is_none() && cache.bytes + tile.bytes > budget {
                    let Some(oldest) = cache.tiles.pop_back() else {
                        break;
                    };
                    cache.bytes -= oldest.bytes;
                }
                if retain_intermediates
                    && !margin_piece
                    && tile.bytes > 0
                    && tile.bytes <= budget
                    && (region_kept.is_none() || cache.bytes + tile.bytes <= budget)
                {
                    cache.bytes += tile.bytes;
                    cache.tiles.push_front(tile);
                }
                cache.keep_within(blur_room.bytes);
                drop(cache);

                let mut bind_group_entries = vec![
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(input_texture_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(output_tile_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: self.adjustments_buffer.as_entire_binding(),
                    },
                ];
                bind_group_entries.push(wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&mask_texture_view),
                });
                bind_group_entries.push(wgpu::BindGroupEntry {
                    binding: 3 + MAX_MASK_BINDINGS,
                    resource: wgpu::BindingResource::TextureView(&lut_texture_view),
                });
                bind_group_entries.push(wgpu::BindGroupEntry {
                    binding: 4 + MAX_MASK_BINDINGS,
                    resource: wgpu::BindingResource::Sampler(&lut_sampler),
                });

                bind_group_entries.push(wgpu::BindGroupEntry {
                    binding: 5 + MAX_MASK_BINDINGS,
                    resource: wgpu::BindingResource::TextureView(
                        sharpness_blur.as_ref().unwrap_or(&self.dummy_blur_view),
                    ),
                });
                bind_group_entries.push(wgpu::BindGroupEntry {
                    binding: 6 + MAX_MASK_BINDINGS,
                    resource: wgpu::BindingResource::TextureView(
                        tonal_blur.as_ref().unwrap_or(&self.dummy_blur_view),
                    ),
                });
                bind_group_entries.push(wgpu::BindGroupEntry {
                    binding: 7 + MAX_MASK_BINDINGS,
                    resource: wgpu::BindingResource::TextureView(
                        clarity_blur.as_ref().unwrap_or(&self.dummy_blur_view),
                    ),
                });
                bind_group_entries.push(wgpu::BindGroupEntry {
                    binding: 8 + MAX_MASK_BINDINGS,
                    resource: wgpu::BindingResource::TextureView(
                        structure_blur.as_ref().unwrap_or(&self.dummy_blur_view),
                    ),
                });
                bind_group_entries.push(wgpu::BindGroupEntry {
                    binding: 17,
                    resource: wgpu::BindingResource::TextureView(
                        nr_blur.as_ref().unwrap_or(&self.dummy_blur_view),
                    ),
                });

                bind_group_entries.push(wgpu::BindGroupEntry {
                    binding: 18,
                    resource: wgpu::BindingResource::TextureView(&relight_depth_view.legacy),
                });
                bind_group_entries.push(wgpu::BindGroupEntry {
                    binding: 19,
                    resource: wgpu::BindingResource::TextureView(&relight_depth_view.camera),
                });
                bind_group_entries.push(wgpu::BindGroupEntry {
                    binding: 20,
                    resource: wgpu::BindingResource::TextureView(&relight_depth_view.scene),
                });
                bind_group_entries.push(wgpu::BindGroupEntry {
                    binding: 21,
                    resource: wgpu::BindingResource::TextureView(&relight_pattern_view),
                });
                bind_group_entries.push(wgpu::BindGroupEntry {
                    binding: 22,
                    resource: wgpu::BindingResource::TextureView(
                        chroma.map_or(&self.dummy_blur_view, |(packed, _)| packed),
                    ),
                });
                bind_group_entries.push(wgpu::BindGroupEntry {
                    binding: 23,
                    resource: wgpu::BindingResource::TextureView(
                        chroma.map_or(&self.dummy_blur_view, |(_, energy)| energy),
                    ),
                });
                // Without a gate the placeholder's zeros leave every
                // pixel's side level open (`edge_v25_side`).
                bind_group_entries.push(wgpu::BindGroupEntry {
                    binding: EDGE_GATE_BINDING,
                    resource: wgpu::BindingResource::TextureView(
                        edge_gate
                            .as_ref()
                            .map_or(&self.dummy_blur_view, edge_gate::Field::view),
                    ),
                });
                bind_group_entries.push(wgpu::BindGroupEntry {
                    binding: TEXTURE_LEVELS_BINDING,
                    resource: wgpu::BindingResource::TextureView(
                        texture_field
                            .as_ref()
                            .map_or(&self.dummy_level_array_view, clarity_base::Field::view),
                    ),
                });
                bind_group_entries.push(wgpu::BindGroupEntry {
                    binding: CLARITY_LOWER_BINDING,
                    resource: wgpu::BindingResource::TextureView(
                        clarity_lower_field
                            .as_ref()
                            .map_or(&self.dummy_blur_view, clarity_lower::Field::view),
                    ),
                });
                let use_flare = adjustments.global.flare_amount > 0.0;
                bind_group_entries.push(wgpu::BindGroupEntry {
                    binding: 9 + MAX_MASK_BINDINGS,
                    resource: wgpu::BindingResource::TextureView(if use_flare {
                        &self.flare_ghosts_view
                    } else {
                        &self.dummy_blur_view
                    }),
                });
                bind_group_entries.push(wgpu::BindGroupEntry {
                    binding: 10 + MAX_MASK_BINDINGS,
                    resource: wgpu::BindingResource::Sampler(&self.flare_sampler),
                });

                bind_group_entries.push(wgpu::BindGroupEntry {
                    binding: 12,
                    resource: self.prepared_layers_buffer.as_entire_binding(),
                });
                bind_group_entries.push(wgpu::BindGroupEntry {
                    binding: 13,
                    resource: self.curve_luts_buffer.as_entire_binding(),
                });
                bind_group_entries.push(wgpu::BindGroupEntry {
                    binding: 16,
                    resource: self.render_regions_buffer.as_entire_binding(),
                });
                bind_group_entries.push(wgpu::BindGroupEntry {
                    binding: 24,
                    resource: layer_sums_buffer.as_entire_binding(),
                });
                bind_group_entries.push(wgpu::BindGroupEntry {
                    binding: 26,
                    resource: lut_shaper.as_entire_binding(),
                });
                bind_group_entries.push(wgpu::BindGroupEntry {
                    binding: 27,
                    resource: film_grain.as_entire_binding(),
                });
                // The terms pass takes the main pass's resources (an 8-bit
                // output, which it only measures) and writes the terms the
                // main pass reads.
                let terms = terms_pass.as_ref().map(|(pipeline, passes)| {
                    let tiles = passes.terms_tiles(self);
                    let mut entries = bind_group_entries.clone();
                    entries[1].resource =
                        wgpu::BindingResource::TextureView(&self.tile_output_texture_view);
                    if half_terms {
                        for entry in &mut entries {
                            if entry.binding == 16 {
                                entry.resource = passes.terms_regions().as_entire_binding();
                            }
                        }
                    }
                    entries.push(wgpu::BindGroupEntry {
                        binding: 14,
                        resource: wgpu::BindingResource::TextureView(&self.dummy_blur_view),
                    });
                    for (binding, tile) in
                        effect_passes::TERMS_OUTPUT_BINDINGS.into_iter().zip(tiles)
                    {
                        entries.push(wgpu::BindGroupEntry {
                            binding,
                            resource: wgpu::BindingResource::TextureView(&tile.view),
                        });
                    }
                    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("Effect Terms Bind Group"),
                        layout: passes.terms_bind_group_layout(),
                        entries: &entries,
                    });
                    (pipeline, bind_group, tiles)
                });
                // The finish pass, and a drag's grain field pass over its
                // blocks with the same resources (G76/GRN3, GRN6).
                let (finish, grain_field) = match &finish_pass {
                    Some((pipeline, colour, views, passes)) => {
                        let entries = vec![
                            bind_group_entries[0].clone(),
                            bind_group_entries[1].clone(),
                            bind_group_entries[2].clone(),
                            wgpu::BindGroupEntry {
                                binding: 27,
                                resource: film_grain.as_entire_binding(),
                            },
                            wgpu::BindGroupEntry {
                                binding: ANALYTICS_OUTPUT_BINDING,
                                resource: wgpu::BindingResource::TextureView(
                                    match analytics_tile {
                                        Some((_, view)) => view,
                                        None => {
                                            &self.no_analytics_output
                                                [usize::from(high_precision_layout)]
                                        }
                                    },
                                ),
                            },
                            wgpu::BindGroupEntry {
                                binding: effect_passes::FINISH_COLOUR_BINDING,
                                resource: wgpu::BindingResource::TextureView(&colour.view),
                            },
                            wgpu::BindGroupEntry {
                                binding: effect_passes::FINISH_VIEWS_BINDING,
                                resource: wgpu::BindingResource::TextureView(&views.view),
                            },
                        ];
                        fn with<'a>(
                            regions: &'a wgpu::Buffer,
                            field: &'a wgpu::TextureView,
                        ) -> [wgpu::BindGroupEntry<'a>; 2] {
                            [
                                wgpu::BindGroupEntry {
                                    binding: 16,
                                    resource: regions.as_entire_binding(),
                                },
                                wgpu::BindGroupEntry {
                                    binding: effect_passes::GRAIN_FIELD_BINDING,
                                    resource: wgpu::BindingResource::TextureView(field),
                                },
                            ]
                        }
                        // Made on a drag's first frame with film grain.
                        let field_tile = half_grain.then(|| &passes.field_tile(self).view);
                        let mut finish_entries = entries.clone();
                        finish_entries.extend(with(
                            &self.render_regions_buffer,
                            field_tile.unwrap_or(passes.no_colour()),
                        ));
                        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                            label: Some("Finish Pass Bind Group"),
                            layout: passes.finish_bind_group_layout(deferred),
                            entries: &finish_entries,
                        });
                        let grain_field = if let Some(field_tile) = field_tile {
                            let mut field_entries = entries;
                            field_entries.extend(with(passes.field_regions(), passes.no_colour()));
                            field_entries.push(wgpu::BindGroupEntry {
                                binding: effect_passes::GRAIN_FIELD_OUTPUT_BINDING,
                                resource: wgpu::BindingResource::TextureView(field_tile),
                            });
                            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                                label: Some("Grain Field Bind Group"),
                                layout: passes.field_bind_group_layout(),
                                entries: &field_entries,
                            });
                            Some((passes.field_pipeline(device)?, bind_group))
                        } else {
                            None
                        };
                        (Some((pipeline, bind_group)), grain_field)
                    }
                    None => (None, None),
                };
                if let Some(passes) = &self.effect_passes {
                    // What a main pass stores for the finish pass, or 1 x 1
                    // textures a frame without one leaves alone.
                    bind_group_entries.push(wgpu::BindGroupEntry {
                        binding: effect_passes::VIEWS_OUTPUT_BINDING,
                        resource: wgpu::BindingResource::TextureView(match &finish_pass {
                            Some((_, _, views, _)) => &views.view,
                            None => &passes.views(self, false).view,
                        }),
                    });
                    bind_group_entries.push(wgpu::BindGroupEntry {
                        binding: effect_passes::COLOUR_OUTPUT_BINDING,
                        resource: wgpu::BindingResource::TextureView(match &finish_pass {
                            Some((_, colour, _, _)) => &colour.view,
                            None => probe_tile.map_or(passes.no_colour(), |tile| &tile.view),
                        }),
                    });
                    if self.display_shader.tone_split().is_some() {
                        bind_group_entries
                            .extend(passes.split_entries(self, split_parts.as_ref().map(|_| 2)));
                    }
                    for (index, binding) in
                        effect_passes::TERMS_INPUT_BINDINGS.into_iter().enumerate()
                    {
                        bind_group_entries.push(wgpu::BindGroupEntry {
                            binding,
                            resource: wgpu::BindingResource::TextureView(match &terms {
                                Some((_, _, tiles)) => &tiles[index].view,
                                None => &self.dummy_blur_view,
                            }),
                        });
                    }
                }
                let crop_x_start = x_start - input_x_start;
                let crop_y_start = y_start - input_y_start;

                if build_detail {
                    // The whole tile, so later partial frames find every pixel.
                    let mut detail_adjustments = boxed_uniforms(adjustments);
                    detail_adjustments.tile_offset_x = input_x_start;
                    detail_adjustments.tile_offset_y = input_y_start;
                    detail_adjustments.render_region =
                        [crop_x_start, crop_y_start, tile_width, tile_height];
                    detail_adjustments.detail_cache = [0; 4];
                    detail_adjustments.source_window = source_window;
                    queue.write_buffer(
                        &self.adjustments_buffer,
                        0,
                        bytemuck::bytes_of(&*detail_adjustments),
                    );
                    let mut detail_entries = bind_group_entries.clone();
                    // The detail layout's (unwritten) output is the 8-bit
                    // tile; an export's main pass writes the float one.
                    detail_entries[1].resource =
                        wgpu::BindingResource::TextureView(&self.tile_output_texture_view);
                    detail_entries.push(wgpu::BindGroupEntry {
                        binding: 14,
                        resource: wgpu::BindingResource::TextureView(&self.dummy_blur_view),
                    });
                    detail_entries.push(wgpu::BindGroupEntry {
                        binding: 15,
                        resource: wgpu::BindingResource::TextureView(detail_view.as_ref().unwrap()),
                    });
                    let detail_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("Detail Bind Group"),
                        layout: &self.detail_bgl,
                        entries: &detail_entries,
                    });
                    let mut encoder = device.create_command_encoder(&Default::default());
                    {
                        let mut pass = encoder.begin_compute_pass(&Default::default());
                        pass.set_pipeline(detail_pipeline.unwrap());
                        pass.set_bind_group(0, &detail_bind_group, &[]);
                        pass.dispatch_workgroups(
                            tile_width.div_ceil(8),
                            tile_height.div_ceil(8),
                            1,
                        );
                    }
                    gpu_submit::submit(
                        device,
                        queue,
                        "tile detail",
                        u64::from(tile_width) * u64::from(tile_height),
                        Some(encoder.finish()),
                    );
                }
                bind_group_entries.push(wgpu::BindGroupEntry {
                    binding: 14,
                    resource: wgpu::BindingResource::TextureView(
                        detail_view.as_ref().unwrap_or(&self.dummy_blur_view),
                    ),
                });
                // A display variant with the effect passes has the 8-bit
                // layout, also for an export into the deferred tile (its
                // finish pass writes that).
                let main_pass_layout = passes.is_some() && high_precision_layout;
                bind_group_entries.push(wgpu::BindGroupEntry {
                    binding: ANALYTICS_OUTPUT_BINDING,
                    resource: wgpu::BindingResource::TextureView(match analytics_tile {
                        Some((_, view)) => view,
                        None => {
                            &self.no_analytics_output
                                [usize::from(high_precision_layout && !main_pass_layout)]
                        }
                    }),
                });
                if main_pass_layout {
                    bind_group_entries[1].resource =
                        wgpu::BindingResource::TextureView(&self.tile_output_texture_view);
                }
                // The parts of a split main pass: its resources, with their
                // own tiles to write and read.
                let split = split_parts.as_ref().zip(passes).map(|(parts, passes)| {
                    [0, 1].map(|part| {
                        let mut entries = bind_group_entries.clone();
                        let own = passes.split_entries(self, Some(part));
                        for entry in &mut entries {
                            if let Some(own) = own.iter().find(|own| own.binding == entry.binding) {
                                *entry = own.clone();
                            }
                        }
                        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                            label: Some("Split Part Bind Group"),
                            layout: if main_pass_layout {
                                &self.main_bgl
                            } else {
                                output_bgl
                            },
                            entries: &entries,
                        });
                        (&parts[part], bind_group)
                    })
                });
                let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("Tile Bind Group"),
                    layout: if main_pass_layout {
                        &self.main_bgl
                    } else {
                        output_bgl
                    },
                    entries: &bind_group_entries,
                });

                // Every retained region of the tile in one dispatch: the shader
                // maps each workgroup to its region (render_regions), so a
                // partial frame costs one submit instead of one per region.
                let mut regions: Vec<[u32; 4]> = retained_regions
                    .iter()
                    .map(|retained| {
                        [
                            retained.x - input_x_start,
                            retained.y - input_y_start,
                            retained.width,
                            retained.height,
                        ]
                    })
                    .collect();
                // Keep the former full-halo dispatch available as a pixel
                // reference for the existing GPU regression suite.
                #[cfg(test)]
                if force_full_preparation {
                    regions = vec![[0, 0, input_width, input_height]];
                }
                if regions.len() > MAX_RENDER_REGIONS {
                    let bounds = retained_regions
                        .iter()
                        .fold(None, |union, region| Some(union_roi(union, *region)))
                        .unwrap();
                    regions = vec![[
                        bounds.x - input_x_start,
                        bounds.y - input_y_start,
                        bounds.width,
                        bounds.height,
                    ]];
                }
                // A drag's frame renders the first pixel of every block a
                // region touches, which the passes over the blocks read: a
                // region not starting on a block's first column or row
                // starts earlier (in the tile; those pixels are rendered, not
                // kept).
                if block_shift > 0 {
                    for region in &mut regions {
                        *region = effect_passes::with_block_starts(
                            *region,
                            [input_x_start, input_y_start],
                            block_shift,
                        );
                    }
                }
                let workgroups: u32 = regions
                    .iter()
                    .map(|region| region[2].div_ceil(8) * region[3].div_ceil(8))
                    .sum();
                let shift = |read: u32, input_start: u32, bound: u32| {
                    dither_shift(whole_tile_inputs, read, input_start, bound)
                };
                let mut region_data = vec![[
                    regions.len() as u32,
                    shift(read_x, input_x_start, dither_origin.0),
                    shift(read_y, input_y_start, dither_origin.1),
                    0,
                ]];
                region_data.extend_from_slice(&regions);
                queue.write_buffer(
                    &self.render_regions_buffer,
                    0,
                    bytemuck::cast_slice(&region_data),
                );
                // A drag's terms pass and grain field pass cover the
                // regions' blocks (4 x 4 or 2 x 2 each).
                let block_workgroups = |shift: u32, buffer: &wgpu::Buffer| -> u32 {
                    let blocks = effect_passes::block_regions(
                        &regions,
                        [input_x_start, input_y_start],
                        shift,
                    );
                    let mut data = vec![region_data[0]];
                    data.extend_from_slice(&blocks);
                    queue.write_buffer(buffer, 0, bytemuck::cast_slice(&data));
                    blocks
                        .iter()
                        .map(|region| region[2].div_ceil(8) * region[3].div_ceil(8))
                        .sum()
                };
                let terms_workgroups = match passes {
                    Some(passes) if half_terms => {
                        block_workgroups(terms_shift, passes.terms_regions())
                    }
                    _ => workgroups,
                };
                let field_workgroups = match passes {
                    Some(passes) if half_grain => {
                        block_workgroups(grain_shift, passes.field_regions())
                    }
                    _ => workgroups,
                };
                let mut tile_adjustments = boxed_uniforms(adjustments);
                tile_adjustments.tile_offset_x = input_x_start;
                tile_adjustments.tile_offset_y = input_y_start;
                tile_adjustments.render_region = regions[0];
                // y: the main pass leaves the finish to its pass (the display
                // source's `FINISH_MAIN_END`; shader.wgsl reads only x).
                tile_adjustments.detail_cache = [
                    u32::from(detail_view.is_some()),
                    u32::from(finish_pass.is_some()),
                    // z: the terms' block shift (`terms_shift`), w: the grain
                    // field's (`grain_shift`).
                    terms_shift,
                    grain_shift,
                ];
                tile_adjustments.source_window = source_window;
                queue.write_buffer(
                    &self.adjustments_buffer,
                    0,
                    bytemuck::bytes_of(&*tile_adjustments),
                );
                let mut main_encoder = device.create_command_encoder(&Default::default());
                let tile_pixels = u64::from(tile_width) * u64::from(tile_height);
                if let Some((pipeline, bind_group, _)) = &terms {
                    let mut pass = main_encoder.begin_compute_pass(&Default::default());
                    pass.set_pipeline(pipeline);
                    pass.set_bind_group(0, bind_group, &[]);
                    pass.dispatch_workgroups(
                        RENDER_REGION_GROUPS_X,
                        terms_workgroups.div_ceil(RENDER_REGION_GROUPS_X),
                        1,
                    );
                }
                for (pipeline, bind_group) in split.iter().flatten() {
                    let mut pass = main_encoder.begin_compute_pass(&Default::default());
                    pass.set_pipeline(pipeline);
                    pass.set_bind_group(0, bind_group, &[]);
                    pass.dispatch_workgroups(
                        RENDER_REGION_GROUPS_X,
                        workgroups.div_ceil(RENDER_REGION_GROUPS_X),
                        1,
                    );
                }
                {
                    let mut compute_pass = main_encoder.begin_compute_pass(&Default::default());
                    compute_pass.set_pipeline(output_pipeline);
                    compute_pass.set_bind_group(0, &bind_group, &[]);
                    compute_pass.dispatch_workgroups(
                        RENDER_REGION_GROUPS_X,
                        workgroups.div_ceil(RENDER_REGION_GROUPS_X),
                        1,
                    );
                }
                if let Some((pipeline, bind_group)) = &grain_field {
                    let mut pass = main_encoder.begin_compute_pass(&Default::default());
                    pass.set_pipeline(pipeline);
                    pass.set_bind_group(0, bind_group, &[]);
                    pass.dispatch_workgroups(
                        RENDER_REGION_GROUPS_X,
                        field_workgroups.div_ceil(RENDER_REGION_GROUPS_X),
                        1,
                    );
                }
                if let Some((pipeline, bind_group)) = &finish {
                    let mut pass = main_encoder.begin_compute_pass(&Default::default());
                    pass.set_pipeline(pipeline);
                    pass.set_bind_group(0, bind_group, &[]);
                    pass.dispatch_workgroups(
                        RENDER_REGION_GROUPS_X,
                        workgroups.div_ceil(RENDER_REGION_GROUPS_X),
                        1,
                    );
                }
                if let Some(targets) = &display_targets {
                    let tile_analytics = &analytics_tile.expect("display frames write analytics").0;
                    for retained in &retained_regions {
                        for (from, to) in [
                            (&self.tile_output_texture, &targets.working_texture),
                            (tile_analytics, &targets.analytics_texture),
                        ] {
                            main_encoder.copy_texture_to_texture(
                                wgpu::TexelCopyTextureInfo {
                                    texture: from,
                                    mip_level: 0,
                                    origin: wgpu::Origin3d {
                                        x: retained.x - input_x_start,
                                        y: retained.y - input_y_start,
                                        z: 0,
                                    },
                                    aspect: wgpu::TextureAspect::All,
                                },
                                wgpu::TexelCopyTextureInfo {
                                    texture: to,
                                    mip_level: 0,
                                    origin: wgpu::Origin3d {
                                        x: retained.x - target.x,
                                        y: retained.y - target.y,
                                        z: 0,
                                    },
                                    aspect: wgpu::TextureAspect::All,
                                },
                                wgpu::Extent3d {
                                    width: retained.width,
                                    height: retained.height,
                                    depth_or_array_layers: 1,
                                },
                            );
                        }
                    }
                }
                gpu_submit::submit(
                    device,
                    queue,
                    "tile passes",
                    tile_pixels,
                    Some(main_encoder.finish()),
                );

                if !output_to_display {
                    if deferred && regions.len() != 1 {
                        return Err("A deferred render needs one region per tile.".to_string());
                    }
                    let placement = TilePlacement {
                        x: x_start - bounds.x,
                        y: y_start - bounds.y,
                        width: tile_width,
                        height: tile_height,
                    };
                    for target in &mut targets {
                        if let Some((pipeline, bind_group, output)) = &target.encode {
                            let mut encode_adjustments = boxed_uniforms(&tile_adjustments);
                            encode_adjustments.global.output_space = output.output_space;
                            encode_adjustments.global.output_matrix = output.output_matrix;
                            queue.write_buffer(
                                &self.adjustments_buffer,
                                0,
                                bytemuck::bytes_of(&*encode_adjustments),
                            );
                            let mut encoder = device.create_command_encoder(&Default::default());
                            {
                                let mut pass = encoder.begin_compute_pass(&Default::default());
                                pass.set_pipeline(pipeline);
                                pass.set_bind_group(0, bind_group, &[]);
                                pass.dispatch_workgroups(
                                    regions[0][2].div_ceil(8),
                                    regions[0][3].div_ceil(8),
                                    1,
                                );
                            }
                            gpu_submit::submit(
                                device,
                                queue,
                                "tile encode",
                                u64::from(tile_width) * u64::from(tile_height),
                                Some(encoder.finish()),
                            );
                        }
                        // The copy of this tile is read back while the GPU
                        // renders the next one (queue order keeps the shared
                        // output texture intact).
                        let next = begin_texture_readback(
                            device,
                            queue,
                            target.texture,
                            wgpu::Origin3d {
                                x: crop_x_start,
                                y: crop_y_start,
                                z: 0,
                            },
                            wgpu::Extent3d {
                                width: tile_width,
                                height: tile_height,
                                depth_or_array_layers: 1,
                            },
                            target.bytes_per_pixel,
                            Some(&self.readback_pool),
                        );
                        if let Some((previous, previous_placement)) =
                            target.pending.replace((next, placement))
                        {
                            #[cfg(feature = "performance-profiling")]
                            let _readback_stage =
                                crate::performance::PerformanceStage::new("gpu_tile_readback");
                            finish_texture_readback_with(
                                device,
                                queue,
                                previous,
                                Some(&self.readback_pool),
                                |rows, stride, _| {
                                    target.store(previous_placement, out_width, rows, stride)
                                },
                            )??;
                        }
                    }
                }
            }
        }

        for target in &mut targets {
            if let Some((previous, placement)) = target.pending.take() {
                #[cfg(feature = "performance-profiling")]
                let _readback_stage =
                    crate::performance::PerformanceStage::new("gpu_tile_readback");
                finish_texture_readback_with(
                    device,
                    queue,
                    previous,
                    Some(&self.readback_pool),
                    |rows, stride, _| target.store(placement, out_width, rows, stride),
                )??;
            }
        }

        if let Some(state) = if margin_piece {
            previous_display_state
        } else {
            display_state
        } {
            *self
                .display_render_state
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(state);
        }
        Ok((
            targets.into_iter().map(|target| target.pixels).collect(),
            out_width,
            out_height,
            bounds.x,
            bounds.y,
        ))
    }
}

/// An input texture uploaded before the GPU processor is taken, so that the
/// caller can release its CPU pixels before rendering.
pub struct UploadedImage(Box<GpuImageCache>, Option<Box<UploadedMasks>>);

impl UploadedImage {
    /// Renders with these mask layers in place of the request's bitmaps
    /// (which must then be empty).
    pub fn with_masks(self, masks: UploadedMasks) -> Self {
        Self(self.0, Some(Box::new(masks)))
    }

    /// Keeps the upload for several renders ([`RenderSource::Kept`]).
    pub fn keep(self) -> KeptUpload {
        let Self(cache, masks) = self;
        KeptUpload {
            width: cache.width,
            height: cache.height,
            cache: Mutex::new(Some(*cache)),
            masks,
        }
    }
}

/// An uploaded source rendered more than once, as a photo exported with
/// several recipes: what the first render builds for it (the colour noise
/// textures) serves the next ones, and nothing is uploaded again.
pub struct KeptUpload {
    width: u32,
    height: u32,
    cache: Mutex<Option<GpuImageCache>>,
    masks: Option<Box<UploadedMasks>>,
}

impl KeptUpload {
    /// Width and height of the uploaded photo and of its renders.
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }
}

/// Uploads a CPU-readback source for [`process_and_get_dynamic_image_inner`].
/// `None` means the image exceeds the GPU's texture limits; render it from
/// [`RenderSource::Image`] instead, which renders it in windows.
/// `color_noise` (Some((linear, tuning))) also builds the chroma pyramid
/// the multi-scale colour noise reduction of that tuning needs, while the
/// CPU pixels exist.
pub fn upload_render_source(
    context: &GpuContext,
    image: &DynamicImage,
    transform_hash: u64,
    color_noise: Option<(bool, color_noise::Tuning)>,
) -> Result<Option<UploadedImage>, String> {
    let (width, height) = image.dimensions();
    let max_dim = context.limits.max_texture_dimension_2d;
    if width > max_dim || height > max_dim {
        return Ok(None);
    }
    #[cfg(feature = "performance-profiling")]
    let _stage = crate::performance::PerformanceStage::new("gpu_texture_upload");
    let texture = gpu_scoped(&context.device, || {
        create_input_texture(
            &context.device,
            &context.queue,
            image,
            INPUT_UPLOAD_BAND_ROWS,
        )
    })??;
    let texture_view = texture.create_view(&Default::default());
    // Version 11 builds its pyramid on the GPU from the uploaded texture.
    let chroma = color_noise
        .filter(|(_, tuning)| !tuning.gpu_pyramid)
        .and_then(|(linear, tuning)| ChromaPyramid::build_for(image, linear, &tuning))
        .map(Arc::new);
    Ok(Some(UploadedImage(
        Box::new(GpuImageCache {
            device: Arc::downgrade(&context.device),
            texture,
            texture_view,
            width,
            height,
            transform_hash,
            chroma,
            chroma_gpu: None,
            chroma_levels: None,
            chroma_given: None,
            spare: None,
            tone_proxy: None,
            region: None,
        }),
        None,
    )))
}

/// [`upload_render_source`] of the result of the recipe's edge-fringe pass
/// on `warped` (`adjustments`) cropped to `window` (x, y, width, height),
/// with the pass writing its result straight into the input texture
/// (`edge_fringe::apply_for_recipe_into_texture`): the same texels, without
/// reading the pass's result back and converting it on the CPU. For
/// recipes whose pass runs into a texture
/// (`edge_fringe::runs_into_texture`), a window within the GPU's texture
/// size, and no colour noise pyramid built on the CPU; `None` otherwise.
pub fn upload_fringed_render_source(
    context: &GpuContext,
    warped: &DynamicImage,
    adjustments: &serde_json::Value,
    window: [u32; 4],
    transform_hash: u64,
    color_noise: Option<(bool, color_noise::Tuning)>,
) -> Result<Option<UploadedImage>, String> {
    let [_, _, width, height] = window;
    let max_dim = context.limits.max_texture_dimension_2d;
    if width > max_dim
        || height > max_dim
        || color_noise.is_some_and(|(_, tuning)| !tuning.gpu_pyramid)
        || !rawtonic_engine::edge_fringe::runs_into_texture(warped, adjustments)
    {
        return Ok(None);
    }
    #[cfg(feature = "performance-profiling")]
    let _stage = crate::performance::PerformanceStage::new("transform_fringe");
    let texture = gpu_scoped(&context.device, || {
        let texture = input_texture(&context.device, width, height);
        rawtonic_engine::edge_fringe::apply_for_recipe_into_texture(
            &context.device,
            &context.queue,
            warped,
            adjustments,
            window,
            &texture,
        )
        .map(|()| texture)
    })??;
    let texture_view = texture.create_view(&Default::default());
    Ok(Some(UploadedImage(
        Box::new(GpuImageCache {
            device: Arc::downgrade(&context.device),
            texture,
            texture_view,
            width,
            height,
            transform_hash,
            chroma: None,
            chroma_gpu: None,
            chroma_levels: None,
            chroma_given: None,
            spare: None,
            tone_proxy: None,
            region: None,
        }),
        None,
    )))
}

/// Frees the GPU resources dropped since the last poll. wgpu keeps a
/// dropped buffer or texture allocated until a poll finds the submissions
/// that used it done; a full-size one dropped between two stages of an
/// export otherwise stays beside the next stage's allocations (the colour
/// noise levels held 1.4 GB through a 60 MP render; notes:
/// benchmark-results/mem11-2026-11-17). Waits for the queued GPU work.
pub fn free_dropped_resources(device: &wgpu::Device) {
    let wait = wgpu::PollType::Wait {
        submission_index: None,
        timeout: Some(std::time::Duration::from_secs(5)),
    };
    let _ = poll(device, wait);
}

/// What [`upload_warped_render_source`] made of its source.
pub enum WarpedUpload {
    /// The warped, fringe-corrected photo in a render's input texture.
    Uploaded(UploadedImage),
    /// Not on the GPU: the source handed back for the CPU path.
    NotOnGpu(Arc<DynamicImage>),
}

/// [`upload_fringed_render_source`] of `source` before its warp, where the
/// recipe's warp runs on the GPU (`renderVersion` 7,
/// `warp_gpu::upload_frame`): the edge-fringe pass reads its bands from
/// the warped frame there, so the photo goes up once as decoded and the
/// warped frame is neither read back nor uploaded again. The texels equal
/// those of [`upload_fringed_render_source`] of the same warp read back
/// (`apply_warp`). [`WarpedUpload::NotOnGpu`] where any of it does not run
/// on the GPU. `is_raw` as `apply_warp`. Once the photo is on the GPU this
/// reference to `source` is dropped, so a source no one else holds is freed
/// before the warped frame is allocated (12 bytes a pixel; notes:
/// benchmark-results/mem11-2026-11-17).
pub fn upload_warped_render_source(
    context: &GpuContext,
    source: Arc<DynamicImage>,
    adjustments: &serde_json::Value,
    is_raw: bool,
    window: [u32; 4],
    transform_hash: u64,
    color_noise: Option<(bool, color_noise::Tuning)>,
) -> Result<WarpedUpload, String> {
    let [_, _, width, height] = window;
    let max_dim = context.limits.max_texture_dimension_2d;
    if width > max_dim
        || height > max_dim
        || color_noise.is_some_and(|(_, tuning)| !tuning.gpu_pyramid)
        || !rawtonic_engine::edge_fringe::runs_into_texture(&source, adjustments)
    {
        return Ok(WarpedUpload::NotOnGpu(source));
    }
    #[cfg(feature = "performance-profiling")]
    let warp_stage = crate::performance::PerformanceStage::new("transform_warp_gpu");
    let uploaded = rawtonic_engine::warp_gpu::upload_frame(
        &context.device,
        &context.queue,
        &source,
        adjustments,
        is_raw,
    )?;
    let Some(uploaded) = uploaded else {
        return Ok(WarpedUpload::NotOnGpu(source));
    };
    let source_size = source.dimensions();
    drop(source);
    rawtonic_runtime::allocator::release_freed_memory();
    let warped = uploaded.warp_into_buffer(&context.queue)?;
    #[cfg(feature = "performance-profiling")]
    drop(warp_stage);
    #[cfg(feature = "performance-profiling")]
    let _stage = crate::performance::PerformanceStage::new("transform_fringe");
    let texture = gpu_scoped(&context.device, || {
        let texture = input_texture(&context.device, width, height);
        rawtonic_engine::edge_fringe::apply_for_recipe_into_texture_from_buffer(
            &context.device,
            &context.queue,
            &warped,
            source_size,
            adjustments,
            window,
            &texture,
        )
        .map(|()| texture)
    })??;
    drop(warped);
    free_dropped_resources(&context.device);
    let texture_view = texture.create_view(&Default::default());
    Ok(WarpedUpload::Uploaded(UploadedImage(
        Box::new(GpuImageCache {
            device: Arc::downgrade(&context.device),
            texture,
            texture_view,
            width,
            height,
            transform_hash,
            chroma: None,
            chroma_gpu: None,
            chroma_levels: None,
            chroma_given: None,
            spare: None,
            tone_proxy: None,
            region: None,
        }),
        None,
    )))
}

/// The error of a render this GPU cannot do because the photo exceeds its
/// texture size limit. The app translates it (`src/utils/renderErrors.ts`
/// matches this wording).
pub fn texture_limit_error(width: u32, height: u32, max_dim: u32) -> String {
    format!(
        "The image ({width} × {height} px) is larger than this graphics card can render ({max_dim} px per side)."
    )
}

/// The two photo pixels and the second one's weight (in 1/(2 x `map_size`))
/// of map texel `i` along a photo side of `size`, as `flare_tap` in
/// flare.wgsl.
fn flare_tap(i: u32, map_size: u32, size: u32) -> (u32, u32) {
    let denominator = 2 * i64::from(map_size);
    let numerator = (2 * i64::from(i) + 1) * i64::from(size) - i64::from(map_size);
    let base = numerator.div_euclid(denominator);
    let last = i64::from(size) - 1;
    (base.clamp(0, last) as u32, (base + 1).clamp(0, last) as u32)
}

/// The photo pixels Light flare's threshold pass reads, gathered for a render
/// from windows: the 2 x 2 pixels of map texel (x, y) at (2x, 2y), with the
/// texels of the input texture (`rgba_f16_row`). `image` is the photo, or
/// for a region ([`PlacedSource`]) the part of a `photo`-sized photo at
/// `part`: the taps then lie in the photo, those in `part` read from
/// `image` (where `part` starts at `part_in_image`), the others zero (no
/// light: the rest of the photo is not loaded, and repeating the part's
/// edge would stretch a light at it across the map).
fn gather_flare_samples(
    image: &DynamicImage,
    photo: (u32, u32),
    part: Roi,
    part_in_image: (u32, u32),
) -> Vec<f16> {
    use rayon::prelude::*;

    let (width, height) = photo;
    let side = 2 * FLARE_MAP_SIZE;
    let inside = |v: u32, start: u32, size: u32, offset: u32| {
        (v >= start && v - start < size).then(|| v - start + offset)
    };
    let columns: Vec<Option<u32>> = (0..FLARE_MAP_SIZE)
        .flat_map(|i| {
            let (first, second) = flare_tap(i, FLARE_MAP_SIZE, width);
            [first, second].map(|x| inside(x, part.x, part.width, part_in_image.0))
        })
        .collect();
    let mut texels = vec![f16::ZERO; side as usize * side as usize * 4];
    upload_pool().install(|| {
        texels
            .par_chunks_mut(side as usize * 8)
            .enumerate()
            .for_each(|(i, rows)| {
                let (first, second) = flare_tap(i as u32, FLARE_MAP_SIZE, height);
                let ys = [first, second].map(|y| inside(y, part.y, part.height, part_in_image.1));
                for (row, y) in rows.chunks_exact_mut(side as usize * 4).zip(ys) {
                    let Some(y) = y else { continue };
                    for (texel, x) in row.as_chunks_mut::<4>().0.iter_mut().zip(&columns) {
                        if let Some(x) = *x {
                            rgba_f16_row(image, x, y, texel.as_mut_slice());
                        }
                    }
                }
            });
    });
    texels
}

/// Light flare's samples of a whole `photo`-sized photograph `image` (its
/// pixels from the top left; taps beyond it read no light), for the
/// regions cut from it (`PreparedAdjustments::flare_samples`): their flare
/// map then reads every light of the photograph, as its own render does.
pub fn whole_flare_samples(
    image: &DynamicImage,
    photo: (u32, u32),
) -> crate::image_processing::FlareSamples {
    let (width, height) = image.dimensions();
    let texels = gather_flare_samples(
        image,
        photo,
        Roi {
            x: 0,
            y: 0,
            width,
            height,
        },
        (0, 0),
    );
    crate::image_processing::FlareSamples {
        photo_width: photo.0,
        photo_height: photo.1,
        side: 2 * FLARE_MAP_SIZE,
        texels: texels.into_iter().map(f16::to_bits).collect(),
    }
}

/// The flare samples texture of `texels` ([`gather_flare_samples`]).
fn create_flare_samples_texture<T: bytemuck::Pod>(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texels: &[T],
) -> wgpu::Texture {
    let side = 2 * FLARE_MAP_SIZE;
    device.create_texture_with_data(
        queue,
        &wgpu::TextureDescriptor {
            label: Some("Flare Samples"),
            size: wgpu::Extent3d {
                width: side,
                height: side,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        },
        TextureDataOrder::LayerMajor,
        bytemuck::cast_slice(texels),
    )
}

const FLARE_WINDOW_ERROR: &str = "Light flare needs the whole photo on the GPU.";

/// Photo pixels around a rendered pixel that its render may read, for the
/// renders of photos larger than the GPU's texture limit.
///
/// Every input read of the shaders, by the photo's size and the recipe:
/// - blurs (`run_blur`): each tile's blur covers the tile and `TILE_OVERLAP`
///   around it, the horizontal pass reads its radius further (largest base
///   radius 40, Structure), Clarity version 4's block field two blocks more;
/// - Highlights' local contrast: the original 7.5 × scale ring and up to
///   40 × scale for paired samples in raised whites, covered by Structure;
/// - Defringe (`apply_defringe`): up to 18 detail-scaled pixels (the
///   second detector, `apply_defringe2`, up to 16);
/// - Moiré (`apply_moire`): two pattern steps, at most 8 detail-scaled pixels
///   each (`moire_settings`), for the photo and every layer;
/// - chromatic aberration (`apply_ca_correction`): the shift, at most the
///   amount times the distance from the centre;
/// - sharpening (6), luminance noise reduction (4) and diffraction
///   correction (3); the cross-bilateral colour noise reduction reads the
///   blurs only, the multi-scale one (`colorNoiseVersion` 2) the finest
///   level's energy, which reads 1 pixel around each pixel (color_noise.wgsl
///   `finest_energy`), and level 1 of the chroma pyramid, which is built
///   from the whole photo and given to each window with the samples its
///   pixels expand from (`chroma_level_window`).
///
/// Masks are read at the rendered pixel itself. Light flare's map reads the
/// whole photo, from samples gathered before the windows
/// (`create_flare_samples_texture`).
fn render_window_margin(adjustments: &AllAdjustments, width: u32, height: u32) -> u32 {
    let global = &adjustments.global;
    let short_side = width.min(height) as f32;
    // As in `run_in_window` and the shader's `scale`.
    let blur_scale = short_side / 1080.0;
    let shader_scale = (short_side / 1080.0).max(0.1);
    let large_radius = (40.0 * blur_scale).ceil().max(1.0) as u32;
    // Clarity version 4's block field (version 5: its level fields' blocks)
    // reads up to two blocks further (`clarity_base`: block averages and
    // bilinear interpolation).
    // Version 5's level fields blur over `reach` times the large radius.
    let (large_radius, field) = if level_fields(adjustments) {
        let radius = large_radius * clarity_base::CLARITY_LEVEL_SHAPE.reach;
        (radius, 2 * clarity_base::level_block_step(radius))
    } else if clarity_v4(adjustments) {
        (large_radius, 2 * clarity_base::block_step(large_radius))
    } else {
        (large_radius, 0)
    };
    let blur = TILE_OVERLAP + large_radius + field;
    // Tone version 27's raised Shadows reads level fields of its own blur
    // (`clarity_base::shadows_level_radius`, wider than the large blur) with
    // their blocks, and the pixel's own level two pixels around it.
    let shadows = if raises_shadows(adjustments) {
        let radius = clarity_base::shadows_level_radius(blur_scale);
        TILE_OVERLAP + radius + 2 * clarity_base::level_block_step(radius) + 2
    } else {
        0
    };
    let blur = blur.max(shadows);
    // Structure version 4 reads its level fields (radius + 2 blocks) and a
    // 7 × 7 fine kernel (3 px).
    let texture = if structure_v4(adjustments) {
        let ds = if global.detail_scale > 0.0 {
            global.detail_scale
        } else {
            1.0
        };
        let radius = clarity_base::texture_level_radius(ds);
        TILE_OVERLAP + radius + 2 * clarity_base::texture_block_step(radius) + 3
    } else {
        0
    };
    let blur = blur.max(texture);
    // Lowered Clarity reads its fields (`clarity_lower::reach_px`).
    let clarity_lower = if clarity_lower(adjustments) {
        TILE_OVERLAP + clarity_lower::reach_px(width.max(height))
    } else {
        0
    };
    let blur = blur.max(clarity_lower);
    // Full-resolution renders have detail scale 0 (1), previews less.
    let detail = global.detail_scale.max(1.0);
    let highlights = (40.0 * shader_scale).round() as u32;
    let defringe = (18.0 * detail).ceil() as u32 + 1;
    let moire = (2.0 * 8.0 * detail).ceil() as u32 + 1;
    let aberration = global
        .chromatic_aberration_red_cyan
        .abs()
        .max(global.chromatic_aberration_blue_yellow.abs());
    let half_diagonal = (width as f32 / 2.0).hypot(height as f32 / 2.0);
    let aberration = (aberration * half_diagonal)
        .ceil()
        .min(u32::MAX as f32 / 4.0) as u32
        + 1;
    let kernels = 6;
    // Two more pixels for rounding.
    blur.max(highlights)
        .max(defringe)
        .max(moire)
        .max(aberration)
        .max(kernels)
        .saturating_add(2)
}

/// How far the dither's coordinates in a tile of `tile_size` (read from
/// `read` on, its input from `input_start`) lie from those the same pixels
/// have in [`TILE_SIZE`] tiles, along one axis (`bound`: the render's first
/// pixel). shader.wgsl keys its 8-bit dither on the tile's coordinates, so
/// renders in smaller tiles ([`EXPORT_TILE_SIZE`]) add this to dither as
/// in [`TILE_SIZE`] tiles, byte for byte; so does a part of a region
/// (`bound`: the region's first pixel).
fn dither_shift(whole_tile_inputs: bool, read: u32, input_start: u32, bound: u32) -> u32 {
    // The read start of the TILE_SIZE tile that holds this tile (a divisor
    // of TILE_SIZE, so the whole tile lies in it).
    let tile = read.max(bound) / TILE_SIZE * TILE_SIZE;
    let large_read = if whole_tile_inputs {
        tile
    } else {
        tile.max(bound)
    };
    input_start - large_read.saturating_sub(TILE_OVERLAP)
}

/// Splits `bounds` of a `width` x `height` photo into regions to render, each
/// with the window of the photo it reads: the region and `margin` around it,
/// at most `max_dim` pixels per side. Regions follow the render tiles
/// (multiples of [`TILE_SIZE`] from the photo's origin), so every tile keeps
/// the geometry of a render from the whole photo. `None` when a tile and its
/// margins do not fit `max_dim`.
fn plan_render_windows(
    width: u32,
    height: u32,
    bounds: Roi,
    max_dim: u32,
    margin: u32,
) -> Option<Vec<(Roi, Roi)>> {
    let step = max_dim.checked_sub(margin.checked_mul(2)?)? / TILE_SIZE * TILE_SIZE;
    if step == 0 {
        return None;
    }
    let mut plan = Vec::new();
    for y in (0..height).step_by(step as usize) {
        for x in (0..width).step_by(step as usize) {
            let cell = Roi {
                x,
                y,
                width: step.min(width - x),
                height: step.min(height - y),
            };
            let Some(region) = intersect_roi(cell, bounds) else {
                continue;
            };
            let left = region.x.saturating_sub(margin);
            let top = region.y.saturating_sub(margin);
            let right = (region.x + region.width).saturating_add(margin).min(width);
            let bottom = (region.y + region.height)
                .saturating_add(margin)
                .min(height);
            plan.push((
                region,
                Roi {
                    x: left,
                    y: top,
                    width: right - left,
                    height: bottom - top,
                },
            ));
        }
    }
    Some(plan)
}

/// Renders a photo larger than the GPU's texture limit for CPU readback,
/// region by region from windows of it (see [`plan_render_windows`]). The
/// pixels equal those of a render from the whole photo (compared byte for
/// byte by `renders_over_the_texture_limit_match_whole_renders`).
fn render_in_windows(
    context: &GpuContext,
    processor_slot: &GpuProcessorSlot,
    image: &DynamicImage,
    request: RenderRequest,
    caller_id: &str,
    output_precision: RenderOutputPrecision,
    readback_shader: ReadbackShader,
) -> Result<DynamicImage, String> {
    let start_time = Instant::now();
    let (width, height) = image.dimensions();
    let max_dim = context.limits.max_texture_dimension_2d;
    let bounds = request.roi.unwrap_or(Roi {
        x: 0,
        y: 0,
        width,
        height,
    });
    if bounds.width == 0
        || bounds.height == 0
        || bounds
            .x
            .checked_add(bounds.width)
            .is_none_or(|right| right > width)
        || bounds
            .y
            .checked_add(bounds.height)
            .is_none_or(|bottom| bottom > height)
    {
        return Err("Render region lies outside the image.".to_string());
    }
    let masks = &request.mask_bitmaps[..request.mask_bitmaps.len().min(MAX_MASKS)];
    if let Some(mask) = masks
        .iter()
        .find(|mask| mask.dimensions() != (width, height))
    {
        return Err(format!(
            "Mask dimensions ({}x{}) do not match render dimensions ({width}x{height}).",
            mask.width(),
            mask.height()
        ));
    }
    let margin = render_window_margin(&request.adjustments.uniforms, width, height);
    let plan = plan_render_windows(width, height, bounds, max_dim, margin)
        .ok_or_else(|| texture_limit_error(width, height, max_dim))?;

    let processor_lock = lock_processor(
        context,
        processor_slot,
        max_dim,
        max_dim,
        foreground_turn(caller_id, false),
    )?;
    let processor = &processor_lock.as_ref().unwrap().processor;
    // The multi-scale colour noise reduction measures and rebuilds the whole
    // photo; each window gets its part of level 1 (rebuilt on the CPU, as a
    // whole render's export does).
    let mut request = request;
    // So do tone version 29's Whites/Blacks anchors and tone version 30's
    // guard step.
    if crate::tone_proxy::needs_proxy(&request.adjustments.uniforms) {
        let measures = processor.measure_tone_proxy_on_cpu_image(
            image,
            &request.adjustments,
            readback_shader == ReadbackShader::Export,
        )?;
        request.adjustments.uniforms.set_tone_proxy(measures);
    }
    let is_raw = request.adjustments.global.is_raw_image != 0;
    let versioned = color_noise_tuning(&request.adjustments.uniforms.global);
    let tuning = versioned.1;
    let luma_profile = luma_profile_wanted(&request.adjustments.uniforms.global);
    let settings = color_noise_settings(&mut request.adjustments.uniforms.global);
    let given = request
        .adjustments
        .color_noise_measurement
        .as_deref()
        .copied();
    let pyramid = (settings.is_some() || luma_profile)
        .then(|| ChromaPyramid::build_for(image, is_raw, &tuning))
        .flatten()
        .map(|pyramid| match given {
            Some(given) => pyramid.with_measurement(&given),
            None => pyramid,
        });
    if luma_profile && let Some(pyramid) = &pyramid {
        set_luma_profile(&mut request.adjustments.uniforms.global, pyramid);
    }
    let chroma = settings.zip(pyramid).and_then(|(settings, pyramid)| {
        let pipelines = processor.chroma_pipelines.as_ref()?;
        let (thresholds, base_sigma, _) = color_noise_thresholds(
            &mut request.adjustments.uniforms.global,
            settings,
            &pyramid.noise,
            &versioned,
        );
        let rebuilt = pyramid.reconstruct(&thresholds, base_sigma, &tuning);
        let level1 = &pyramid.levels[0];
        request.adjustments.uniforms.global.color_noise_window =
            [0, 0, level1.width as u32, level1.height as u32];
        Some((pyramid, rebuilt, pipelines))
    });
    if chroma.is_none() {
        request.adjustments.uniforms.global.color_noise[0] = 0.0;
    }
    // Light flare's map is built from samples of the whole photo.
    let flare_samples = (request.adjustments.global.flare_amount > 0.0)
        .then(|| {
            let texels = gather_flare_samples(
                image,
                (width, height),
                Roi {
                    x: 0,
                    y: 0,
                    width,
                    height,
                },
                (0, 0),
            );
            create_flare_samples_texture(&context.device, &context.queue, &texels)
        })
        .map(|texture| texture.create_view(&Default::default()));
    let output_len = bounds.width as usize * bounds.height as usize * 4;
    let mut output = match output_precision {
        RenderOutputPrecision::EightBit => RenderedPixels::U8(vec![0; output_len]),
        RenderOutputPrecision::SixteenBit => RenderedPixels::U16(vec![0; output_len]),
    };
    for (region, window) in &plan {
        let texture = create_window_texture(
            &context.device,
            &context.queue,
            image,
            *window,
            INPUT_UPLOAD_BAND_ROWS,
        )?;
        let window_masks: Vec<Arc<MaskBitmap>> = masks
            .iter()
            .map(|mask| Arc::new(mask.crop(window.x, window.y, window.width, window.height)))
            .collect();
        let input_view = texture.create_view(&Default::default());
        let mut adjustments = request.adjustments.clone();
        let window_chroma = chroma.as_ref().map(|(pyramid, rebuilt, pipelines)| {
            let level1 = &pyramid.levels[0];
            let level_window = chroma_level_window(*window, level1.width, level1.height);
            let global = &mut adjustments.uniforms.global;
            global.color_noise_window[0] = level_window[0];
            global.color_noise_window[1] = level_window[1];
            ChromaGpu::new(
                context,
                pipelines,
                &input_view,
                *window,
                width,
                height,
                is_raw,
                pyramid,
                Some(rebuilt),
                level_window,
            )
        });
        let (pixels, region_width, region_height, x, y) = processor.run_in_window(
            &input_view,
            width,
            height,
            *window,
            RenderRequest {
                adjustments,
                mask_bitmaps: &window_masks,
                lut: request.lut.clone(),
                roi: Some(*region),
            },
            false,
            output_precision,
            readback_shader,
            window_chroma
                .as_ref()
                .map(|chroma| (&chroma.packed_view, &chroma.energy_view)),
            flare_samples.as_ref(),
            None,
        )?;
        place_region(
            &mut output,
            bounds.width,
            Roi {
                x: x - bounds.x,
                y: y - bounds.y,
                width: region_width,
                height: region_height,
            },
            &pixels,
        );
    }
    log::info!(
        "[{}] {}x{} processed (ROI: {}x{}) on GPU in {} windows of at most {} px in {:?}",
        caller_id,
        width,
        height,
        bounds.width,
        bounds.height,
        plan.len(),
        max_dim,
        start_time.elapsed()
    );
    rendered_image(output, bounds.width, bounds.height)
}

/// Copies a rendered region (RGBA rows) into the output at `placement`.
fn place_region(
    output: &mut RenderedPixels,
    output_width: u32,
    placement: Roi,
    region: &RenderedPixels,
) {
    fn copy<T: Copy>(output: &mut [T], output_width: u32, placement: Roi, region: &[T]) {
        let row_len = placement.width as usize * 4;
        for (row, source) in region.chunks_exact(row_len).enumerate() {
            let start =
                ((placement.y as usize + row) * output_width as usize + placement.x as usize) * 4;
            output[start..start + row_len].copy_from_slice(source);
        }
    }
    match (output, region) {
        (RenderedPixels::U8(output), RenderedPixels::U8(region)) => {
            copy(output, output_width, placement, region)
        }
        (RenderedPixels::U16(output), RenderedPixels::U16(region)) => {
            copy(output, output_width, placement, region)
        }
        _ => unreachable!("regions share the render's precision"),
    }
}

/// Whether the Develop view renders, or rendered within `window`: the user
/// is editing (`foreground_render`).
pub fn foreground_rendered_within(window: std::time::Duration) -> bool {
    processor_turns::TURNS.foreground_within(window)
}

/// Announces a Develop frame whose new base is about to be warped on the GPU,
/// ahead of its render's turn: the next step of a thumbnail waits until this
/// drops, a limited time.
pub fn prepare_foreground_frame() -> processor_turns::Preparation<'static> {
    processor_turns::TURNS.prepare()
}

/// Renders the user watches as they happen: the Develop view's frames, its
/// JPEG fallback (e.g. on Linux), tone targets' and the Levels pickers'
/// samples of them and the scopes beside a zoomed drag's frames
/// ([`render_scope_analytics`]; a background render would wait until the
/// drag stops). They keep their source (and its colour noise pyramid) in
/// the Develop view's image cache.
fn foreground_render(caller_id: &str, output_to_display: bool) -> bool {
    output_to_display
        || matches!(
            caller_id,
            "apply_adjustments"
                | "sample_curve_input"
                | "sample_levels_input"
                | SCOPE_ANALYTICS_CALLER
        )
}

/// The multi view's cells following Edit all selected live: rendered by the
/// Develop view's preview worker between the primary's frames.
pub const MULTI_VIEW_LIVE_CALLER: &str = "multi_view_live";

/// The Crop panel's uncropped photo in a webview (the app's
/// `generate_uncropped_preview`): the picture the user watches while a
/// geometry slider moves. Every step makes a new preview base, announced
/// ([`prepare_foreground_frame`]) within the pause after the frame before,
/// so as a background render it waited until the drag was over.
pub const UNCROPPED_PREVIEW_CALLER: &str = "generate_uncropped_preview";

/// The colour target's measurements at the pick (the app's
/// `develop_target_block`): the result of the edit the user just made, read
/// back for its correction and readout. As background renders the first of
/// them waited out the pause after the edit's frame (~250 ms of a target's
/// ~280 ms, notes: parity-gaps/G11 TGT5).
pub const COLOR_TARGET_CALLER: &str = "color_target";

/// The second window's zoomed region, or its fit frame where the main
/// window's is too small, after a settled edit: the photograph the user
/// watches on the other display. As a background render it waited
/// out the pause after the main window's frame (~100 ms of its ~240 ms on
/// Metal) and uploaded its source and built its colour noise pyramid again
/// for every edit (~60–100 ms more; notes: benchmark-results/swc5-2026-11-24).
/// It takes a foreground turn and keeps its source in the image cache its
/// caller passes (the second window's own, never the Develop view's: it
/// would evict the primary's).
pub const SECOND_WINDOW_CALLER: &str = "second_window";

/// Linux's browser cells (`render_browser_view`) while Edit all selected
/// shows an edit not written yet: the multi view's other photographs the
/// user watches change with the primary. As background renders they waited
/// out the pause after the primary's frame (~250 ms on the RTX 3080) before
/// they started, and uploaded their source and built its pyramids again for
/// every edit (notes: benchmark-results/eda1-2026-11-29). They take a
/// foreground turn and keep their source in the image cache their caller
/// passes (each cell's own, never the Develop view's), as the second window.
pub const BROWSER_CELL_LIVE_CALLER: &str = "multi_view_browser_live";

/// Callers that keep their source from render to render in the image cache
/// they pass, without being the Develop view's renders.
fn keeps_own_source(caller_id: &str) -> bool {
    caller_id == SECOND_WINDOW_CALLER || caller_id == BROWSER_CELL_LIVE_CALLER
}

/// Renders that take a foreground turn at the processor
/// ([`processor_turns`]): the foreground renders, the multi view's live
/// cells, which as background renders waited out the pause after the
/// primary's frame (~250 ms) before the first cell changed (they share the
/// primary's worker, so they cannot hold up its frames), and the colour
/// target's measurements (a small block each, ~10–30 ms), and the second
/// window's settled region ([`SECOND_WINDOW_CALLER`]). Their sources stay
/// out of the Develop view's image cache (each would evict the primary's).
fn foreground_turn(caller_id: &str, output_to_display: bool) -> bool {
    foreground_render(caller_id, output_to_display)
        || caller_id == MULTI_VIEW_LIVE_CALLER
        || caller_id == COLOR_TARGET_CALLER
        || caller_id == UNCROPPED_PREVIEW_CALLER
        || caller_id == SECOND_WINDOW_CALLER
        || caller_id == BROWSER_CELL_LIVE_CALLER
}

/// Whether the photographer waits for a render of `caller_id`
/// (`compile_waits`): every one but the tiles that fill in beside the
/// picture, so a caller added later is not silent while it stands still.
fn asked_render(caller_id: &str) -> bool {
    !matches!(caller_id, THUMBNAIL_CALLER | PROFILE_THUMBNAIL_CALLER)
}

#[cfg(test)]
mod foreground_turn_tests {
    use super::*;

    #[test]
    fn live_cells_take_a_foreground_turn_but_not_the_develop_cache() {
        assert!(foreground_turn(MULTI_VIEW_LIVE_CALLER, false));
        assert!(!foreground_render(MULTI_VIEW_LIVE_CALLER, false));
        // The cell worker's renders stay background renders.
        assert!(!foreground_turn("multi_view", false));
        // The colour target's measurements: a foreground turn, not the cache.
        assert!(foreground_turn(COLOR_TARGET_CALLER, false));
        assert!(!foreground_render(COLOR_TARGET_CALLER, false));
        // The Crop panel's photo in a webview: a turn during a drag, too.
        assert!(foreground_turn(UNCROPPED_PREVIEW_CALLER, false));
        assert!(!foreground_render(UNCROPPED_PREVIEW_CALLER, false));
        assert!(foreground_turn("apply_adjustments", false));
        // Linux's browser cells following Edit all live: a turn and their
        // own kept source, not the Develop view's cache.
        assert!(foreground_turn(BROWSER_CELL_LIVE_CALLER, false));
        assert!(!foreground_render(BROWSER_CELL_LIVE_CALLER, false));
        assert!(keeps_own_source(BROWSER_CELL_LIVE_CALLER));
        assert!(keeps_own_source(SECOND_WINDOW_CALLER));
        assert!(!keeps_own_source("multi_view"));
    }

    #[test]
    fn the_levels_pickers_sample_from_the_develop_views_source() {
        // Their two renders reuse the shown preview's upload and colour
        // noise pyramid instead of building their own (~24 ms each on
        // Metal, notes: parity-gaps/G08-levels.md LVP1).
        assert!(foreground_render("sample_levels_input", false));
        assert!(foreground_turn("sample_levels_input", false));
        assert!(!foreground_render("levels_input_histogram", false));
    }
}

/// A developed frame the main window's display just bound, for a second
/// display that shows the same photograph (the second window). Its
/// texture holds the photograph's whole frame in the display's encoding
/// at `width` × `height` from the top left; frames of a part (a zoomed
/// drag's region) are not offered.
pub struct LiveFrame<'a> {
    pub path: Option<&'a str>,
    pub texture: &'a wgpu::Texture,
    pub width: u32,
    pub height: u32,
    /// The uncropped crop-editing frame.
    pub uncropped: bool,
    /// A tool's view of the photograph (clipping warnings, the sharpening
    /// mask), not the photograph itself.
    pub tool_view: bool,
}

type LiveFrameListener = Box<dyn Fn(&GpuContext, &LiveFrame) + Send + Sync>;
static LIVE_FRAME: std::sync::OnceLock<LiveFrameListener> = std::sync::OnceLock::new();

/// Set what is told of every frame bound on the main display (once per
/// process). It runs on the render thread after the frame was presented,
/// with no display lock held; it must return quickly.
pub fn on_live_frame(callback: impl Fn(&GpuContext, &LiveFrame) + Send + Sync + 'static) {
    let _ = LIVE_FRAME.set(Box::new(callback));
}

/// Called once a sharpening-view variant is compiled: frames asked for
/// before it showed the photo, so the caller renders the view again.
static SHARPEN_VIEW_READY: std::sync::OnceLock<Box<dyn Fn() + Send + Sync>> =
    std::sync::OnceLock::new();

/// Set what runs when a sharpening-view variant becomes ready (once per process).
pub fn on_sharpen_view_ready(callback: impl Fn() + Send + Sync + 'static) {
    let _ = SHARPEN_VIEW_READY.set(Box::new(callback));
}

/// A processor for `slot`: one for exports only on a background-only slot.
pub fn create_processor(
    slot: &GpuProcessorSlot,
    context: &GpuContext,
    max_width: u32,
    max_height: u32,
) -> Result<GpuProcessor, String> {
    // The app also makes one outside the turns (its prewarms), with the slot
    // locked: a frame or an export waits for that too.
    let _holds = compile_waits::Holds::new(compile_waits::Held::processor(slot.background_only()));
    if slot.background_only() {
        GpuProcessor::for_exports(context.clone(), max_width, max_height)
    } else {
        GpuProcessor::new(context.clone(), max_width, max_height)
    }
}

/// The caller's processor, created (or replaced by a larger one) for a
/// `width` x `height` input texture, taken in turn
/// ([`processor_turns`]: foreground renders first).
fn lock_processor<'a>(
    context: &GpuContext,
    processor_slot: &'a GpuProcessorSlot,
    width: u32,
    height: u32,
    foreground: bool,
) -> Result<processor_turns::TurnGuard<'a, Option<GpuProcessorState>>, String> {
    let max_dim = context.limits.max_texture_dimension_2d;
    #[cfg(feature = "performance-profiling")]
    let wait_stage = crate::performance::PerformanceStage::new("gpu_processor_wait");
    let turn = {
        let _waits = compile_waits::TurnWait::new(processor_slot.background_only());
        processor_turns::TURNS.lock(processor_slot, foreground)
    };
    let mut processor_lock = match turn {
        Ok(guard) => guard,
        Err(poisoned) => {
            log::warn!("GPU processor lock was poisoned. Resetting to self-heal.");
            let mut guard = poisoned.into_inner();
            *guard = None;
            guard
        }
    };
    #[cfg(feature = "performance-profiling")]
    drop(wait_stage);
    if processor_slot.take_discarded() {
        log::warn!("Rebuilding the GPU processor after a render ran out of graphics memory");
        processor_lock.take();
    }
    let mut needs_new_processor = false;
    // Processing pipelines and scratch tiles do not depend on source size.
    // The constructor clamps scratch allocation to a 2304-pixel tile, while
    // presentation targets are allocated separately at their current size.
    // Avoid discarding compiled pipelines whenever a larger photo is selected.
    let new_width = max_dim;
    let new_height = max_dim;

    if let Some(p) = processor_lock.as_ref() {
        // A processor made on a device the driver took away and the app
        // replaced (DVL2 recovery) is never used with the new one.
        if p.width < width || p.height < height || !p.processor.uses(context) {
            needs_new_processor = true;
        }
    } else {
        needs_new_processor = true;
    }

    if needs_new_processor {
        log::info!(
            "Creating new GPU Processor for dimensions up to {}x{}",
            new_width,
            new_height
        );

        let old_processor = processor_lock.take();
        drop(old_processor);

        let wait = wgpu::PollType::Wait {
            submission_index: None,
            timeout: Some(std::time::Duration::from_millis(500)),
        };
        let _ = poll(&context.device, wait);

        #[cfg(feature = "performance-profiling")]
        let processor_init_stage = crate::performance::PerformanceStage::new("gpu_processor_init");
        let new_processor = create_processor(processor_slot, context, new_width, new_height)?;
        #[cfg(feature = "performance-profiling")]
        drop(processor_init_stage);

        *processor_lock = Some(GpuProcessorState {
            processor: new_processor,
            width: new_width,
            height: new_height,
        });
    }
    let pauses = processor_lock.pauses_for_foreground();
    if let Some(state) = processor_lock.as_mut() {
        state.processor.pauses_for_foreground = pauses;
    }

    Ok(processor_lock)
}

/// A region of a photograph renders as the same pixels of the whole
/// photograph's render with the multi-scale colour noise reduction when its
/// origin lies on this grid of the whole render's pixels (the pyramid's
/// coarsest level samples every 32nd pixel), it is given the whole
/// photograph's measurement ([`measure_color_noise`]) and its source reaches
/// [`REGION_NOISE_MARGIN`] px beyond what it shows (notes:
/// benchmark-results/nrr1-2026-11-20/REPORT.md).
pub const REGION_NOISE_GRID: u32 = 1 << color_noise::LEVELS;

/// Source pixels a region needs beyond what it shows for the multi-scale
/// colour noise reduction to reach the whole render's values (≤ 1 code from
/// 128 px at every amount; NRR1), with a margin.
pub const REGION_NOISE_MARGIN: u32 = 160;

/// Whether a render with `global` takes a noise measurement of its source:
/// the multi-scale colour noise reduction, or the luminance noise
/// reduction's noise profile.
pub fn measures_noise(global: &crate::image_processing::GlobalAdjustments) -> bool {
    let mut copy = *global;
    color_noise_settings(&mut copy).is_some() || luma_profile_wanted(global)
}

/// The tone proxy measures of `adjustments` (tone version 29's
/// Whites/Blacks anchors `(H, T)`, tone version 30's guard step) on
/// `images`, the whole photo already downsampled
/// ([`crate::tone_proxy::ProxyImages`]; renders of regions of a photo take
/// them from the whole photo, `AllAdjustments::set_tone_proxy`).
pub fn measure_tone_proxy_for_image(
    context: &GpuContext,
    processor_slot: &GpuProcessorSlot,
    images: &crate::tone_proxy::ProxyImages,
    adjustments: &crate::image_processing::PreparedAdjustments,
    caller_id: &str,
) -> Result<crate::image_processing::ToneProxyMeasures, String> {
    compile_waits::asked_for(asked_render(caller_id), || {
        measure_tone_proxy(
            context,
            processor_slot,
            images,
            adjustments,
            caller_id,
            &|| true,
        )
    })
}

/// A downsampled proxy uploaded as every render input is (f16, rounded
/// to nearest on the CPU), so the CPU and GPU downsamples reach the
/// proxy render with the same values.
fn upload_tone_proxy(
    context: &GpuContext,
    proxy_image: &DynamicImage,
) -> Result<crate::tone_proxy::ToneProxyInput, String> {
    let (width, height) = proxy_image.dimensions();
    let texture = create_input_texture(
        &context.device,
        &context.queue,
        proxy_image,
        INPUT_UPLOAD_BAND_ROWS,
    )?;
    let view = texture.create_view(&Default::default());
    Ok(crate::tone_proxy::ToneProxyInput {
        _texture: texture,
        view,
        width,
        height,
    })
}

/// [`FRAME_SUPERSEDED`] once a measurement's `wanted` is false.
fn still_wanted(wanted: &dyn Fn() -> bool) -> Result<(), String> {
    if wanted() {
        Ok(())
    } else {
        Err(FRAME_SUPERSEDED.to_string())
    }
}

/// [`measure_tone_proxy_for_image`] in the background: ends with
/// [`FRAME_SUPERSEDED`] once `wanted` is false, asked before it compiles or
/// takes the processor, once it holds it, between its probe renders and
/// before the guard search. The photo is shown meanwhile or not open at
/// all, so nobody waits for its compiles (`compile_waits`).
pub fn measure_tone_proxy_while(
    context: &GpuContext,
    processor_slot: &GpuProcessorSlot,
    images: &crate::tone_proxy::ProxyImages,
    adjustments: &crate::image_processing::PreparedAdjustments,
    caller_id: &str,
    wanted: &dyn Fn() -> bool,
) -> Result<crate::image_processing::ToneProxyMeasures, String> {
    compile_waits::asked_for(false, || {
        measure_tone_proxy(
            context,
            processor_slot,
            images,
            adjustments,
            caller_id,
            wanted,
        )
    })
}

fn measure_tone_proxy(
    context: &GpuContext,
    processor_slot: &GpuProcessorSlot,
    images: &crate::tone_proxy::ProxyImages,
    adjustments: &crate::image_processing::PreparedAdjustments,
    caller_id: &str,
    wanted: &dyn Fn() -> bool,
) -> Result<crate::image_processing::ToneProxyMeasures, String> {
    still_wanted(wanted)?;
    let (pw, ph) = images.guard.as_ref().unwrap_or(&images.tone).dimensions();
    let (tw, th) = images.tone.dimensions();
    if crate::tone_proxy::dims(tw, th) != (tw, th) {
        return Err("The Whites/Blacks anchors need a downsampled proxy.".to_string());
    }
    let compiled = compile_probe_variants_apart(context, processor_slot, adjustments, caller_id)?;
    wait_for_probe_variant(
        context,
        processor_slot,
        adjustments,
        caller_id,
        false,
        wanted,
    )?;
    // Not with compiled variants in hand: the processor keeps them first.
    if compiled.is_empty() {
        still_wanted(wanted)?;
    }
    let measure = || {
        // Before the processor is taken: frames need not wait for uploads.
        let u = &adjustments.uniforms;
        let tone = u
            .needs_whites_blacks_anchors()
            .then(|| upload_tone_proxy(context, &images.tone))
            .transpose()?;
        let guard = match (u.needs_highlights_shadows_guard(), &images.guard) {
            (true, Some(image)) => Some(upload_tone_proxy(context, image)?),
            (true, None) => {
                return Err("The Highlights/Shadows guard needs its proxy.".to_string());
            }
            (false, _) => None,
        };
        let processor_lock = lock_processor(
            context,
            processor_slot,
            pw,
            ph,
            foreground_turn(caller_id, false),
        )?;
        let processor = &processor_lock.as_ref().unwrap().processor;
        for (variant, pipeline) in compiled {
            processor.keep_probe_variant(&variant, pipeline);
        }
        still_wanted(wanted)?;
        processor.probe_tone_proxy_on_views(
            adjustments,
            tone.as_ref().map(|i| (&i.view, i.width, i.height)),
            guard.as_ref().map(|i| (&i.view, i.width, i.height)),
            // The app measures here for previews only; exports measure in
            // their own render.
            false,
            wanted,
        )
    };
    // The guard search runs on the CPU after the processor is free again:
    // frames waiting for it need not wait for the search too.
    let probes =
        processor_slot.scoped(|| gpu_scoped(&context.device, measure).and_then(|probes| probes))?;
    still_wanted(wanted)?;
    Ok(probes.measures())
}

/// The specialized export variants of `adjustments`' tone proxy probe
/// renders that the processor of `processor_slot` lacks
/// (`GpuProcessor::missing_probe_variants`), compiled without holding it:
/// frames waiting for the processor need not wait for these compiles. The
/// caller keeps them in the processor (`GpuProcessor::keep_probe_variant`)
/// once it holds it; a variant that failed to compile here compiles in the
/// render, as before.
fn compile_probe_variants_apart(
    context: &GpuContext,
    processor_slot: &GpuProcessorSlot,
    adjustments: &crate::image_processing::PreparedAdjustments,
    caller_id: &str,
) -> Result<Vec<(ProbeVariantCompile, wgpu::ComputePipeline)>, String> {
    if !crate::tone_proxy::needs_proxy(&adjustments.uniforms) {
        return Ok(Vec::new());
    }
    let missing = processor_slot.scoped(|| {
        gpu_scoped(&context.device, || {
            Ok(lock_processor(
                context,
                processor_slot,
                1,
                1,
                foreground_turn(caller_id, false),
            )?
            .as_ref()
            .unwrap()
            .processor
            .missing_probe_variants(adjustments))
        })
        .and_then(|missing| missing)
    })?;
    Ok(missing
        .into_iter()
        .filter_map(|variant| {
            let pipeline = gpu_scoped(&context.device, || variant.compile().ok())
                .inspect_err(|e| log::warn!("Tone proxy probe variant compile failed: {e}"))
                .ok()
                .flatten()?;
            Some((variant, pipeline))
        })
        .collect())
}

/// Under a compile limit: waits until the slot's processor has the display
/// variant the probes of `adjustments` render with (`probe_variant`), while
/// `wanted` and, inside `supersedable`, until a newer frame is asked for;
/// without holding the processor: another photo's frames render meanwhile,
/// however long the compile takes.
fn wait_for_probe_variant(
    context: &GpuContext,
    processor_slot: &GpuProcessorSlot,
    adjustments: &crate::image_processing::PreparedAdjustments,
    caller_id: &str,
    for_export: bool,
    wanted: &dyn Fn() -> bool,
) -> Result<(), String> {
    if !compile_limited() || !adjustments.uniforms.needs_tone_proxy() {
        return Ok(());
    }
    // It counts as a pending compile, and as a wait of whoever asked for
    // the measures (`compile_waits`).
    let mut pending = None;
    loop {
        let ready = processor_slot.scoped(|| {
            gpu_scoped(&context.device, || {
                lock_processor(
                    context,
                    processor_slot,
                    1,
                    1,
                    foreground_turn(caller_id, false),
                )?
                .as_ref()
                .unwrap()
                .processor
                .ask_probe_variant(adjustments, for_export)
            })
            .and_then(|ready| ready)
        })?;
        if ready {
            return Ok(());
        }
        pending.get_or_insert_with(|| (PendingCompile::new(), compile_waits::CompileWait::new()));
        still_wanted(wanted)?;
        // A frame that measures itself gives way to a newer request as it
        // does while it waits for its own variant (`preview_pipeline`).
        if frame_supersession::superseded() {
            return Err(FRAME_SUPERSEDED.to_string());
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// Whether [`measure_tone_proxy_while`] measures `adjustments` without a
/// shader compile that takes long: always but under a compile limit, where
/// the compile can take a minute and gigabytes (AMD on Windows with
/// Vulkan). A measurement nobody waits for yet asks first.
pub fn tone_measures_need_no_compile(
    processor_slot: &GpuProcessorSlot,
    adjustments: &crate::image_processing::PreparedAdjustments,
) -> bool {
    !compile_limited()
        || !adjustments.uniforms.needs_tone_proxy()
        || processor_turns::TURNS
            .lock(processor_slot, false)
            .is_ok_and(|slot| {
                slot.as_ref()
                    .is_some_and(|state| state.processor.probes_compiled(adjustments))
            })
}

/// [`compile_probe_variants_apart`], kept in the slot's processor at once:
/// for a render that measures the tone proxy itself (`render_window`), so
/// it does not compile them while it holds the processor (a thumbnail after
/// each edit, SLOW1).
fn prepare_probe_variants(
    context: &GpuContext,
    processor_slot: &GpuProcessorSlot,
    adjustments: &crate::image_processing::PreparedAdjustments,
    caller_id: &str,
) -> Result<(), String> {
    let compiled = compile_probe_variants_apart(context, processor_slot, adjustments, caller_id)?;
    if compiled.is_empty() {
        return Ok(());
    }
    processor_slot.scoped(|| {
        gpu_scoped(&context.device, || {
            let processor_lock = lock_processor(
                context,
                processor_slot,
                1,
                1,
                foreground_turn(caller_id, false),
            )?;
            let processor = &processor_lock.as_ref().unwrap().processor;
            for (variant, pipeline) in compiled {
                processor.keep_probe_variant(&variant, pipeline);
            }
            Ok(())
        })
        .and_then(|kept| kept)
    })
}

/// The display variant a tone proxy probe renders with
/// (`GpuProcessor::probe_variant`).
struct ProbeVariant {
    pipeline: wgpu::ComputePipeline,
    /// The features its terms pass compiles with (`effect_passes`): the
    /// picture's.
    features: usize,
}

/// A specialized 16-bit export variant a tone proxy probe render needs
/// (`GpuProcessor::missing_probe_variants`), compiled without the processor
/// and then kept in its table as its own compile would have been
/// (`GpuProcessor::keep_probe_variant`). Before a new app version's shaders
/// are in the driver's cache, one compile took about 5 s on an M4 Pro
/// while display frames waited for the processor (notes:
/// benchmark-results/slow1-2026-12-21).
struct ProbeVariantCompile {
    device: Arc<wgpu::Device>,
    shader: wgpu::ShaderModule,
    layout: wgpu::PipelineLayout,
    features: usize,
}

impl ProbeVariantCompile {
    /// The pipeline `GpuProcessor::export_pipeline_with` compiles for this
    /// variant (16-bit output, not folded).
    fn compile(&self) -> Result<wgpu::ComputePipeline, String> {
        create_preview_pipeline(
            &self.device,
            &self.shader,
            None,
            &self.layout,
            self.features,
            true,
            false,
            false,
            false,
        )
    }
}

/// One pass of the guard probe as read back.
struct GuardPass {
    pixels: Vec<u16>,
    width: u32,
    height: u32,
}

/// The probe renders the tone proxy measures of `adjustments` need, in
/// their order: `anchors`, then `guard` with those anchors for its two
/// passes.
fn probe_tone_proxy(
    adjustments: &crate::image_processing::PreparedAdjustments,
    anchors: &mut dyn FnMut() -> Result<(f64, f64), String>,
    guard: &mut dyn FnMut(
        &crate::image_processing::PreparedAdjustments,
        u32,
    ) -> Result<GuardPass, String>,
) -> Result<ToneProxyProbes, String> {
    let u = &adjustments.uniforms;
    let mut measures = crate::image_processing::ToneProxyMeasures::default();
    if u.needs_whites_blacks_anchors() {
        measures.anchors = Some(anchors()?);
    }
    if !u.needs_highlights_shadows_guard() {
        return Ok(ToneProxyProbes {
            measures,
            guard: None,
        });
    }
    let mut with_anchors = adjustments.clone();
    with_anchors.uniforms.set_tone_proxy(measures);
    let first = match guard(&with_anchors, 0) {
        // Only where the picture's display variant failed to compile
        // (`GpuProcessor::probe_variant`): the correction at its full
        // strength, as a region without the whole photo renders it, rather
        // than no picture. The anchors have no such stand-in: without them
        // Whites and Blacks would do nothing.
        Err(error) if error == rawtonic_runtime::gpu_memory::GPU_EXPORT_TOO_COMPLEX => {
            log::error!(
                "Highlights/Shadows guard probe refused; rendering the correction at full strength"
            );
            measures.guard_step = Some(1.0);
            return Ok(ToneProxyProbes {
                measures,
                guard: None,
            });
        }
        first => first?,
    };
    let second = guard(&with_anchors, 1)?;
    let proxy = crate::tone_proxy::guard_proxy_from_u16(
        &first.pixels,
        &second.pixels,
        first.width,
        first.height,
    )
    .ok_or_else(|| "The Highlights/Shadows guard render has the wrong size.".to_string())?;
    Ok(ToneProxyProbes {
        measures,
        guard: Some(proxy),
    })
}

/// The photo `measure_tone_proxy_in_turns` uploaded, for the render it
/// measured for: the same texels are not uploaded twice, and the fields its
/// last probe made of them (Clarity's levels and the others of `BlurCache`,
/// functions of the input alone) are not made again. A tile no larger than
/// the tone proxies runs every step on this one input and makes its fields
/// once instead of up to four times (notes:
/// benchmark-results/copytile1-2026-12-26). It lives for one render only.
struct MeasuredSource {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    blurs: Mutex<BlurCache>,
}

/// The tone proxy measures a background render of the whole photo `image`
/// would take while it holds the processor (`ensure_tone_proxy_cached`:
/// the same upload, GPU downsample and probe renders, so the same numbers),
/// each probe render in a turn of its own and the guard search with the
/// processor free. A thumbnail held it for about 200 ms after an edit, and
/// the first frame of the photo opened meanwhile waited (notes:
/// benchmark-results/switch2-2026-12-22). `for_export`:
/// `GpuProcessor::probe_variant`; under a compile limit that variant
/// compiles with the processor free too.
fn measure_tone_proxy_in_turns(
    context: &GpuContext,
    processor_slot: &GpuProcessorSlot,
    image: &DynamicImage,
    adjustments: &crate::image_processing::PreparedAdjustments,
    caller_id: &str,
    for_export: bool,
) -> Result<(crate::image_processing::ToneProxyMeasures, MeasuredSource), String> {
    use crate::tone_proxy::{GUARD_LONG_EDGE, LONG_EDGE, ToneProxyInput};
    let (width, height) = image.dimensions();
    let u = &adjustments.uniforms;
    let turn = |work: &mut dyn FnMut(&GpuProcessor) -> Result<(), String>| {
        #[cfg(test)]
        BEFORE_TURN.with_borrow_mut(|before| before.as_mut().map(|before| before()));
        processor_slot.scoped(|| {
            gpu_scoped(&context.device, || {
                let lock = lock_processor(
                    context,
                    processor_slot,
                    width.min(GUARD_LONG_EDGE),
                    height.min(GUARD_LONG_EDGE),
                    foreground_turn(caller_id, false),
                )?;
                work(&lock.as_ref().unwrap().processor)
            })
            .and_then(|done| done)
        })
    };
    let wait = || {
        wait_for_probe_variant(
            context,
            processor_slot,
            adjustments,
            caller_id,
            for_export,
            &|| true,
        )
    };
    // The processor may be another in each turn (a render ran out of graphics
    // memory, the device was lost): its variants are made with it free too.
    type Probe<'a> = dyn FnMut(&GpuProcessor, Option<&ProbeVariant>) -> Result<(), String> + 'a;
    let probe = |work: &mut Probe<'_>| {
        let mut made = false;
        loop {
            let mut ready = false;
            turn(&mut |processor| {
                // Without a compile limit a variant that failed to
                // compile apart compiles in the render, as before.
                ready = (made && !compile_limited())
                    || processor.probes_ready(adjustments, for_export)?;
                if ready {
                    let variant = processor.probe_variant(adjustments, for_export)?;
                    work(processor, variant.as_ref())?;
                }
                Ok(())
            })?;
            if ready {
                return Ok::<(), String>(());
            }
            prepare_probe_variants(context, processor_slot, adjustments, caller_id)?;
            wait()?;
            made = true;
        }
    };
    wait()?;
    let texture = gpu_scoped(&context.device, || {
        create_input_texture(
            &context.device,
            &context.queue,
            image,
            INPUT_UPLOAD_BAND_ROWS,
        )
    })??;
    let source = texture.create_view(&Default::default());
    let blurs = Mutex::new(BlurCache::default());
    let (mut tone, mut guard): (Option<ToneProxyInput>, Option<ToneProxyInput>) = (None, None);
    turn(&mut |processor| {
        if u.needs_whites_blacks_anchors() {
            processor.tone_proxy_view(&mut tone, &source, width, height, LONG_EDGE)?;
        }
        if u.needs_highlights_shadows_guard() {
            processor.tone_proxy_view(&mut guard, &source, width, height, GUARD_LONG_EDGE)?;
        }
        Ok(())
    })?;
    // A photo no larger than a proxy is its own.
    let view = |proxy: &'_ Option<ToneProxyInput>| match proxy {
        Some(input) => (input.view.clone(), input.width, input.height),
        None => (source.clone(), width, height),
    };
    let (tone, guard) = (view(&tone), view(&guard));
    let probes = probe_tone_proxy(
        adjustments,
        &mut || {
            let mut anchors = None;
            probe(&mut |processor, variant| {
                let tone = Some((&tone.0, tone.1, tone.2));
                anchors =
                    Some(processor.probe_anchors(adjustments, tone, variant, Some(&blurs))?);
                Ok(())
            })?;
            anchors.ok_or_else(|| "The Whites/Blacks anchors were not measured.".to_string())
        },
        &mut |with_anchors, pass| {
            let mut read = None;
            probe(&mut |processor, variant| {
                let guard = Some((&guard.0, guard.1, guard.2));
                read = Some(processor.probe_guard(
                    with_anchors,
                    guard,
                    pass,
                    variant,
                    Some(&blurs),
                )?);
                Ok(())
            })?;
            read.ok_or_else(|| "The Highlights/Shadows guard was not measured.".to_string())
        },
    )?;
    // A proxy's fields serve no other step.
    let mut kept = blurs.into_inner().unwrap_or_else(|e| e.into_inner());
    if kept.input.as_ref() != Some(&source) {
        kept = BlurCache::default();
    }
    Ok((
        probes.measures(),
        MeasuredSource {
            texture,
            view: source,
            blurs: Mutex::new(kept),
        },
    ))
}

/// Sets the tone proxy measures of an export render of `kept` before the
/// render takes the GPU processor, where they need the guard search: the
/// probes in a turn of their own, the search (CPU, 30 to 50 ms) with the
/// processor free for the other photos of the export and the Develop view
/// (notes: benchmark-results/exptone1-2026-12-26). The same probe renders
/// on the same upload as `ensure_tone_proxy_cached`, so the same numbers.
fn measure_tone_proxy_ahead(
    context: &GpuContext,
    processor_slot: &GpuProcessorSlot,
    kept: &KeptUpload,
    adjustments: &mut crate::image_processing::PreparedAdjustments,
    caller_id: &str,
) -> Result<(), String> {
    if !adjustments.uniforms.needs_highlights_shadows_guard() {
        return Ok(());
    }
    let lock_cache = || kept.cache.lock().unwrap_or_else(|e| e.into_inner());
    let missing = "Missing source image for GPU upload.";
    // The measures if a render of the same recipe left them, else its probes.
    let turn = || {
        let processor_lock = lock_processor(
            context,
            processor_slot,
            kept.width,
            kept.height,
            foreground_turn(caller_id, false),
        )?;
        let processor = &processor_lock.as_ref().unwrap().processor;
        let mut cache_lock = lock_cache();
        let cache = cache_lock.as_mut().ok_or(missing)?;
        let key = processor.tone_proxy_key(adjustments, true);
        let proxy_cache = cache.tone_proxy.get_or_insert_default();
        if let Some(measures) = proxy_cache.get(key) {
            return Ok((key, Ok(measures)));
        }
        let probes = processor.probe_tone_proxy_from_view(
            &cache.texture_view,
            cache.width,
            cache.height,
            adjustments,
            Some(&mut **proxy_cache),
            true,
        )?;
        Ok((key, Err(probes)))
    };
    let (key, measured) = processor_slot.scoped(|| {
        gpu_scoped(&context.device, turn).and_then(|probed: Result<_, String>| probed)
    })?;
    let measures = measured.unwrap_or_else(ToneProxyProbes::measures);
    if let Some(cache) = lock_cache().as_mut() {
        cache
            .tone_proxy
            .get_or_insert_default()
            .insert(key, measures);
    }
    adjustments.uniforms.set_tone_proxy(measures);
    Ok(())
}

/// The grid tiles' and Develop placeholders' renders.
pub const THUMBNAIL_CALLER: &str = "generate_thumbnail_data";

/// The profile browser's tiles.
pub const PROFILE_THUMBNAIL_CALLER: &str = "profile_thumbnails";

/// The photo whose render measures its tone proxy in turns of its own first
/// ([`measure_tone_proxy_in_turns`]): a thumbnail's, on the processor the
/// Develop view's frames wait for. Layer images exported on that processor
/// measure as they did: their full source would be uploaded twice.
fn measures_in_turns<'a>(
    context: &GpuContext,
    processor_slot: &GpuProcessorSlot,
    source: &RenderSource<'a>,
    adjustments: &crate::image_processing::PreparedAdjustments,
    caller_id: &str,
) -> Option<&'a DynamicImage> {
    let RenderSource::Image { image, .. } = source else {
        return None;
    };
    let max_dim = context.limits.max_texture_dimension_2d;
    (!processor_slot.background_only()
        && caller_id == THUMBNAIL_CALLER
        && adjustments.photo_placement.is_none()
        && image.width().max(image.height()) <= max_dim
        && crate::tone_proxy::needs_proxy(&adjustments.uniforms))
    .then_some(*image)
}

/// The tone proxy measures as their GPU renders leave them: tone version
/// 29's anchors and, where tone version 30's guard acts, its probe, whose
/// guard step [`Self::measures`] searches on the CPU.
struct ToneProxyProbes {
    measures: crate::image_processing::ToneProxyMeasures,
    guard: Option<rawtonic_engine::highlights_shadows_guard::GuardProxy>,
}

#[cfg(test)]
type BeforeTurn = Box<dyn FnMut()>;

#[cfg(test)]
thread_local! {
    /// Runs before each turn of this thread's `measure_tone_proxy_in_turns`.
    static BEFORE_TURN: std::cell::RefCell<Option<BeforeTurn>> = const { std::cell::RefCell::new(None) };
    /// This thread's probes that found their variant not compiled while they
    /// held the processor's turn.
    static COLD_PROBES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// This thread's guard searches: whether it held the processor's turn.
    static GUARD_SEARCHES: std::cell::RefCell<Vec<bool>> = const { std::cell::RefCell::new(Vec::new()) };
}

impl ToneProxyProbes {
    fn measures(self) -> crate::image_processing::ToneProxyMeasures {
        let mut measures = self.measures;
        if let Some(proxy) = &self.guard {
            #[cfg(test)]
            GUARD_SEARCHES.with_borrow_mut(|searches| {
                searches.push(processor_turns::HELD.with(std::cell::Cell::get) > 0)
            });
            measures.guard_step =
                Some(rawtonic_engine::highlights_shadows_guard::guard_step(proxy));
        }
        measures
    }
}

/// The colour noise measurement of `image` as a render of it with
/// `adjustments` takes it (its `colorNoiseVersion`: on the GPU from the
/// uploaded texels for version 11, else on the CPU), for renders of regions
/// of `image` (`PreparedAdjustments::color_noise_measurement`). `None` when
/// the image is too small to filter or the GPU has no pyramid passes.
pub fn measure_color_noise(
    context: &GpuContext,
    processor_slot: &GpuProcessorSlot,
    image: &DynamicImage,
    adjustments: &crate::image_processing::PreparedAdjustments,
    caller_id: &str,
) -> Result<Option<color_noise::NoiseMeasurement>, String> {
    let global = &adjustments.uniforms.global;
    let is_raw = global.is_raw_image != 0;
    let (_, tuning) = color_noise_tuning(global);
    if !tuning.gpu_pyramid {
        return Ok(ChromaPyramid::build_for(image, is_raw, &tuning).map(|p| p.measurement()));
    }
    let (width, height) = image.dimensions();
    let max_dim = context.limits.max_texture_dimension_2d;
    if width > max_dim || height > max_dim {
        return Err(texture_limit_error(width, height, max_dim));
    }
    let measure = || {
        let processor_lock = lock_processor(
            context,
            processor_slot,
            max_dim,
            max_dim,
            foreground_turn(caller_id, false),
        )?;
        let processor = &processor_lock.as_ref().unwrap().processor;
        let Some(pipelines) = processor.chroma_pipelines.as_ref() else {
            return Ok(None);
        };
        let texture = create_input_texture(
            &context.device,
            &context.queue,
            image,
            INPUT_UPLOAD_BAND_ROWS,
        )?;
        let view = texture.create_view(&Default::default());
        Ok(
            GpuPyramid::build(context, pipelines, &view, width, height, is_raw)?
                .map(|pyramid| pyramid.measured),
        )
    };
    processor_slot.scoped(|| gpu_scoped(&context.device, measure).and_then(|measured| measured))
}

pub enum RenderSource<'a> {
    /// Uploaded unless the image cache already holds `transform_hash`.
    Image {
        image: &'a DynamicImage,
        transform_hash: u64,
    },
    Uploaded(UploadedImage),
    Kept(&'a KeptUpload),
}

/// Renders on the GPU with the caller's processor slot and uploaded-source
/// cache (the app keeps both in its state), creating or resizing the
/// processor as needed.
///
/// A CPU-readback render (export, thumbnail) fails when the GPU reports an
/// error while it runs ([`gpu_scoped`]); before, an export wrote the black
/// readback as its file.
#[allow(clippy::too_many_arguments)]
pub fn process_and_get_dynamic_image_inner(
    context: &GpuContext,
    processor_slot: &GpuProcessorSlot,
    image_cache: &Mutex<Option<GpuImageCache>>,
    source: RenderSource,
    request: RenderRequest,
    caller_id: &str,
    output_precision: RenderOutputPrecision,
    output_to_display: bool,
    analytics_config: Option<AnalyticsConfig>,
    display_identity: Option<DisplayFrameIdentity>,
    readback_shader: ReadbackShader,
) -> Result<DynamicImage, String> {
    compile_waits::asked_for(asked_render(caller_id), || {
        render_for_caller(
            context,
            processor_slot,
            image_cache,
            source,
            request,
            caller_id,
            output_precision,
            output_to_display,
            analytics_config,
            display_identity,
            readback_shader,
        )
    })
}

#[allow(clippy::too_many_arguments)]
fn render_for_caller(
    context: &GpuContext,
    processor_slot: &GpuProcessorSlot,
    image_cache: &Mutex<Option<GpuImageCache>>,
    source: RenderSource,
    mut request: RenderRequest,
    caller_id: &str,
    output_precision: RenderOutputPrecision,
    output_to_display: bool,
    analytics_config: Option<AnalyticsConfig>,
    display_identity: Option<DisplayFrameIdentity>,
    readback_shader: ReadbackShader,
) -> Result<DynamicImage, String> {
    // A placed region beyond the texture limit: in pieces, each a window of
    // the photograph in a render (and turn) of its own (whole renders'
    // pixels, byte for byte with the export shader).
    if let Some((roi, pieces)) = placed_pieces(context, &source, &request, output_to_display)? {
        let RenderSource::Image {
            image,
            transform_hash,
        } = source
        else {
            unreachable!("only images are placed");
        };
        if analytics_config.is_some() || display_identity.is_some() {
            return Err("A region in pieces has no analytics.".to_string());
        }
        let mut out: Option<DynamicImage> = None;
        for piece in pieces {
            let rendered = process_and_get_dynamic_image_inner(
                context,
                processor_slot,
                image_cache,
                RenderSource::Image {
                    image,
                    transform_hash,
                },
                RenderRequest {
                    adjustments: request.adjustments.clone(),
                    mask_bitmaps: request.mask_bitmaps,
                    lut: request.lut.clone(),
                    roi: Some(piece),
                },
                caller_id,
                output_precision,
                false,
                None,
                None,
                readback_shader,
            )?;
            let out = out
                .get_or_insert_with(|| DynamicImage::new(roi.width, roi.height, rendered.color()));
            paste_piece(out, &rendered, piece.x - roi.x, piece.y - roi.y)?;
        }
        return out.ok_or_else(|| "A region without pixels.".to_string());
    }
    let mut measured = None;
    // A render that measures the tone proxy itself finds its probes'
    // variants compiled.
    if !output_to_display {
        prepare_probe_variants(context, processor_slot, &request.adjustments, caller_id)?;
        if let Some(image) = measures_in_turns(
            context,
            processor_slot,
            &source,
            &request.adjustments,
            caller_id,
        ) {
            let (measures, source) = measure_tone_proxy_in_turns(
                context,
                processor_slot,
                image,
                &request.adjustments,
                caller_id,
                readback_shader == ReadbackShader::Export,
            )?;
            request.adjustments.uniforms.set_tone_proxy(measures);
            measured = Some(source);
        }
        if let RenderSource::Kept(kept) = &source
            && readback_shader == ReadbackShader::Export
        {
            measure_tone_proxy_ahead(
                context,
                processor_slot,
                kept,
                &mut request.adjustments,
                caller_id,
            )?;
        }
    }
    let render = || {
        render_dynamic_image(
            context,
            processor_slot,
            image_cache,
            source,
            request,
            caller_id,
            output_precision,
            output_to_display,
            analytics_config,
            display_identity,
            readback_shader,
            None,
            measured,
        )
    };
    if output_to_display {
        return render();
    }
    processor_slot.scoped(|| gpu_scoped(&context.device, render).and_then(|image| image))
}

/// Copies the rendered `piece` into `out` at `x`, `y`, pixel for pixel in
/// their own type (a `DynamicImage` copy goes through 8-bit RGBA).
fn paste_piece(out: &mut DynamicImage, piece: &DynamicImage, x: u32, y: u32) -> Result<(), String> {
    let fits = x + piece.width() <= out.width() && y + piece.height() <= out.height();
    match (out, piece) {
        (DynamicImage::ImageRgba8(out), DynamicImage::ImageRgba8(piece)) if fits => {
            image::imageops::replace(out, piece, x.into(), y.into())
        }
        (DynamicImage::ImageRgba16(out), DynamicImage::ImageRgba16(piece)) if fits => {
            image::imageops::replace(out, piece, x.into(), y.into())
        }
        (DynamicImage::ImageRgb16(out), DynamicImage::ImageRgb16(piece)) if fits => {
            image::imageops::replace(out, piece, x.into(), y.into())
        }
        (DynamicImage::ImageRgba32F(out), DynamicImage::ImageRgba32F(piece)) if fits => {
            image::imageops::replace(out, piece, x.into(), y.into())
        }
        (DynamicImage::ImageRgb32F(out), DynamicImage::ImageRgb32F(piece)) if fits => {
            image::imageops::replace(out, piece, x.into(), y.into())
        }
        (out, piece) => {
            return Err(format!(
                "A {:?} region piece of {}x{} at {x},{y} does not fit its {:?} {}x{} render.",
                piece.color(),
                piece.width(),
                piece.height(),
                out.color(),
                out.width(),
                out.height()
            ));
        }
    }
    Ok(())
}

/// A placed region's render ([`PlacedSource`]) whose window would exceed
/// the GPU's texture limit: what it renders (in the region) and the pieces
/// to render it in, each of whose windows fits. `None`: one window holds it.
fn placed_pieces(
    context: &GpuContext,
    source: &RenderSource,
    request: &RenderRequest,
    output_to_display: bool,
) -> Result<Option<(Roi, Vec<Roi>)>, String> {
    let (Some(placement), RenderSource::Image { image, .. }, false) = (
        request.adjustments.photo_placement,
        source,
        output_to_display,
    ) else {
        return Ok(None);
    };
    let (region, roi) = PlacedSource::locate(image.dimensions(), placement, request.roi)?;
    let photo = (placement.photo_width, placement.photo_height);
    let margin = placed_margin(&request.adjustments.uniforms, photo);
    let window = placed_window(roi, margin, photo);
    let max_dim = context.limits.max_texture_dimension_2d;
    if window.width <= max_dim && window.height <= max_dim {
        return Ok(None);
    }
    let piece = max_dim.saturating_sub(2 * margin + REGION_NOISE_GRID);
    if piece < REGION_NOISE_GRID {
        return Err(texture_limit_error(window.width, window.height, max_dim));
    }
    let local = |r: Roi| Roi {
        x: r.x - region.x,
        y: r.y - region.y,
        ..r
    };
    Ok(Some((
        local(roi),
        roi_pieces(roi, piece).into_iter().map(local).collect(),
    )))
}

/// [`process_and_get_dynamic_image_inner`] of an export (`ReadbackShader::Export`)
/// whose rows go to `stream` as they are read back: the same pixels, with
/// one band of rows held instead of the whole render. A photo beyond the
/// GPU's texture limits renders in windows first and streams once.
#[allow(clippy::too_many_arguments)]
pub fn stream_export_image(
    context: &GpuContext,
    processor_slot: &GpuProcessorSlot,
    image_cache: &Mutex<Option<GpuImageCache>>,
    source: RenderSource,
    mut request: RenderRequest,
    caller_id: &str,
    output_precision: RenderOutputPrecision,
    stream: RowStream<'_>,
) -> Result<(), String> {
    compile_waits::asked_for(true, || {
        if let RenderSource::Kept(kept) = &source {
            measure_tone_proxy_ahead(
                context,
                processor_slot,
                kept,
                &mut request.adjustments,
                caller_id,
            )?;
        }
        let render = || {
            gpu_scoped(&context.device, || {
                render_dynamic_image(
                    context,
                    processor_slot,
                    image_cache,
                    source,
                    request,
                    caller_id,
                    output_precision,
                    false,
                    None,
                    None,
                    ReadbackShader::Export,
                    Some(stream),
                    None,
                )
            })
            .and_then(|image| image)
            .map(|_| ())
        };
        processor_slot.scoped(render)
    })
}

/// Renders the analytics of a whole frame for the scopes from `proxy`, a
/// small copy of the frame's input, while the frame itself covers only the
/// visible region of a zoomed-in view (whose render sends none): the scopes
/// keep describing the whole photo during the drag, as in Lightroom and
/// Capture One. `request` is the frame's (its masks drawn at the proxy's
/// size, no region); with `display_space` the analytics are read in the
/// native display's space, as the display frames' are. The display
/// arithmetic (`ReadbackShader::Display`) on `proxy`'s own upload in
/// `image_cache` (`proxy_id` names it there: the upload and its colour noise
/// preparation are made again only for another copy), keeping the frames'
/// uploaded source and retained intermediates; a foreground turn
/// between the frames ([`processor_turns`]): background renders wait until
/// a drag pauses.
pub fn render_scope_analytics(
    context: &GpuContext,
    processor_slot: &GpuProcessorSlot,
    image_cache: &Mutex<Option<GpuImageCache>>,
    (proxy, proxy_id): (&DynamicImage, u64),
    mut request: RenderRequest,
    analytics: AnalyticsConfig,
    display_space: bool,
) -> Result<(), String> {
    request.roi = None;
    if display_space {
        let space = context.display_space;
        request.adjustments.global.output_space[0] = space.shader_code();
        request.adjustments.global.output_matrix =
            crate::image_processing::gpu_mat3_from_rows(space.from_linear_srgb_f32());
    }
    process_and_get_dynamic_image_inner(
        context,
        processor_slot,
        image_cache,
        RenderSource::Image {
            image: proxy,
            transform_hash: proxy_id,
        },
        request,
        SCOPE_ANALYTICS_CALLER,
        RenderOutputPrecision::EightBit,
        false,
        Some(analytics),
        None,
        ReadbackShader::Display,
    )
    .map(|_| ())
}

/// The clipping sides and channels of a whole frame rendered from `copy`
/// ([`render_scope_analytics`]'s render, the same geometry, without
/// analytics for the scopes): the zoomed drag's block-extreme copies
/// (`rawtonic_engine::image_processing::block_extreme_pixels`), whose
/// clipping the averaged copy's analytics then carry
/// ([`AnalyticsConfig::also_clipped`]).
pub fn render_scope_clip_marks(
    context: &GpuContext,
    processor_slot: &GpuProcessorSlot,
    image_cache: &Mutex<Option<GpuImageCache>>,
    copy: (&DynamicImage, u64),
    request: RenderRequest,
    display_space: bool,
) -> Result<ClipMarks, String> {
    let (tx, rx) = std::sync::mpsc::channel();
    render_scope_analytics(
        context,
        processor_slot,
        image_cache,
        copy,
        request,
        AnalyticsConfig {
            path: String::new(),
            compute_waveform: false,
            active_waveform_channel: None,
            interactive: true,
            sender: AnalyticsSink::ClipMarks(tx),
            generation: 0,
            also_clipped: ClippedSides::default(),
            layer_masks: LayerMasks::default(),
            also_clipped_layers: LayerClipMarks::default(),
            crop_edit: false,
        },
        display_space,
    )?;
    rx.try_recv()
        .map_err(|_| "The clipping marks' render read back no analytics".to_string())
}

/// The caller id of [`render_scope_analytics`].
const SCOPE_ANALYTICS_CALLER: &str = "scope_analytics";

/// Renders a kept upload into several export outputs with one main pass
/// (`DEFER_OUTPUT`), each encoded for its own precision and colour space:
/// the same pixels as one export render per output
/// ([`process_and_get_dynamic_image_inner`] with `ReadbackShader::Export`
/// and the output's precision and space), in `outputs` order. An output
/// with a stream in `streams` (by index; missing ones collect) hands its
/// rows to it as they are read back and comes back as an empty image.
pub fn process_and_get_dynamic_images(
    context: &GpuContext,
    processor_slot: &GpuProcessorSlot,
    kept: &KeptUpload,
    mut request: RenderRequest,
    caller_id: &str,
    outputs: &[RenderOutput],
    streams: &mut [Option<RowStream<'_>>],
) -> Result<Vec<DynamicImage>, String> {
    compile_waits::asked_for(true, || {
        measure_tone_proxy_ahead(
            context,
            processor_slot,
            kept,
            &mut request.adjustments,
            caller_id,
        )?;
        let render = || {
            gpu_scoped(&context.device, || {
                render_outputs(
                    context,
                    processor_slot,
                    kept,
                    request,
                    caller_id,
                    outputs,
                    streams,
                )
            })
            .and_then(|images| images)
        };
        processor_slot.scoped(render)
    })
}

fn render_outputs(
    context: &GpuContext,
    processor_slot: &GpuProcessorSlot,
    kept: &KeptUpload,
    request: RenderRequest,
    caller_id: &str,
    outputs: &[RenderOutput],
    streams: &mut [Option<RowStream<'_>>],
) -> Result<Vec<DynamicImage>, String> {
    let streamed: Vec<bool> = (0..outputs.len())
        .map(|index| streams.get(index).is_some_and(Option::is_some))
        .collect();
    let start_time = Instant::now();
    // The photo's own upload: no other render waits for it.
    let mut cache_lock = kept.cache.lock().unwrap_or_else(|e| e.into_inner());
    let cache = cache_lock
        .as_mut()
        .ok_or("Missing source image for GPU upload.")?;
    let rebuilt = rebuild_color_noise_ahead(cache, &request.adjustments);
    let processor_lock = lock_processor(context, processor_slot, kept.width, kept.height, false)?;
    let processor = &processor_lock.as_ref().unwrap().processor;
    let mut request = request;
    let adjustments = &mut request.adjustments;
    // The pool's thread is outside this thread's error scopes.
    let chroma = off_global_pool(|| {
        gpu_scoped(&context.device, || {
            prepare_color_noise(context, processor, cache, None, adjustments, false, rebuilt)
        })
    })??;
    // Tone version 29's Whites/Blacks anchors, once per recipe state for
    // the kept upload.
    processor.ensure_tone_proxy_cached(cache, &mut request.adjustments, true)?;

    #[cfg(feature = "performance-profiling")]
    let run_stage = crate::performance::PerformanceStage::new("gpu_run");
    let rendered = processor.render_export_outputs(
        &cache.texture_view,
        cache.width,
        cache.height,
        request,
        chroma.as_ref().map(|(packed, energy)| (packed, energy)),
        kept.masks.as_deref(),
        outputs,
        streams,
    )?;
    let (out_w, out_h) = rendered.first().map_or((0, 0), |r| (r.1, r.2));
    #[cfg(feature = "performance-profiling")]
    drop(run_stage);
    log::info!(
        "[{}] {}x{} processed into {} outputs on GPU in {:?}",
        caller_id,
        out_w,
        out_h,
        outputs.len(),
        start_time.elapsed()
    );
    rendered
        .into_iter()
        .zip(streamed)
        .map(|((pixels, width, height), streamed)| {
            if streamed {
                Ok(DynamicImage::new_rgba8(0, 0))
            } else {
                rendered_image(pixels, width, height)
            }
        })
        .collect()
}

/// Runs GPU work of a CPU-readback render (export, thumbnail) inside
/// out-of-memory, validation and internal error scopes and fails when the
/// GPU reports one. wgpu otherwise hands back invalid objects or leaves
/// textures unwritten, reports the error only to the uncaptured-error
/// handler (which logs it), and the readback comes back black. Scopes are
/// per thread: GPU work a render hands to another thread runs its own.
pub fn gpu_scoped<T>(device: &wgpu::Device, work: impl FnOnce() -> T) -> Result<T, String> {
    let memory = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
    let value = work();
    let internal = pollster::block_on(internal.pop());
    let validation = pollster::block_on(validation.pop());
    let memory = pollster::block_on(memory.pop());
    scoped_result(
        value,
        memory.or(validation).or(internal),
        crate::device_start::device_lost() || rawtonic_rawdecode::gpu_poll::is_lost(device),
    )
}

/// `gpu_scoped`'s result: `value`, or the error the scopes caught; on a lost
/// device always the device-lost error, since every object is then invalid
/// and the caught error names whichever failed first ("Buffer … is
/// invalid"), not why.
fn scoped_result<T>(value: T, error: Option<wgpu::Error>, device_lost: bool) -> Result<T, String> {
    if device_lost {
        return Err(rawtonic_runtime::gpu_memory::GPU_DEVICE_LOST.to_string());
    }
    match error {
        Some(error) => {
            log::error!("GPU render failed: {error}");
            Err(match error {
                wgpu::Error::OutOfMemory { .. } => {
                    rawtonic_runtime::gpu_memory::gpu_out_of_memory("render")
                }
                _ => format!("The graphics card could not render this photograph: {error}"),
            })
        }
        None => Ok(value),
    }
}

/// A region of a photograph (`PreparedAdjustments::photo_placement`) as a
/// window of it: the part of the region its render's `roi` reaches with
/// the render's reads ([`render_window_margin`] for the whole photograph,
/// up to the photograph's edges), what of that lies beyond the region its
/// edges repeated outward, so that the window render reads only inside it
/// and its pixels take the whole photograph's size and position. A caller
/// that cuts the region with that reach of real pixels around what it
/// shows (the multi-view cells, [`region_reach`]) gets the whole
/// photograph's pixels up to the shown part's edges. The window starts on
/// the colour noise grid of the photograph ([`REGION_NOISE_GRID`]). Its
/// masks are the region's, cut and extended alike.
struct PlacedSource<'a> {
    /// A whole native base can upload its window directly. Readback regions
    /// and CPU noise pyramids need a contiguous, edge-extended copy.
    image: std::borrow::Cow<'a, DynamicImage>,
    transform_hash: u64,
    photo_width: u32,
    photo_height: u32,
    /// The window in the photograph.
    window: Roi,
    /// The region's pixels in the window, in the photograph.
    real: Roi,
    /// What is rendered, in the photograph.
    roi: Roi,
    masks: Vec<Arc<MaskBitmap>>,
}

/// The source pixels a placed render of `roi` (in the photograph) reads:
/// `roi` and `margin` around it within the `photo`, from the colour noise
/// grid on.
fn placed_window(roi: Roi, margin: u32, photo: (u32, u32)) -> Roi {
    let x = roi.x.saturating_sub(margin) / REGION_NOISE_GRID * REGION_NOISE_GRID;
    let y = roi.y.saturating_sub(margin) / REGION_NOISE_GRID * REGION_NOISE_GRID;
    let right = (roi.x + roi.width).saturating_add(margin).min(photo.0);
    let bottom = (roi.y + roi.height).saturating_add(margin).min(photo.1);
    Roi {
        x,
        y,
        width: right - x,
        height: bottom - y,
    }
}

/// [`render_window_margin`] of a placed render, on the colour noise grid.
fn placed_margin(adjustments: &AllAdjustments, photo: (u32, u32)) -> u32 {
    render_window_margin(adjustments, photo.0, photo.1).div_ceil(REGION_NOISE_GRID)
        * REGION_NOISE_GRID
}

/// The source pixels a region of a `photo_width` x `photo_height`
/// photograph must hold around what is shown of it, beyond which the render
/// with `adjustments` reads nothing: the render's reach
/// ([`render_window_margin`]: the blurs, Clarity's and Structure's rings,
/// Highlights, Defringe, Moiré, chromatic aberration, the kernels) and with
/// a noise reduction on the multi-scale colour noise reduction's
/// ([`REGION_NOISE_MARGIN`]). A region cut with it from the photograph
/// develops as the whole photograph's pixels up to the shown part's edges
/// (NRR3); cut tighter, its pixels near the cut read repeated edge pixels.
pub fn region_reach(adjustments: &AllAdjustments, photo_width: u32, photo_height: u32) -> u32 {
    let render = render_window_margin(adjustments, photo_width, photo_height);
    if measures_noise(&adjustments.global) {
        render.max(REGION_NOISE_MARGIN)
    } else {
        render
    }
}

impl<'a> PlacedSource<'a> {
    /// Checks `placement` of an `image` sized region and its `roi` (in the
    /// region; all of it when `None`) and returns them in the photograph.
    fn locate(
        image: (u32, u32),
        placement: crate::image_processing::PhotoPlacement,
        roi: Option<Roi>,
    ) -> Result<(Roi, Roi), String> {
        let (width, height) = image;
        let (photo_width, photo_height) = (placement.photo_width, placement.photo_height);
        if width == 0
            || height == 0
            || placement
                .x
                .checked_add(width)
                .is_none_or(|r| r > photo_width)
            || placement
                .y
                .checked_add(height)
                .is_none_or(|b| b > photo_height)
        {
            return Err(format!(
                "A {width}x{height} region at {},{} lies outside its {photo_width}x{photo_height} photograph.",
                placement.x, placement.y
            ));
        }
        let roi = roi.unwrap_or(Roi {
            x: 0,
            y: 0,
            width,
            height,
        });
        if roi.width == 0
            || roi.height == 0
            || roi.x.checked_add(roi.width).is_none_or(|r| r > width)
            || roi.y.checked_add(roi.height).is_none_or(|b| b > height)
        {
            return Err(format!(
                "A {}x{} render at {},{} lies outside its {width}x{height} region.",
                roi.width, roi.height, roi.x, roi.y
            ));
        }
        let region = Roi {
            x: placement.x,
            y: placement.y,
            width,
            height,
        };
        Ok((
            region,
            Roi {
                x: placement.x + roi.x,
                y: placement.y + roi.y,
                ..roi
            },
        ))
    }

    /// The window of `window` (in the photograph, [`placed_window`]) for
    /// rendering `roi` of the `region` `image` at `region` of it.
    #[allow(clippy::too_many_arguments)]
    fn new(
        image: &'a DynamicImage,
        transform_hash: u64,
        placement: crate::image_processing::PhotoPlacement,
        region: Roi,
        roi: Roi,
        window: Roi,
        request: &RenderRequest,
        native: bool,
    ) -> Result<Self, String> {
        let (width, height) = (region.width, region.height);
        // The region's pixels in the window, and what lies beyond them.
        let x0 = window.x.max(region.x);
        let y0 = window.y.max(region.y);
        let x1 = (window.x + window.width).min(region.x + width);
        let y1 = (window.y + window.height).min(region.y + height);
        let real = Roi {
            x: x0,
            y: y0,
            width: x1 - x0,
            height: y1 - y0,
        };
        let (left, top) = (x0 - window.x, y0 - window.y);
        let right = window.x + window.width - x1;
        let bottom = window.y + window.height - y1;
        let (cx, cy) = (x0 - region.x, y0 - region.y);
        let whole = real.width == width && real.height == height;
        let masks = request
            .mask_bitmaps
            .iter()
            .map(|mask| {
                if mask.dimensions() != (width, height) {
                    return Err(format!(
                        "Mask dimensions ({}x{}) do not match render dimensions ({width}x{height}).",
                        mask.width(),
                        mask.height()
                    ));
                }
                let cut;
                let mask = if whole {
                    mask.as_ref()
                } else {
                    cut = mask.crop(cx, cy, real.width, real.height);
                    &cut
                };
                Ok(Arc::new(mask.extend_edges(left, top, right, bottom)))
            })
            .collect::<Result<_, String>>()?;
        use std::hash::{Hash, Hasher};
        let mut hasher = std::hash::DefaultHasher::new();
        (
            transform_hash,
            placement,
            (window.x, window.y, window.width, window.height),
        )
            .hash(&mut hasher);
        let cut = Roi {
            x: cx,
            y: cy,
            width: real.width,
            height: real.height,
        };
        Ok(Self {
            image: if native
                && (width, height) == (placement.photo_width, placement.photo_height)
                && color_noise_tuning(&request.adjustments.global)
                    .1
                    .gpu_pyramid
            {
                std::borrow::Cow::Borrowed(image)
            } else {
                std::borrow::Cow::Owned(extend_image_rect(image, cut, (left, top, right, bottom)))
            },
            transform_hash: hasher.finish(),
            photo_width: placement.photo_width,
            photo_height: placement.photo_height,
            window,
            real,
            roi,
            masks,
        })
    }
}

/// `roi` (x, y, width, height) cut into pieces of at most `piece` px a
/// side, row by row.
fn roi_pieces(roi: Roi, piece: u32) -> Vec<Roi> {
    let mut pieces = Vec::new();
    let mut y = 0;
    while y < roi.height {
        let height = piece.min(roi.height - y);
        let mut x = 0;
        while x < roi.width {
            let width = piece.min(roi.width - x);
            pieces.push(Roi {
                x: roi.x + x,
                y: roi.y + y,
                width,
                height,
            });
            x += width;
        }
        y += height;
    }
    pieces
}

/// `rect` (x, y, width, height) of `image`, the pixels of
/// `DynamicImage::crop_imm` copied row by row on the global pool (`crop_imm`
/// copies pixel by pixel on one thread: 10–50 ms for a 4.7 MP float region,
/// notes: benchmark-results/swc5-2026-11-24).
pub fn crop_image(image: &DynamicImage, rect: Roi) -> DynamicImage {
    match image {
        DynamicImage::ImageRgb32F(_)
        | DynamicImage::ImageRgba32F(_)
        | DynamicImage::ImageRgb16(_)
        | DynamicImage::ImageRgba16(_)
        | DynamicImage::ImageRgb8(_)
        | DynamicImage::ImageRgba8(_) => extend_image_rect(image, rect, (0, 0, 0, 0)),
        other => other.crop_imm(rect.x, rect.y, rect.width, rect.height),
    }
}

/// `rect` (x, y, width, height) of `image` grown by `left`, `top`, `right`
/// and `bottom` pixels, each new pixel the nearest edge pixel's of `rect`.
fn extend_image_rect(image: &DynamicImage, rect: Roi, sides: (u32, u32, u32, u32)) -> DynamicImage {
    fn extend<P: image::Pixel<Subpixel: Send + Sync>>(
        buffer: &ImageBuffer<P, Vec<P::Subpixel>>,
        rect: Roi,
        (left, top, right, bottom): (u32, u32, u32, u32),
    ) -> ImageBuffer<P, Vec<P::Subpixel>> {
        let stride = buffer.width() as usize;
        let (w, h) = (rect.width, rect.height);
        let channels = P::CHANNEL_COUNT as usize;
        let (nw, nh) = (w + left + right, h + top + bottom);
        let raw = buffer.as_raw();
        let mut out = vec![raw[0]; nw as usize * nh as usize * channels];
        out.par_chunks_mut(nw as usize * channels)
            .enumerate()
            .for_each(|(row, out)| {
                let sy = rect.y as usize + (row as u32).saturating_sub(top).min(h - 1) as usize;
                let start = (sy * stride + rect.x as usize) * channels;
                let source = &raw[start..start + w as usize * channels];
                let first = &source[..channels];
                let last = &source[source.len() - channels..];
                let (head, rest) = out.split_at_mut(left as usize * channels);
                let (body, tail) = rest.split_at_mut(w as usize * channels);
                head.chunks_exact_mut(channels)
                    .for_each(|px| px.copy_from_slice(first));
                body.copy_from_slice(source);
                tail.chunks_exact_mut(channels)
                    .for_each(|px| px.copy_from_slice(last));
            });
        ImageBuffer::from_raw(nw, nh, out).expect("an extended buffer")
    }
    let fits = rect.width > 0
        && rect.height > 0
        && rect.x + rect.width <= image.width()
        && rect.y + rect.height <= image.height();
    assert!(
        fits,
        "a {rect:?} cut of a {}x{} image",
        image.width(),
        image.height()
    );
    match image {
        DynamicImage::ImageRgb32F(b) => DynamicImage::ImageRgb32F(extend(b, rect, sides)),
        DynamicImage::ImageRgba32F(b) => DynamicImage::ImageRgba32F(extend(b, rect, sides)),
        DynamicImage::ImageRgb16(b) => DynamicImage::ImageRgb16(extend(b, rect, sides)),
        DynamicImage::ImageRgba16(b) => DynamicImage::ImageRgba16(extend(b, rect, sides)),
        DynamicImage::ImageRgb8(b) => DynamicImage::ImageRgb8(extend(b, rect, sides)),
        DynamicImage::ImageRgba8(b) => DynamicImage::ImageRgba8(extend(b, rect, sides)),
        other => {
            let cut = other.crop_imm(rect.x, rect.y, rect.width, rect.height);
            let whole = Roi {
                x: 0,
                y: 0,
                width: rect.width,
                height: rect.height,
            };
            DynamicImage::ImageRgba32F(extend(&cut.to_rgba32f(), whole, sides))
        }
    }
}

/// QA builds with `RAWTONIC_QA_GPU_LOG` set: one log line per render with
/// its source and output region and the CPU time at each step (`[gpu-time]
/// render ...`), next to each submission's own GPU time (`gpu_submit`), so a
/// frame's GPU work can be split by pass on the machine that shows it.
/// Measurement only: nothing else changes.
#[cfg(feature = "performance-profiling")]
struct QaFrameMarks {
    start: Instant,
    marks: Vec<(&'static str, f64)>,
}

#[cfg(feature = "performance-profiling")]
impl QaFrameMarks {
    fn start() -> Self {
        Self {
            start: Instant::now(),
            marks: Vec::new(),
        }
    }

    fn mark(&mut self, step: &'static str) {
        if rawtonic_rawdecode::gpu_submit::qa_log_requested() {
            self.marks
                .push((step, self.start.elapsed().as_secs_f64() * 1e3));
        }
    }

    fn log(&self, caller: &str, display: bool, source: [u32; 2], out: [u32; 4]) {
        if !rawtonic_rawdecode::gpu_submit::qa_log_requested() {
            return;
        }
        let marks: Vec<String> = self
            .marks
            .iter()
            .map(|(step, ms)| format!("{step}={ms:.1}"))
            .collect();
        log::info!(
            "[gpu-time] render caller={caller} display={display} source={}x{} out={}x{}+{}+{} cpu_ms {}",
            source[0],
            source[1],
            out[2],
            out[3],
            out[0],
            out[1],
            marks.join(" ")
        );
    }
}

fn display_extent(width: u32, height: u32, request: &RenderRequest) -> Roi {
    if request.adjustments.photo_placement.is_some()
        && let Some(roi) = request.roi
    {
        return request.adjustments.region_frame.map_or(roi, |f| Roi {
            x: f.x,
            y: f.y,
            width: f.width,
            height: f.height,
        });
    }
    Roi {
        x: 0,
        y: 0,
        width,
        height,
    }
}

/// The pan margin of `frame` around `visible` in pieces of at most `piece`
/// pixels a side, cut where render tiles meet ([`EXPORT_TILE_SIZE`]).
pub fn region_margin_pieces(frame: Roi, visible: Roi, piece: u32) -> Vec<Roi> {
    let (right, bottom) = (frame.x + frame.width, frame.y + frame.height);
    let (v_right, v_bottom) = (visible.x + visible.width, visible.y + visible.height);
    let cuts = |from: u32, to: u32| {
        let mut cuts = vec![from];
        let mut at = from;
        while at < to {
            at = (at + piece)
                .min((at / EXPORT_TILE_SIZE + 1) * EXPORT_TILE_SIZE)
                .min(to);
            cuts.push(at);
        }
        cuts
    };
    [
        (frame.x, visible.x, visible.y, v_bottom),
        (v_right, right, visible.y, v_bottom),
        (frame.x, right, frame.y, visible.y),
        (frame.x, right, v_bottom, bottom),
    ]
    .into_iter()
    .flat_map(|(x0, x1, y0, y1)| {
        let (columns, rows) = (cuts(x0, x1), cuts(y0, y1));
        rows.windows(2)
            .flat_map(|y| {
                let y = [y[0], y[1]];
                columns
                    .windows(2)
                    .map(move |x| Roi {
                        x: x[0],
                        y: y[0],
                        width: x[1] - x[0],
                        height: y[1] - y[0],
                    })
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>()
    })
    .collect()
}

/// Shows the pan margin drawn around the settled region on screen, unless
/// another frame was shown meanwhile. Returns whether it is shown.
pub fn show_region_margin(
    context: &GpuContext,
    processor_slot: &GpuProcessorSlot,
    path: &str,
    check: Option<&PreviewCheck>,
) -> Result<bool, String> {
    let slot = processor_slot.lock().unwrap_or_else(|e| e.into_inner());
    let Some(processor) = slot.as_ref().map(|state| &state.processor) else {
        return Ok(false);
    };
    let Some(margin) = processor
        .region_margin
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
    else {
        return Ok(false);
    };
    let (device, queue) = (&context.device, &context.queue);
    let mut guard = context.display.lock().unwrap_or_else(|e| e.into_inner());
    let Some(display) = guard.as_mut().filter(|display| {
        display.frame_serial == margin.serial && display.shows_frame_of(Some(path))
    }) else {
        return Ok(false);
    };
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("Region margin"),
    });
    encoder.copy_texture_to_texture(
        margin.targets.working_texture.as_image_copy(),
        margin.targets.output_texture.as_image_copy(),
        margin.targets.working_texture.size(),
    );
    let observed = check
        .and_then(|check| check.observation(false))
        .map(|mut observation| {
            let [width, height] = display.latest_transform.image_size.map(|v| v as u32);
            observation.region(margin.frame, width, height);
            let (buffer, pending) = processor
                .scope_reducer
                .get_or_init(|| scope_reduce::Reducer::new(device))
                .encode_counts(
                    context,
                    &mut encoder,
                    &margin.targets.analytics_texture,
                    context.display_space,
                    scope_reduce::Mode::Histogram,
                    false,
                );
            (observation, buffer, pending)
        });
    gpu_submit::submit_at_once(device, queue, "region margin", 0, Some(encoder.finish()));
    display.latest_transform.region_shown = [
        0.0,
        0.0,
        margin.frame.width as f32,
        margin.frame.height as f32,
    ];
    queue.write_buffer(
        &display.transform_buffer,
        0,
        bytemuck::bytes_of(&display.latest_transform),
    );
    display.render(device, queue);
    if let Some(frame) = processor
        .display_frame
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_mut()
    {
        frame.roi = margin.frame;
    }
    drop(guard);
    if let Some((observation, buffer, pending)) = observed {
        let worker = processor.analytics_readback.get_or_init(|| {
            let device = Arc::clone(&context.device);
            start_latest_job_worker(move |job| complete_analytics_readback(&device, job))
        });
        worker.send(AnalyticsReadbackJob {
            check: Some(observation),
            reduced: Some(pending),
            buffer,
            width: margin.frame.width,
            height: margin.frame.height,
            padded_bytes_per_row: 0,
            analytics: None,
            space: context.display_space,
            proof_space: None,
            proof_warning: false,
        });
    }
    Ok(true)
}

#[allow(clippy::too_many_arguments)]
fn render_dynamic_image(
    context: &GpuContext,
    processor_slot: &GpuProcessorSlot,
    image_cache: &Mutex<Option<GpuImageCache>>,
    source: RenderSource,
    request: RenderRequest,
    caller_id: &str,
    output_precision: RenderOutputPrecision,
    output_to_display: bool,
    analytics_config: Option<AnalyticsConfig>,
    display_identity: Option<DisplayFrameIdentity>,
    readback_shader: ReadbackShader,
    stream: Option<RowStream<'_>>,
    measured: Option<MeasuredSource>,
) -> Result<DynamicImage, String> {
    let streamed = stream.is_some();
    #[cfg(feature = "performance-profiling")]
    let mut qa_marks = QaFrameMarks::start();
    let mut request = request;
    // A region of a photograph renders as a window of the whole one.
    let whole_flare = request.adjustments.flare_samples.take();
    let mut source_region = None;
    let placed = match (request.adjustments.photo_placement, &source) {
        (
            Some(placement),
            RenderSource::Image {
                image,
                transform_hash,
            },
        ) => {
            let (region, roi) = PlacedSource::locate(image.dimensions(), placement, request.roi)?;
            let photo = (placement.photo_width, placement.photo_height);
            let margin = if output_to_display {
                region_reach(&request.adjustments.uniforms, photo.0, photo.1)
                    .div_ceil(REGION_NOISE_GRID)
                    * REGION_NOISE_GRID
            } else {
                placed_margin(&request.adjustments.uniforms, photo)
            };
            let frame = request.adjustments.region_frame.map_or(roi, |f| Roi {
                x: f.x,
                y: f.y,
                width: f.width,
                height: f.height,
            });
            let wanted = SourceRegion {
                photo: (*transform_hash, placement),
                roi: frame,
                window: placed_window(frame, margin, photo),
                settled: request.adjustments.region_frame.is_some(),
            };
            let window = output_to_display
                .then(|| {
                    image_cache
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .as_ref()
                        .and_then(|kept| kept.window_kept_for(&wanted))
                })
                .flatten()
                .unwrap_or(wanted.window);
            source_region = Some(SourceRegion { window, ..wanted });
            let max_dim = context.limits.max_texture_dimension_2d;
            if window.width > max_dim || window.height > max_dim {
                // `process_and_get_dynamic_image_inner` renders it in
                // pieces ([`placed_pieces`]).
                return Err(texture_limit_error(window.width, window.height, max_dim));
            }
            Some(PlacedSource::new(
                image,
                *transform_hash,
                placement,
                region,
                roi,
                window,
                &request,
                output_to_display,
            )?)
        }
        _ => None,
    };
    let direct_window = placed
        .as_ref()
        .and_then(|p| matches!(p.image, std::borrow::Cow::Borrowed(_)).then_some(p.window));
    let (source, request) = match &placed {
        Some(placed) => (
            RenderSource::Image {
                image: &placed.image,
                transform_hash: placed.transform_hash,
            },
            RenderRequest {
                roi: Some(placed.roi),
                mask_bitmaps: &placed.masks,
                adjustments: request.adjustments,
                lut: request.lut,
            },
        ),
        None => (source, request),
    };
    let mut request = request;
    let tool_view = request.adjustments.global.show_clipping != 0;
    if output_to_display {
        let space = context.display_space;
        request.adjustments.global.output_space[0] = space.shader_code();
        request.adjustments.global.output_matrix =
            crate::image_processing::gpu_mat3_from_rows(space.from_linear_srgb_f32());
    }
    // The scopes read the frame in the space it is encoded in.
    let analytics_space =
        OutputColorSpace::from_shader_code(request.adjustments.global.output_space[0])
            .unwrap_or_default();
    let analytics_proof_space = request.adjustments.global.output_space[1]
        .checked_sub(1)
        .and_then(OutputColorSpace::from_shader_code);
    let analytics_proof_warning =
        analytics_proof_space.is_some() && request.adjustments.global.output_space[2] != 0;
    let start_time = Instant::now();
    let (width, height) = match &source {
        RenderSource::Image { image, .. } => {
            direct_window.map_or_else(|| image.dimensions(), |w| (w.width, w.height))
        }
        RenderSource::Uploaded(UploadedImage(input, _)) => (input.width, input.height),
        RenderSource::Kept(kept) => (kept.width, kept.height),
    };
    let device = &context.device;
    let queue = &context.queue;

    let max_dim = context.limits.max_texture_dimension_2d;
    if width > max_dim || height > max_dim {
        return match source {
            RenderSource::Image { image, .. } if !output_to_display => {
                let rendered = render_in_windows(
                    context,
                    processor_slot,
                    image,
                    request,
                    caller_id,
                    output_precision,
                    readback_shader,
                )?;
                match stream {
                    Some(stream) => {
                        stream_whole_image(&rendered, stream)?;
                        Ok(DynamicImage::new_rgba8(0, 0))
                    }
                    None => Ok(rendered),
                }
            }
            _ => Err(texture_limit_error(width, height, max_dim)),
        };
    }

    let interactive = output_to_display || readback_shader != ReadbackShader::Export;
    // A kept upload is the photo's own: no other render waits for it.
    let rebuilt = match &source {
        RenderSource::Kept(kept) if !interactive => kept
            .cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .and_then(|cache| rebuild_color_noise_ahead(cache, &request.adjustments)),
        _ => None,
    };
    let processor_lock = lock_processor(
        context,
        processor_slot,
        width,
        height,
        foreground_turn(caller_id, output_to_display),
    )?;
    #[cfg(feature = "performance-profiling")]
    qa_marks.mark("turn");
    let processor_state = processor_lock.as_ref().unwrap();
    let processor = &processor_state.processor;
    let region_frame = request.adjustments.region_frame;
    if output_to_display {
        let mut margin = processor
            .region_margin
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if region_frame.is_none_or(|f| !f.margin) {
            *margin = None;
        } else if margin
            .as_ref()
            .is_none_or(|m| m.frame != display_extent(0, 0, &request))
        {
            return Err(FRAME_SUPERSEDED.to_string());
        }
    }

    // CPU-readback jobs (thumbnails, exports) use a transient input. Otherwise
    // each saved thumbnail forces the next slider frame to re-upload its RAW
    // preview and rebuild every blur, even though the source did not change.
    let mut kept = None;
    let (base_image, transform_hash, uploaded, owned_masks) = match source {
        RenderSource::Image {
            image,
            transform_hash,
        } => (Some(image), transform_hash, None, None),
        RenderSource::Uploaded(UploadedImage(input, masks)) => {
            (None, input.transform_hash, Some(*input), masks)
        }
        RenderSource::Kept(source) => {
            kept = Some(source);
            (None, 0, None, None)
        }
    };
    let uploaded_masks = owned_masks
        .as_deref()
        .or_else(|| kept.and_then(|kept| kept.masks.as_deref()));
    let preuploaded = uploaded.is_some() || kept.is_some();
    let mut uploaded = uploaded;
    let step_blurs = measured.map(|source| {
        uploaded = Some(GpuImageCache::of_texture(
            context,
            source.texture,
            source.view,
            (width, height),
            transform_hash,
        ));
        source.blurs
    });
    let background_image_cache = Mutex::new(uploaded);
    let image_cache = if let Some(kept) = kept {
        &kept.cache
    } else if !preuploaded
        && (foreground_render(caller_id, output_to_display) || keeps_own_source(caller_id))
    {
        image_cache
    } else {
        &background_image_cache
    };
    let mut cache_lock = match image_cache.lock() {
        Ok(guard) => guard,
        Err(poisoned) => {
            log::warn!("GPU image cache lock was poisoned. Resetting to self-heal.");
            let mut guard = poisoned.into_inner();
            *guard = None;
            guard
        }
    };
    let mut needs_new_cache = false;

    if let Some(cache) = &*cache_lock {
        if !preuploaded && !cache.is_source(&context.device, transform_hash, width, height) {
            needs_new_cache = true;
        }
    } else {
        needs_new_cache = true;
    }

    let mut spare = None;
    if needs_new_cache {
        let mut old_cache = cache_lock.take();
        let older = old_cache.as_mut().and_then(|old| old.spare.take());
        let settled = |source: &GpuImageCache| source.region.as_ref().is_some_and(|r| r.settled);
        // A settled region's source stays beside its drag's, and nothing of
        // another place beside a new settled region's.
        let drag = regions_kept() && source_region.is_some_and(|r| !r.settled);
        let found = older
            .as_ref()
            .is_some_and(|o| o.is_source(&context.device, transform_hash, width, height));
        let leaves_all = source_region.is_some_and(|r| r.settled) && !found;
        let keep = old_cache
            .filter(|old| {
                !preuploaded && !leaves_all && (old.worth_keeping() || (drag && settled(old)))
            })
            .map(Box::new);
        let (older, keep) = match (older, keep) {
            (Some(older), _) if drag && !found && settled(&older) => (None, Some(older)),
            other => other,
        };
        match older {
            // A drag's draft and its final frame alternate.
            Some(mut older) if older.is_source(&context.device, transform_hash, width, height) => {
                older.spare = keep;
                *cache_lock = Some(*older);
                needs_new_cache = false;
            }
            _ => spare = keep,
        }
    }

    if needs_new_cache {
        let base_image = base_image.ok_or("Missing source image for GPU upload.")?;

        let wait = wgpu::PollType::Wait {
            submission_index: None,
            timeout: Some(std::time::Duration::from_millis(500)),
        };
        let _ = poll(&context.device, wait);

        #[cfg(feature = "performance-profiling")]
        let upload_stage = crate::performance::PerformanceStage::new("gpu_texture_upload");
        let texture = match direct_window {
            Some(window) => {
                create_window_texture(device, queue, base_image, window, INPUT_UPLOAD_BAND_ROWS)?
            }
            None => create_input_texture(device, queue, base_image, INPUT_UPLOAD_BAND_ROWS)?,
        };
        let texture_view = texture.create_view(&Default::default());
        #[cfg(feature = "performance-profiling")]
        drop(upload_stage);

        *cache_lock = Some(GpuImageCache {
            spare,
            region: source_region.map(Box::new),
            ..GpuImageCache::of_texture(
                context,
                texture,
                texture_view,
                (width, height),
                transform_hash,
            )
        });
    }

    #[cfg(feature = "performance-profiling")]
    qa_marks.mark("upload");
    let cache = cache_lock.as_mut().unwrap();
    let adjustments = &mut request.adjustments;
    let prepare = || {
        prepare_color_noise(
            context,
            processor,
            cache,
            base_image,
            adjustments,
            interactive,
            rebuilt,
        )
    };
    // The pool's thread is outside this thread's error scopes.
    let chroma = if output_to_display {
        off_global_pool(prepare)?
    } else {
        off_global_pool(|| gpu_scoped(&context.device, prepare))??
    };
    #[cfg(feature = "performance-profiling")]
    qa_marks.mark("colour_noise");
    // Tone version 29's Whites/Blacks anchors (and tone version 30's guard
    // step), when the caller did not bring them: from the kept upload of a
    // whole photo (cached per recipe state), from a placed region's whole
    // photo, else the render fails rather than show Whites and Blacks
    // without their effect.
    if crate::tone_proxy::needs_proxy(&request.adjustments.uniforms) {
        let for_export = readback_shader == ReadbackShader::Export;
        match &placed {
            None => {
                processor.ensure_tone_proxy_cached(cache, &mut request.adjustments, for_export)?
            }
            Some(placed)
                if placed.image.dimensions() == (placed.photo_width, placed.photo_height) =>
            {
                let measures = processor.measure_tone_proxy_on_cpu_image(
                    &placed.image,
                    &request.adjustments,
                    for_export,
                )?;
                request.adjustments.uniforms.set_tone_proxy(measures);
            }
            // Without the whole photo a region renders tone version 30's
            // correction at its full strength (no guard step).
            Some(_) if !request.adjustments.uniforms.needs_whites_blacks_anchors() => {}
            Some(_) => {
                return Err("A region render with tone version 29's Whites or Blacks needs the photo's anchors.".to_string());
            }
        }
    }
    // Level 1 of the window's pyramid, placed in the photograph's.
    if let Some(placed) = &placed
        && chroma.is_some()
    {
        let level_window = &mut request.adjustments.uniforms.global.color_noise_window;
        let (x, y) = (placed.window.x / 2, placed.window.y / 2);
        *level_window = [
            x,
            y,
            x + level_window[2] - level_window[0],
            y + level_window[3] - level_window[1],
        ];
    }
    // Light flare's map reads the photograph: from its samples when the
    // caller brings the whole photograph's, else gathered from the region,
    // the rest without light.
    let placed_flare = placed
        .as_ref()
        .filter(|_| request.adjustments.global.flare_amount > 0.0)
        .map(|placed| {
            let texture = match whole_flare.as_deref() {
                Some(samples)
                    if (samples.photo_width, samples.photo_height)
                        == (placed.photo_width, placed.photo_height)
                        && samples.side == 2 * FLARE_MAP_SIZE =>
                {
                    create_flare_samples_texture(device, queue, &samples.texels)
                }
                _ => {
                    let origin = if direct_window.is_some() {
                        (0, 0)
                    } else {
                        (placed.window.x, placed.window.y)
                    };
                    let texels = gather_flare_samples(
                        &placed.image,
                        (placed.photo_width, placed.photo_height),
                        placed.real,
                        (placed.real.x - origin.0, placed.real.y - origin.1),
                    );
                    create_flare_samples_texture(device, queue, &texels)
                }
            };
            texture.create_view(&Default::default())
        });
    let (photo_width, photo_height, window) = match &placed {
        Some(placed) => (placed.photo_width, placed.photo_height, placed.window),
        None => (
            cache.width,
            cache.height,
            Roi {
                x: 0,
                y: 0,
                width: cache.width,
                height: cache.height,
            },
        ),
    };

    let skip_readback = output_to_display;
    let target = display_extent(photo_width, photo_height, &request);
    let display_targets =
        output_to_display.then(|| processor.display_targets(target.width, target.height));

    #[cfg(feature = "performance-profiling")]
    let run_stage = crate::performance::PerformanceStage::new("gpu_run");
    // A CPU readback's analytics read its own `analytics_output`.
    let readback_analytics = analytics_config.is_some()
        && !output_to_display
        && output_precision == RenderOutputPrecision::EightBit;
    let (mut rendered, out_w, out_h, out_x, out_y) = processor.render_window(
        &cache.texture_view,
        photo_width,
        photo_height,
        window,
        request,
        output_to_display,
        output_precision,
        readback_shader,
        chroma.as_ref().map(|(packed, energy)| (packed, energy)),
        placed_flare.as_ref(),
        uploaded_masks,
        &[],
        &mut [stream],
        readback_analytics,
        None,
        step_blurs.as_ref(),
    )?;
    #[cfg(feature = "performance-profiling")]
    {
        qa_marks.mark("passes");
        qa_marks.log(
            caller_id,
            output_to_display,
            [cache.width, cache.height],
            [out_x, out_y, out_w, out_h],
        );
    }
    #[cfg(test)]
    if let ReadbackShader::Checked(check) = readback_shader
        && check.inject.get()
        && check.specialised.get()
    {
        preview_recovery::inject_blocks(
            queue,
            display_targets.as_deref(),
            &mut rendered,
            out_w,
            out_h,
        );
    }
    if region_frame.is_some_and(|f| f.margin) {
        return Ok(DynamicImage::new_rgba8(0, 0));
    }
    let analytics_pixels = readback_analytics.then(|| rendered.pop()).flatten();
    let processed_pixels = rendered.remove(0);
    #[cfg(feature = "performance-profiling")]
    drop(run_stage);

    let mut final_encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("Final Passes Encoder"),
    });
    let mut submit_final_encoder = false;

    let mut async_readback_buffer: Option<wgpu::Buffer> = None;
    let mut async_padded_bpr: u32 = 0;

    let mut check = match readback_shader {
        ReadbackShader::Checked(check) if output_to_display && region_frame.is_none() => check
            .observation(
                analytics_config
                    .as_ref()
                    .is_some_and(|config| config.crop_edit),
            ),
        _ => None,
    };
    let mut reduced = None;
    if skip_readback
        && let Some(config) = &analytics_config
        && let Some(mode) = scope_reduce::Mode::of(config)
    {
        let reducer = processor
            .scope_reducer
            .get_or_init(|| scope_reduce::Reducer::new(device));
        let (buffer, pending) = reducer.encode(
            context,
            &mut final_encoder,
            &display_targets.as_ref().unwrap().analytics_texture,
            analytics_space,
            mode,
            config.interactive,
        );
        async_readback_buffer = Some(buffer);
        reduced = Some(pending);
        submit_final_encoder = true;
    } else if analytics_config.is_none()
        && placed.is_some()
        && let Some(observation) = &mut check
    {
        // A placed native frame's texture covers exactly the requested
        // region. Its separate scope job measures the whole photo.
        observation.region(target, photo_width, photo_height);
        let reducer = processor
            .scope_reducer
            .get_or_init(|| scope_reduce::Reducer::new(device));
        let (buffer, pending) = reducer.encode_counts(
            context,
            &mut final_encoder,
            &display_targets.as_ref().unwrap().analytics_texture,
            analytics_space,
            scope_reduce::Mode::Histogram,
            false,
        );
        async_readback_buffer = Some(buffer);
        reduced = Some(pending);
        submit_final_encoder = true;
    } else if analytics_config.is_some() && skip_readback {
        let unpadded_bytes_per_row = 4 * out_w;
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded_bytes_per_row = (unpadded_bytes_per_row + align - 1) & !(align - 1);
        let output_buffer_size = (padded_bytes_per_row * out_h) as u64;

        let output_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Async Analytics Readback Buffer"),
            size: output_buffer_size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        final_encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &display_targets.as_ref().unwrap().analytics_texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: out_x - target.x,
                    y: out_y - target.y,
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &output_buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_bytes_per_row),
                    rows_per_image: Some(out_h),
                },
            },
            wgpu::Extent3d {
                width: out_w,
                height: out_h,
                depth_or_array_layers: 1,
            },
        );

        async_readback_buffer = Some(output_buffer);
        async_padded_bpr = padded_bytes_per_row;
        submit_final_encoder = true;
    }

    // Whether this frame is bound to the display is decided before it is
    // copied to the output texture, and the display stays locked until it
    // is bound: the output texture of a frame size is reused and may be the
    // one shown, so a frame that is not bound (of a photograph left, ASPF2)
    // never writes it, and no request changes between the check and the bind.
    let mut display_guard =
        output_to_display.then(|| context.display.lock().unwrap_or_else(|e| e.into_inner()));
    let binds = display_guard
        .as_ref()
        .and_then(|guard| guard.as_ref())
        // A frame of a photograph left, finished after the next one was
        // asked for (its still shown or not), is not presented: the frame
        // shown stays, pixels included.
        .is_some_and(|display| {
            display.shows_frame_of(
                display_identity
                    .as_ref()
                    .map(|identity| identity.path.as_str()),
            )
        });

    if binds {
        final_encoder.copy_texture_to_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &display_targets.as_ref().unwrap().working_texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: out_x - target.x,
                    y: out_y - target.y,
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyTextureInfo {
                texture: &display_targets.as_ref().unwrap().output_texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: out_x - target.x,
                    y: out_y - target.y,
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::Extent3d {
                width: out_w,
                height: out_h,
                depth_or_array_layers: 1,
            },
        );
        submit_final_encoder = true;
    }

    if submit_final_encoder {
        // The display is locked: waiting here would hold up its next draw.
        gpu_submit::submit_at_once(
            device,
            queue,
            "render finish",
            0,
            Some(final_encoder.finish()),
        );
    }

    #[cfg(feature = "performance-profiling")]
    if output_to_display {
        let counters = device.get_internal_counters().hal;
        log::info!(
            "[PERF] {}",
            serde_json::json!({
                "stage": "gpu_resources", "textures": counters.textures.read(),
                "buffers": counters.buffers.read(), "texture_views": counters.texture_views.read(),
                "bind_groups": counters.bind_groups.read(),
                "compute_pipelines": counters.compute_pipelines.read(),
                "new_source": needs_new_cache, "width": width, "height": height
            })
        );
    }

    let mut bound_uncropped = None;
    let mut bound_path: Option<String> = None;
    if binds && let Some(display) = display_guard.as_mut().and_then(|guard| guard.as_mut()) {
        display.latest_transform.image_size = [photo_width as f32, photo_height as f32];
        let targets = display_targets.as_ref().unwrap();
        display.latest_transform.texture_size = [targets.width as f32, targets.height as f32];
        let overlay_view = display.prepare_overlay(device, queue, photo_width, photo_height);
        // Keep only the last complete view with matching path and framing.
        // A compact texture must never become a whole multi-view cell, nor
        // may it overwrite a same-size texture serving as its backdrop.
        if display.frame_path.as_deref() != display_identity.as_ref().map(|id| id.path.as_str())
            || display.frame_split_key != display.next_frame_split_key
            || display.frame_uncropped != display.next_frame_uncropped
            || display
                .frame_texture
                .as_ref()
                .is_some_and(|(texture, w, h)| {
                    texture == &targets.output_texture
                        || u64::from(*w) * u64::from(*h) * 4 > SPARE_SOURCE_MAX_BYTES
                })
        {
            display.frame_texture = None;
        }
        let backdrop = display
            .frame_texture
            .as_ref()
            .filter(|_| placed.is_some())
            .map(|(texture, _, _)| texture.create_view(&Default::default()));
        display.latest_transform.region = if placed.is_some() {
            [
                target.x as f32,
                target.y as f32,
                1.0,
                if backdrop.is_some() { 1.0 } else { 0.0 },
            ]
        } else {
            [0.0; 4]
        };
        display.latest_transform.region_shown = [
            (out_x - target.x) as f32,
            (out_y - target.y) as f32,
            out_w as f32,
            out_h as f32,
        ];
        display.present_frame_geometry(
            display_identity
                .as_ref()
                .map(|identity| identity.path.as_str()),
        );

        queue.write_buffer(
            &display.transform_buffer,
            0,
            bytemuck::bytes_of(&display.latest_transform),
        );

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            layout: &display.bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: display.transform_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(
                        &display_targets.as_ref().unwrap().output_texture_view,
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&display.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&overlay_view),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(
                        backdrop.as_ref().unwrap_or(&display.empty_overlay_view),
                    ),
                },
            ],
            label: None,
        });
        display.current_bind_group = Some(bind_group);
        display.frame_path = display_identity
            .as_ref()
            .map(|identity| identity.path.clone());
        // Its developed frame is in: the still no longer holds.
        display.still_of = None;
        if (out_w, out_h) == (photo_width, photo_height) {
            display.frame_texture =
                Some((targets.output_texture.clone(), photo_width, photo_height));
        }
        display.frame_serial += 1;
        #[cfg(feature = "performance-profiling")]
        log::info!(
            "[PERF] {}",
            serde_json::json!({
                "stage": "display_frame_bound", "frame": display.frame_serial,
                // Whether the frame is of the photograph asked for last
                // (None: none asked for, or a frame of no known photograph).
                "of_asked": display
                    .asked_for
                    .as_deref()
                    .zip(display.frame_path.as_deref())
                    .map(|(asked, frame)| asked == frame),
                "epoch_ms": crate::performance::epoch_ms()
            })
        );
        display.render(device, queue);
        bound_uncropped = Some(display.frame_uncropped);
        bound_path = display.frame_path.clone();
        *processor
            .display_frame
            .lock()
            .unwrap_or_else(|error| error.into_inner()) =
            display_identity.map(|identity| DisplayFrame {
                identity,
                region: placed.as_ref().map(|_| (photo_width, photo_height)),
                roi: Roi {
                    x: out_x,
                    y: out_y,
                    width: out_w,
                    height: out_h,
                },
                texture: target,
            });
        if region_frame.is_some() {
            *processor
                .region_margin
                .lock()
                .unwrap_or_else(|error| error.into_inner()) = Some(RegionMargin {
                serial: display.frame_serial,
                frame: target,
                targets: Arc::clone(targets),
            });
        }
    }
    drop(display_guard);

    if let Some(buffer) = async_readback_buffer {
        let worker = processor.analytics_readback.get_or_init(|| {
            let device = Arc::clone(&context.device);
            start_latest_job_worker(move |job| complete_analytics_readback(&device, job))
        });
        worker.send(AnalyticsReadbackJob {
            check,
            reduced,
            buffer,
            width: out_w,
            height: out_h,
            padded_bytes_per_row: async_padded_bpr,
            analytics: analytics_config,
            space: analytics_space,
            proof_space: analytics_proof_space,
            proof_warning: analytics_proof_warning,
        });
    } else if let Some(analytics) = analytics_config {
        if let Some(RenderedPixels::U8(pixels)) = analytics_pixels {
            send_analytics(
                analytics,
                analytics_space,
                analytics_proof_space,
                analytics_proof_warning,
                out_w,
                out_h,
                pixels,
            );
        } else {
            log::warn!("Skipping analytics for a high-precision CPU readback");
        }
    }

    // The second window shows the photograph's whole frame (not a zoomed
    // drag's region) from this texture too.
    if let (Some(uncropped), Some(listener), Some(targets)) =
        (bound_uncropped, LIVE_FRAME.get(), display_targets.as_ref())
        && (out_x, out_y, out_w, out_h) == (0, 0, photo_width, photo_height)
    {
        listener(
            context,
            &LiveFrame {
                path: bound_path.as_deref(),
                texture: &targets.output_texture,
                width,
                height,
                uncropped,
                tool_view,
            },
        );
    }

    if skip_readback {
        let duration = start_time.elapsed();
        let fps = 1.0 / duration.as_secs_f64();
        log::info!(
            "[{}] {}x{} native WGPU display updated in {:?} ({:.2} FPS)",
            caller_id,
            width,
            height,
            duration,
            fps
        );
        return Ok(DynamicImage::new_rgba8(0, 0));
    }

    let duration = start_time.elapsed();
    let fps = 1.0 / duration.as_secs_f64();
    log::info!(
        "[{}] {}x{} processed (ROI: {}x{}) on GPU in {:?} ({:.2} FPS)",
        caller_id,
        width,
        height,
        out_w,
        out_h,
        duration,
        fps
    );

    if streamed {
        return Ok(DynamicImage::new_rgba8(0, 0));
    }
    rendered_image(processed_pixels, out_w, out_h)
}

/// Hands a whole RGBA render to `stream` as one band.
fn stream_whole_image(image: &DynamicImage, stream: RowStream<'_>) -> Result<(), String> {
    let (width, rows) = image.dimensions();
    let pixels = match image {
        DynamicImage::ImageRgba8(image) => BandPixels::U8(image.as_raw()),
        DynamicImage::ImageRgba16(image) => BandPixels::U16(image.as_raw()),
        _ => return Err("An export render is not RGBA.".to_string()),
    };
    stream(RowBand {
        first_row: 0,
        width,
        rows,
        pixels,
    })
}

fn rendered_image(pixels: RenderedPixels, width: u32, height: u32) -> Result<DynamicImage, String> {
    match pixels {
        RenderedPixels::U8(pixels) => {
            let img_buf = ImageBuffer::<Rgba<u8>, Vec<u8>>::from_raw(width, height, pixels)
                .ok_or("Failed to create 8-bit image buffer from GPU data")?;
            Ok(DynamicImage::ImageRgba8(img_buf))
        }
        RenderedPixels::U16(pixels) => {
            let img_buf = ImageBuffer::<Rgba<u16>, Vec<u16>>::from_raw(width, height, pixels)
                .ok_or("Failed to create 16-bit image buffer from GPU data")?;
            Ok(DynamicImage::ImageRgba16(img_buf))
        }
    }
}

#[cfg(test)]
mod display_geometry_tests {
    use super::{DisplayGeometry, primary_placement_of, split_shows};

    #[test]
    fn the_split_shows_only_beside_frames_of_its_framing() {
        assert!(split_shows(Some(400.0), false, Some(7), 7));
        // No divider, the crop-editing frame, no before or another framing.
        assert!(!split_shows(None, false, Some(7), 7));
        assert!(!split_shows(Some(400.0), true, Some(7), 7));
        assert!(!split_shows(Some(400.0), false, None, 7));
        assert!(!split_shows(Some(400.0), false, Some(7), 8));
    }

    #[test]
    fn crop_editing_frames_use_the_crop_box_and_angle() {
        let geometry = DisplayGeometry {
            rect: [10.0, 20.0, 300.0, 200.0],
            crop_rect: [0.0, 0.0, 400.0, 300.0],
            crop_rotation: 0.1,
            crop_selection: None,
        };
        assert_eq!(
            geometry.placement(false),
            ([10.0, 20.0, 300.0, 200.0], 0.0, [0.0; 4])
        );
        assert_eq!(
            geometry.placement(true),
            ([0.0, 0.0, 400.0, 300.0], 0.1, [0.0, 0.0, 400.0, 300.0])
        );
    }

    #[test]
    fn a_stand_in_goes_where_the_frame_shows_the_developed_photograph() {
        let geometry = DisplayGeometry {
            rect: [10.0, 20.0, 300.0, 200.0],
            crop_rect: [0.0, 0.0, 400.0, 300.0],
            crop_rotation: 0.1,
            crop_selection: Some([50.0, 40.0, 200.0, 150.0]),
        };
        let rect = |uncropped| primary_placement_of(&geometry, uncropped).map(|p| p.rect);
        assert_eq!(rect(false), Some([10.0, 20.0, 300.0, 200.0]));
        // Cropping (G74 DVL6): the selection, where the cropped photograph
        // is, not the uncropped frame's box.
        assert_eq!(rect(true), Some([50.0, 40.0, 200.0, 150.0]));
        // A stand-in follows the kind of place it was put at.
        let selection = primary_placement_of(&geometry, true).unwrap();
        let moved = DisplayGeometry {
            crop_selection: Some([60.0, 40.0, 190.0, 150.0]),
            ..geometry
        };
        assert_eq!(
            selection.on(&moved).map(|p| p.rect),
            Some([60.0, 40.0, 190.0, 150.0])
        );
        assert_eq!(
            primary_placement_of(&geometry, false)
                .unwrap()
                .on(&moved)
                .map(|p| p.rect),
            Some([10.0, 20.0, 300.0, 200.0])
        );
        let empty = DisplayGeometry {
            rect: [0.0; 4],
            crop_selection: None,
            ..geometry
        };
        assert_eq!(primary_placement_of(&empty, false), None);
        assert_eq!(primary_placement_of(&empty, true), None);
    }

    use super::{DisplayPlacement, fit_placement, missed_draw_reason, split_x_resized};

    #[test]
    fn the_split_divider_stays_on_the_same_photo_point_when_refitted() {
        let old = [100.0, 0.0, 1800.0, 1200.0];
        let new = [42.0, 0.0, 2946.0, 1964.0];
        // A third across the photograph before and after.
        let x = split_x_resized(100.0 + 600.0, old, new);
        assert!((x - (42.0 + 982.0)).abs() < 1e-3);
        // Not refitted (panels beside, zoomed, multi view): unchanged.
        assert_eq!(split_x_resized(700.0, old, old), 700.0);
    }

    fn placement(viewport: Option<[f32; 4]>, rect: [f32; 4]) -> DisplayPlacement {
        DisplayPlacement {
            window: [2000.0, 1200.0],
            clip: [-4.0, -4.0, 2008.0, 1208.0],
            viewport,
            geometry: DisplayGeometry {
                rect,
                crop_rect: rect,
                crop_rotation: 0.0,
                crop_selection: None,
            },
        }
    }

    #[test]
    fn a_draw_the_hidden_window_refused_is_kept_for_a_redraw() {
        // FSZ2: during macOS's full screen animation the window counts as
        // occluded and wgpu gives no drawable; the last placement (Fit for
        // the new size) must be drawn again once the window is visible, not
        // dropped, or the photograph stays at the full screen size.
        use wgpu::CurrentSurfaceTexture as Acquired;
        assert_eq!(missed_draw_reason(&Acquired::Occluded), Some("occluded"));
        assert_eq!(missed_draw_reason(&Acquired::Timeout), Some("timeout"));
        assert_eq!(
            missed_draw_reason(&Acquired::Validation),
            Some("validation")
        );
        // Configured again and drawn on the spot: nothing to repeat.
        assert_eq!(missed_draw_reason(&Acquired::Outdated), None);
        assert_eq!(missed_draw_reason(&Acquired::Lost), None);
    }

    #[test]
    fn a_viewer_filling_the_window_refits_the_photo_on_resize() {
        // A 3:2 photograph fitted in a 2000 × 1200 window, then full screen.
        let before = placement(
            Some([0.0, 0.0, 2000.0, 1200.0]),
            [100.0, 0.0, 1800.0, 1200.0],
        );
        let after = before.resized(3024, 1964, false);
        assert_eq!(after.window, [3024.0, 1964.0]);
        assert_eq!(after.viewport, Some([0.0, 0.0, 3024.0, 1964.0]));
        assert_eq!(after.clip, [-4.0, -4.0, 3032.0, 1972.0]);
        let [x, y, w, h] = after.geometry.rect;
        assert!((w / h - 1.5).abs() < 1e-4, "keeps the aspect ratio");
        // The screen is wider than 3:2: full height, centred across.
        assert_eq!((y, h), (0.0, 1964.0));
        assert!((x - (3024.0 - w) / 2.0).abs() < 1e-3, "centred");
        assert_eq!(after.geometry.crop_rect, after.geometry.rect);
    }

    #[test]
    fn otherwise_a_resize_keeps_the_photos_pixels() {
        // A viewer beside panels, a zoomed view (no viewport) and a crop
        // editing frame: only the window size changes, nothing is stretched.
        let rect = [300.0, 80.0, 1200.0, 800.0];
        for (viewport, uncropped) in [
            (Some([280.0, 60.0, 1400.0, 1000.0]), false),
            (None, false),
            (Some([0.0, 0.0, 2000.0, 1200.0]), true),
        ] {
            let before = placement(viewport, rect);
            assert_eq!(
                before.resized(3024, 1964, uncropped),
                DisplayPlacement {
                    window: [3024.0, 1964.0],
                    ..before
                }
            );
        }
    }

    #[test]
    fn a_frame_is_never_stretched_into_another_photos_placement() {
        use super::unstretched_rect;
        // The webview placed a landscape photograph (3:2) at fit while the
        // portrait frame (2:3) of the photograph left is still bound (ASPF1).
        let viewer = [40.0, 30.0, 1800.0, 1200.0];
        let landscape = fit_placement(viewer, 6000.0, 4000.0);
        let portrait = [1280.0, 1920.0];
        // At fit: the frame is fitted to the viewer as its own placement.
        assert_eq!(
            unstretched_rect(landscape, portrait, Some(viewer)),
            Some(fit_placement(viewer, 1280.0, 1920.0))
        );
        // Zoomed (no viewport): contained and centred in the placement.
        let zoomed = [-500.0, -300.0, 3600.0, 2400.0];
        let rect = unstretched_rect(zoomed, portrait, None).unwrap();
        assert!(
            (rect[2] / rect[3] - 1280.0 / 1920.0).abs() < 1e-4,
            "keeps the frame's shape"
        );
        assert_eq!(rect[3], 2400.0);
        assert!((rect[0] + rect[2] / 2.0 - 1300.0).abs() < 1e-3, "centred");
        // And the reverse: a landscape frame in a portrait placement.
        let portrait_rect = fit_placement(viewer, 4000.0, 6000.0);
        let rect = unstretched_rect(portrait_rect, [1920.0, 1280.0], Some(viewer)).unwrap();
        assert_eq!(rect, fit_placement(viewer, 1920.0, 1280.0));
    }

    #[test]
    fn a_waiting_placement_is_taken_only_by_its_own_photos_frame() {
        use super::pending_taken_by;
        // Stepped from a landscape to a portrait: a late landscape frame
        // keeps its own placement, the portrait's first frame takes it.
        assert!(!pending_taken_by(
            Some("/b/portrait.raf"),
            Some("/a/landscape.raf")
        ));
        assert!(pending_taken_by(
            Some("/b/portrait.raf"),
            Some("/b/portrait.raf")
        ));
        // A placement or frame of no known photograph: as before.
        assert!(pending_taken_by(None, Some("/a/landscape.raf")));
        assert!(pending_taken_by(Some("/b/portrait.raf"), None));
    }

    #[test]
    fn a_frame_of_the_placements_shape_is_drawn_where_it_was_placed() {
        use super::unstretched_rect;
        // Same shape, rounded frame sizes, a tiny crop and a hidden frame.
        let viewer = [40.0, 30.0, 1800.0, 1200.0];
        let rect = fit_placement(viewer, 6000.0, 4001.0);
        assert_eq!(unstretched_rect(rect, [1920.0, 1280.0], Some(viewer)), None);
        assert_eq!(
            unstretched_rect([0.0, 0.0, 31.0, 20.0], [30.0, 20.0], None),
            None
        );
        assert_eq!(
            unstretched_rect([-999_999.0, -999_999.0, 1.0, 1.0], [1920.0, 1280.0], None),
            None
        );
        assert_eq!(unstretched_rect(rect, [0.0, 0.0], Some(viewer)), None);
        // Two panoramas of different crops: 20 px short on the 300 px side
        // is a different shape (about 7 %), though under 2 % of the long side.
        let wide = unstretched_rect([0.0, 100.0, 1200.0, 300.0], [1200.0, 280.0], None).unwrap();
        assert_eq!(wide, [0.0, 110.0, 1200.0, 280.0]);
    }

    #[test]
    fn fit_contains_and_centres() {
        assert_eq!(
            fit_placement([10.0, 20.0, 400.0, 200.0], 300.0, 300.0),
            [110.0, 20.0, 200.0, 200.0]
        );
    }
}

#[cfg(test)]
mod film_grain_tile_layout_tests {
    use rawtonic_engine::film_grain::{LEVELS, grain_tile, mip_sides};

    #[test]
    fn every_level_pair_holds_the_engines_halves() {
        // The shader's `film_mip_offset` and `film_texel` index into the
        // planes; each word must hold the halves the engine's tile has for
        // levels k0 and k0 + 1 (zero for the empty level k0 = -1).
        let engine = grain_tile();
        let pairs = super::level_pairs(&engine);
        assert_eq!(pairs.len(), engine.len() * 2);
        let half = |word: u32, level: usize| (word >> (16 * (level % 2))) & 0xffff;
        let mut texels_before = 0;
        for (j, side) in mip_sides().into_iter().enumerate() {
            // The shader's closed form of the texels before mip j.
            assert_eq!(texels_before, 0x55555 - (0x55555 >> (2 * j)));
            let planes = texels_before * LEVELS;
            for t in 0..side * side {
                let texel = &engine[(texels_before + t) * (LEVELS / 2)..][..LEVELS / 2];
                for k0 in -1..LEVELS as i32 - 1 {
                    let k1 = (k0 + 1) as usize;
                    let lower = if k0 < 0 {
                        0
                    } else {
                        half(texel[k0 as usize / 2], k0 as usize)
                    };
                    let word = pairs[planes + k1 * side * side + t];
                    assert_eq!(word, lower | (half(texel[k1 / 2], k1) << 16));
                }
            }
            texels_before += side * side;
        }
        assert_eq!(texels_before * LEVELS, pairs.len());
    }
}

#[cfg(test)]
mod film_grain_tile_pool_tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex, mpsc};
    use std::time::Duration;

    #[test]
    fn the_film_grain_tile_builds_while_the_global_pool_waits_for_the_processor() {
        // Every global pool worker waits for a lock the caller holds, as
        // thumbnail regeneration waits for the processor during the first
        // film grain render.
        let processor = Arc::new(Mutex::new(()));
        let held = processor.lock().unwrap();
        let waiting = Arc::new(AtomicUsize::new(0));
        let workers = rayon::current_num_threads();
        for _ in 0..workers {
            let (processor, waiting) = (processor.clone(), waiting.clone());
            rayon::spawn(move || {
                waiting.fetch_add(1, Ordering::SeqCst);
                drop(processor.lock().unwrap());
            });
        }
        while waiting.load(Ordering::SeqCst) < workers {
            std::thread::sleep(Duration::from_millis(5));
        }
        let (done, built) = mpsc::channel();
        std::thread::spawn(move || done.send(super::film_grain_tile_data(false).len()).unwrap());
        let len = built.recv_timeout(Duration::from_secs(300));
        drop(held);
        assert!(
            len.is_ok_and(|len| len > 0),
            "the tile waited for the global pool"
        );
    }
}

#[cfg(test)]
mod hlsl_tests {
    use super::*;
    use crate::display_variant_ir::tests::hlsl_redefinitions;

    #[test]
    fn display_variants_define_each_hlsl_helper_once() {
        let source = include_str!("shaders/shader.wgsl");
        let high = high_precision_shader_source(source).replace(
            "override HIGH_PRECISION_OUTPUT: u32 = 0u;",
            "override HIGH_PRECISION_OUTPUT: u32 = 1u;",
        );
        let shaders = [
            ("plain", DisplayShader::new(source)),
            ("passes", DisplayShader::with_passes(source, false)),
            ("passes+split", DisplayShader::with_passes(source, true)),
            ("high+split", DisplayShader::with_passes(&high, true)),
        ];
        let mut failures = Vec::new();
        for (name, shader) in &shaders {
            for features in [
                4113usize,
                1030746175,
                1073741823,
                0,
                1,
                0x3fff_ffff,
                0xffff_ffff,
                0x1_ffff_ffff,
                0x3_ffff_ffff,
            ] {
                let constants = [
                    &variant_constants(features, true, true, false, false)[..],
                    &display_effect_constants(features)[..],
                ]
                .concat();
                let module = shader.variant_module(&constants).unwrap();
                let twice = hlsl_redefinitions(&module);
                if !twice.is_empty() {
                    failures.push(format!("{name} {features}: {twice:?}"));
                }
            }
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }

    #[test]
    fn every_shader_defines_each_hlsl_helper_once() {
        let source = include_str!("shaders/shader.wgsl");
        let mut sources: Vec<(String, String)> = vec![
            ("shader".into(), source.into()),
            ("high".into(), high_precision_shader_source(source)),
            ("display".into(), display_shader_source(source)),
        ];
        for features in [0usize, 4113, 1030746175, 1073741823] {
            sources.push((
                format!("export {features}"),
                export_shader_source(source, features),
            ));
        }
        for entry in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/src/shaders")).unwrap()
        {
            let path = entry.unwrap().path();
            sources.push((
                path.display().to_string(),
                std::fs::read_to_string(&path).unwrap(),
            ));
        }
        let mut failures = Vec::new();
        for (name, text) in &sources {
            match naga::front::wgsl::parse_str(text) {
                Ok(module) => {
                    let twice = hlsl_redefinitions(&module);
                    if !twice.is_empty() {
                        failures.push(format!("{name}: {twice:?}"));
                    }
                }
                Err(e) => eprintln!("skip {name}: {}", e.message()),
            }
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }
}

#[cfg(test)]
mod mask_upload_pool_tests {
    use super::*;
    use std::sync::{Mutex, mpsc};
    use std::time::Duration;

    const TILES: usize = 200;

    /// Runs `batch` with a tile that holds the processor while its 16-bit
    /// mask is converted. A worker that takes up the next tile meanwhile
    /// waits for the lock it holds, or one waiting for its work holds:
    /// `batch` never ends (a gradient pasted onto a series, COPYTILE1).
    fn ends(batch: impl FnOnce(&rayon::ThreadPool, &(dyn Fn() + Sync)) + Send + 'static) {
        let (done, ended) = mpsc::channel();
        std::thread::spawn(move || {
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(4)
                .build()
                .unwrap();
            let mask = MaskBitmap::from_coverage(1024, 1024, &vec![0.4; 1024 * 1024]);
            let processor = Mutex::new(());
            batch(&pool, &|| {
                let _held = processor.lock().unwrap();
                assert_eq!(mask_halves(&mask, 0..1024 * 1024).len(), 1024 * 1024);
            });
            let _ = done.send(());
        });
        assert!(
            ended.recv_timeout(Duration::from_secs(60)).is_ok(),
            "a tile took up another one while it held the processor"
        );
    }

    #[test]
    fn tiles_of_a_batch_upload_their_masks() {
        ends(|pool, tile| pool.install(|| (0..TILES).into_par_iter().for_each(|_| tile())));
    }

    #[test]
    fn tiles_taken_up_as_they_come_upload_their_masks() {
        ends(|pool, tile| {
            pool.in_place_scope(|scope| (0..TILES).for_each(|_| scope.spawn(|_| tile())));
        });
    }
}
