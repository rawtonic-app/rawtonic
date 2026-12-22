//! The anchors of tone version 29's Whites and Blacks (engine
//! `whites_blacks`): `H` and `T`, the mean L* of the brightest 2 % and the
//! darkest 0.1 % of the photo rendered with Whites and Blacks at 0.
//!
//! Preview and export measure them the same way: the whole linear source
//! area-downsampled to a fixed 768 px long edge (the study's preview size,
//! notes: benchmark-results/whites1cn3-2026-12-19), rendered by the export
//! shader with the photo's sliders but Whites, Blacks, the layers and the
//! pixel-scale detail steps off (`WHITES_BLACKS_PROBE`), read back as exact
//! f32 luminances. A region or tile of the photo never measures its own
//! part. The downsampled input and the anchors per recipe state before
//! Whites and Blacks are cached, so dragging Whites, Blacks or any later
//! control does not measure again.
//!
//! Tone version 30's guard step (engine `highlights_shadows_guard`) is
//! measured on a second proxy, the source area-downsampled to a 1200 px
//! long edge (the study's render size, notes:
//! benchmark-results/hlsh5-2026-12-20): two renders of the edit with the
//! layers and the pixel-scale detail steps off (`HLSH_GUARD_PROBE`) give
//! its display colour before the correction, its default L* and the
//! correction per pixel, from which the CPU picks the step. It belongs to
//! the whole edit (Whites and Blacks included) and is cached by
//! [`guard_key`].
//!
//! Derived from WHITES1B's tone proxy (`648ca91d2`, 512 px quantiles).

use crate::gpu_processing::GpuContext;
use crate::image_processing::{
    AllAdjustments, HLSH_GUARD_PROBE, PreparedAdjustments, ToneProxyMeasures, WHITES_BLACKS_PROBE,
};
use bytemuck::{Pod, Zeroable};
use image::{DynamicImage, GenericImageView, Rgb32FImage};
use rawtonic_engine::highlights_shadows_guard::GuardProxy;
use rawtonic_rawdecode::gpu_submit;
use rayon::prelude::*;
use std::hash::{Hash, Hasher};

/// Fixed long edge (pixels) of the area-downsampled proxy.
pub const LONG_EDGE: u32 = 768;

/// Cached `(recipe key, anchors)` entries per source.
const MAX_CACHE_ENTRIES: usize = 8;

/// Fixed long edge (pixels) of tone version 30's guard proxy.
pub const GUARD_LONG_EDGE: u32 = 1200;

/// The proxy's size for a `width` × `height` source (never upscaled).
pub fn dims(width: u32, height: u32) -> (u32, u32) {
    dims_to(width, height, LONG_EDGE)
}

/// A `width` × `height` source's size at most `long_edge` long (never
/// upscaled).
pub fn dims_to(width: u32, height: u32, long_edge: u32) -> (u32, u32) {
    let long = width.max(height);
    if long <= long_edge {
        return (width.max(1), height.max(1));
    }
    let scale = f64::from(long_edge) / f64::from(long);
    (
        ((f64::from(width) * scale).round() as u32).max(1),
        ((f64::from(height) * scale).round() as u32).max(1),
    )
}

/// Whether `adjustments` uses tone version 29's Whites or Blacks or tone
/// version 30's Highlights or Shadows and their measures are not set yet
/// (`AllAdjustments::needs_tone_proxy`).
pub fn needs_proxy(adjustments: &AllAdjustments) -> bool {
    adjustments.needs_tone_proxy()
}

/// The proxy render's adjustments: the photo's own with Whites and Blacks
/// at 0, no layers, the pixel-scale detail steps (sharpening, noise
/// reduction, chromatic aberration, defringe, moiré, grain), everything
/// after the tone map and the output mapping off, `WHITES_BLACKS_PROBE` as
/// output.
pub fn build_proxy_adjustments(adjustments: &PreparedAdjustments) -> PreparedAdjustments {
    let mut proxy = adjustments.clone();
    proxy.photo_placement = None;
    proxy.flare_samples = None;
    proxy.color_noise_measurement = None;
    proxy.drag_effects = Default::default();
    let u = &mut *proxy.uniforms;
    u.mask_count = 0;
    u.whites_blacks = [0.0; 4];
    u.highlights_shadows = [0.0; 4];
    u.whites_blacks_table = Default::default();
    let g = &mut u.global;
    g.whites = 0.0;
    g.blacks = 0.0;
    g.brightness = 0.0;
    g.sharpness = 0.0;
    g.luma_noise_reduction = 0.0;
    g.color_noise_reduction = 0.0;
    g.color_noise = [0.0; 4];
    g.luma_noise_profile = [[0.0; 4]; 2];
    g.chromatic_aberration_red_cyan = 0.0;
    g.chromatic_aberration_blue_yellow = 0.0;
    g.defringe = [[0.0; 4]; 2];
    g.moire = [0.0; 4];
    g.grain_amount = 0.0;
    g.vignette_amount = 0.0;
    g.show_clipping = 0;
    g.detail_scale = 0.0;
    g.has_lut = 0;
    g.bw_enabled = 0;
    g.grading_active = 0;
    g.bw_toning_active = 0;
    g.color_range_count = [0; 4];
    g.levels_active = [0; 4];
    g.region_curve_active = [0; 4];
    g.luma_curve_count = 0;
    g.red_curve_count = 0;
    g.green_curve_count = 0;
    g.blue_curve_count = 0;
    g.luminance_curve_count = 0;
    g.output_space = [0, 0, 0, WHITES_BLACKS_PROBE];
    proxy
}

/// The cache key of a proxy render: every uniform it reads.
pub fn proxy_key(proxy: &PreparedAdjustments) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    bytemuck::bytes_of(&proxy.uniforms.global).hash(&mut hasher);
    bytemuck::bytes_of(&proxy.uniforms.highlights_shadows).hash(&mut hasher);
    proxy.whole_blur_radius.hash(&mut hasher);
    proxy.specialized_export.hash(&mut hasher);
    hasher.finish()
}

/// `H` and `T` from a `WHITES_BLACKS_PROBE` readback (16-bit RGBA: the
/// luminance's f32 bits, low half in red, high half in green).
pub fn anchors_from_u16_rgba(pixels: &[u16]) -> Option<(f64, f64)> {
    let lumas: Vec<f32> = pixels
        .as_chunks::<4>()
        .0
        .iter()
        .map(|px| f32::from_bits(u32::from(px[0]) | (u32::from(px[1]) << 16)))
        .collect();
    rawtonic_engine::whites_blacks::anchors(&lumas)
}

/// Whether `adjustments` needs tone version 30's guard step (lowered
/// Highlights with a raised Exposure or another white balance) and it is not
/// set yet (`AllAdjustments::needs_highlights_shadows_guard`).
pub fn needs_guard(adjustments: &AllAdjustments) -> bool {
    adjustments.needs_highlights_shadows_guard()
}

/// Highlights −100 and Shadows +100 in the renderer's units (slider / 120).
const GUARD_SLIDER_REACH: f32 = 100.0 / 120.0;

/// The guard probe's adjustments (`probe_pass` 0 or 1, shader
/// `hlsh_v30_probe_pixel`): the edit's own, Whites and Blacks and their
/// tables included, without the layers (their lowered Highlights and raised
/// Shadows folded into the photo's), the pixel-scale detail steps
/// (sharpening, noise reduction, chromatic aberration, defringe, moiré,
/// grain), the look table, the clipping view and the guard step.
pub fn build_guard_adjustments(
    adjustments: &PreparedAdjustments,
    probe_pass: u32,
) -> PreparedAdjustments {
    let mut probe = adjustments.clone();
    probe.photo_placement = None;
    probe.flare_samples = None;
    probe.color_noise_measurement = None;
    probe.drag_effects = Default::default();
    let u = &mut *probe.uniforms;
    // The proxy has no masks: a layer's lowered Highlights or raised Shadows
    // count as if on the whole photo at the layer's opacity, the most any
    // pixel gets of it (the strongest layer's on top of the photo's own),
    // and a layer at 0 % changes nothing. An approximation: where layers
    // overlap, the renderer adds their sliders, so there a pixel can get
    // more than the guard judged and the guard's limits may not hold.
    let layers = &u.mask_adjustments[..(u.mask_count as usize).min(u.mask_adjustments.len())];
    let opacity = |i: usize| adjustments.layer_opacity.as_ref().map_or(1.0, |o| o[i]);
    let lowest = layers
        .iter()
        .enumerate()
        .map(|(i, m)| m.highlights * opacity(i))
        .fold(0.0f32, f32::min);
    let highest = layers
        .iter()
        .enumerate()
        .map(|(i, m)| m.shadows * opacity(i))
        .fold(0.0f32, f32::max);
    u.global.highlights = (u.global.highlights + lowest).max(-GUARD_SLIDER_REACH);
    u.global.shadows = (u.global.shadows + highest).min(GUARD_SLIDER_REACH);
    u.mask_count = 0;
    u.highlights_shadows = [0.0; 4];
    let g = &mut u.global;
    g.sharpness = 0.0;
    g.luma_noise_reduction = 0.0;
    g.color_noise_reduction = 0.0;
    g.color_noise = [0.0; 4];
    g.luma_noise_profile = [[0.0; 4]; 2];
    g.chromatic_aberration_red_cyan = 0.0;
    g.chromatic_aberration_blue_yellow = 0.0;
    g.defringe = [[0.0; 4]; 2];
    g.moire = [0.0; 4];
    g.grain_amount = 0.0;
    g.show_clipping = 0;
    g.detail_scale = 0.0;
    g.has_lut = 0;
    g.output_space = [0, 0, probe_pass, HLSH_GUARD_PROBE];
    probe
}

/// The cache key of the guard step: every uniform its probe reads (the
/// Whites/Blacks anchors and tables come from the global sliders).
pub fn guard_key(adjustments: &PreparedAdjustments) -> u64 {
    let probe = build_guard_adjustments(adjustments, 0);
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    bytemuck::bytes_of(&probe.uniforms.global).hash(&mut hasher);
    probe.whole_blur_radius.hash(&mut hasher);
    probe.specialized_export.hash(&mut hasher);
    hasher.finish()
}

/// The cache key of the measures `adjustments` still needs: the anchors'
/// [`proxy_key`] and the guard's [`guard_key`], each where needed.
pub fn measures_key(adjustments: &PreparedAdjustments) -> u64 {
    let u = &adjustments.uniforms;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    if u.needs_whites_blacks_anchors() {
        (1u8, proxy_key(&build_proxy_adjustments(adjustments))).hash(&mut hasher);
    }
    if u.needs_highlights_shadows_guard() {
        (2u8, guard_key(adjustments)).hash(&mut hasher);
    }
    hasher.finish()
}

/// The guard proxy of the guard probe's two 16-bit RGBA readbacks
/// (`width` × `height`).
pub fn guard_proxy_from_u16(
    pass0: &[u16],
    pass1: &[u16],
    width: u32,
    height: u32,
) -> Option<GuardProxy> {
    let n = width as usize * height as usize;
    if pass0.len() != n * 4 || pass1.len() != n * 4 {
        return None;
    }
    let unit = |v: u16| f32::from(v) / 65535.0;
    let a = pass0.as_chunks::<4>().0;
    let b = pass1.as_chunks::<4>().0;
    Some(GuardProxy {
        width: width as usize,
        height: height as usize,
        rgb: a
            .iter()
            .map(|px| [unit(px[0]), unit(px[1]), unit(px[2])])
            .collect(),
        z: a.iter().map(|px| unit(px[3]) * 100.0).collect(),
        q: b.iter().map(|px| unit(px[0]) * 256.0 - 128.0).collect(),
    })
}

/// Area downsample of a CPU linear image to [`dims`], as
/// `tone_proxy_downsample.wgsl` does on the GPU (the input rounded to f16
/// as its upload). Keeps channels beyond the gamut.
pub fn area_downsample_cpu(image: &DynamicImage) -> DynamicImage {
    area_downsample_cpu_to(image, LONG_EDGE)
}

/// [`area_downsample_cpu`] to at most `long_edge` pixels.
pub fn area_downsample_cpu_to(image: &DynamicImage, long_edge: u32) -> DynamicImage {
    let (src_w, src_h) = image.dimensions();
    let (dst_w, dst_h) = dims_to(src_w, src_h, long_edge);
    if dst_w == src_w && dst_h == src_h {
        return match image {
            DynamicImage::ImageRgb32F(_) => image.clone(),
            other => DynamicImage::ImageRgb32F(other.to_rgb32f()),
        };
    }
    let rgb = match image {
        DynamicImage::ImageRgb32F(buf) => std::borrow::Cow::Borrowed(buf),
        other => std::borrow::Cow::Owned(other.to_rgb32f()),
    };
    let src = rgb.as_raw();
    let (sw, sh, dw, dh) = (
        src_w as usize,
        src_h as usize,
        dst_w as usize,
        dst_h as usize,
    );
    let mut out = vec![0.0f32; dw * dh * 3];
    out.par_chunks_mut(dw * 3)
        .enumerate()
        .for_each(|(dy, row)| {
            let sy0 = dy as f32 * src_h as f32 / dst_h as f32;
            let sy1 = (dy + 1) as f32 * src_h as f32 / dst_h as f32;
            let iy0 = sy0.floor() as usize;
            let iy1 = (sy1.ceil() as usize).min(sh);
            for dx in 0..dw {
                let sx0 = dx as f32 * src_w as f32 / dst_w as f32;
                let sx1 = (dx + 1) as f32 * src_w as f32 / dst_w as f32;
                let ix0 = sx0.floor() as usize;
                let ix1 = (sx1.ceil() as usize).min(sw);
                let mut acc = [0.0f32; 3];
                let mut wsum = 0.0f32;
                for sy in iy0..iy1 {
                    let wy = ((sy + 1) as f32).min(sy1) - (sy as f32).max(sy0);
                    let line = &src[sy * sw * 3..];
                    for sx in ix0..ix1 {
                        let wx = ((sx + 1) as f32).min(sx1) - (sx as f32).max(sx0);
                        let w = wx * wy;
                        let i = sx * 3;
                        // As `create_input_texture`'s Rgba16Float upload, so
                        // the CPU and GPU downsamples get the same input.
                        acc[0] += half::f16::from_f32(line[i]).to_f32() * w;
                        acc[1] += half::f16::from_f32(line[i + 1]).to_f32() * w;
                        acc[2] += half::f16::from_f32(line[i + 2]).to_f32() * w;
                        wsum += w;
                    }
                }
                let o = dx * 3;
                if wsum > 0.0 {
                    let inv = 1.0 / wsum;
                    row[o] = acc[0] * inv;
                    row[o + 1] = acc[1] * inv;
                    row[o + 2] = acc[2] * inv;
                }
            }
        });
    DynamicImage::ImageRgb32F(Rgb32FImage::from_raw(dst_w, dst_h, out).expect("area buffer size"))
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct DownsampleParams {
    src_width: u32,
    src_height: u32,
    dst_width: u32,
    dst_height: u32,
}

/// A downsampled source on the GPU.
pub struct ToneProxyInput {
    pub(crate) _texture: wgpu::Texture,
    pub view: wgpu::TextureView,
    pub width: u32,
    pub height: u32,
}

/// The whole photo downsampled for the tone proxy measures: to
/// [`LONG_EDGE`] for the anchors and, where tone version 30's guard needs
/// it, to [`GUARD_LONG_EDGE`].
#[derive(Clone)]
pub struct ProxyImages {
    pub tone: std::sync::Arc<DynamicImage>,
    pub guard: Option<std::sync::Arc<DynamicImage>>,
}

impl ProxyImages {
    /// `image` (the whole photo) downsampled; the guard's copy only with
    /// `with_guard`.
    pub fn of(image: &DynamicImage, with_guard: bool) -> Self {
        Self {
            tone: std::sync::Arc::new(area_downsample_cpu(image)),
            guard: with_guard
                .then(|| std::sync::Arc::new(area_downsample_cpu_to(image, GUARD_LONG_EDGE))),
        }
    }
}

/// Per source (`GpuImageCache`): its downsampled inputs and the measures of
/// the last proxy renders.
#[derive(Default)]
pub struct ToneProxyCache {
    pub input: Option<ToneProxyInput>,
    pub guard_input: Option<ToneProxyInput>,
    entries: Vec<(u64, ToneProxyMeasures)>,
}

impl ToneProxyCache {
    pub fn get(&mut self, key: u64) -> Option<ToneProxyMeasures> {
        get_entry(&mut self.entries, key)
    }

    pub fn insert(&mut self, key: u64, measures: ToneProxyMeasures) {
        insert_entry(&mut self.entries, key, measures);
    }
}

/// The most recent first: a hit moves to the front.
pub fn get_entry(
    entries: &mut Vec<(u64, ToneProxyMeasures)>,
    key: u64,
) -> Option<ToneProxyMeasures> {
    let pos = entries.iter().position(|(k, _)| *k == key)?;
    let entry = entries.remove(pos);
    entries.insert(0, entry);
    Some(entry.1)
}

/// Adds or refreshes `key` at the front, keeping at most
/// `MAX_CACHE_ENTRIES`.
pub fn insert_entry(
    entries: &mut Vec<(u64, ToneProxyMeasures)>,
    key: u64,
    measures: ToneProxyMeasures,
) {
    entries.retain(|(k, _)| *k != key);
    entries.insert(0, (key, measures));
    entries.truncate(MAX_CACHE_ENTRIES);
}

/// The area downsample on the GPU (`tone_proxy_downsample.wgsl`), compiled
/// on first use.
pub struct DownsamplePipeline {
    bgl: wgpu::BindGroupLayout,
    pipeline: wgpu::ComputePipeline,
}

impl DownsamplePipeline {
    pub fn new(device: &wgpu::Device) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Tone Proxy Downsample Shader"),
            source: wgpu::ShaderSource::Wgsl(
                include_str!("shaders/tone_proxy_downsample.wgsl").into(),
            ),
        });
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Tone Proxy Downsample BGL"),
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
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: false },
                        has_dynamic_offset: false,
                        min_binding_size: None,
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
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Tone Proxy Downsample Layout"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("Tone Proxy Downsample Pipeline"),
            layout: Some(&layout),
            module: &shader,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        Self { bgl, pipeline }
    }

    /// Downsamples `src_view` (`src_w` × `src_h`) to [`dims_to`]
    /// `long_edge` and reads the f32 averages back as an RGB image, which
    /// the caller uploads as every input (`area_downsample_cpu_to` gives the
    /// same image up to f32 rounding).
    pub fn run(
        &self,
        context: &GpuContext,
        src_view: &wgpu::TextureView,
        src_w: u32,
        src_h: u32,
        long_edge: u32,
    ) -> Result<DynamicImage, String> {
        let (dst_w, dst_h) = dims_to(src_w, src_h, long_edge);
        let device = &context.device;
        let queue = &context.queue;
        let size = u64::from(dst_w) * u64::from(dst_h) * 16;
        let output = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Tone Proxy Downsample Output"),
            size,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Tone Proxy Downsample Readback"),
            size,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let params = DownsampleParams {
            src_width: src_w,
            src_height: src_h,
            dst_width: dst_w,
            dst_height: dst_h,
        };
        let params_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Tone Proxy Downsample Params"),
            size: std::mem::size_of::<DownsampleParams>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&params_buf, 0, bytemuck::bytes_of(&params));
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Tone Proxy Downsample BG"),
            layout: &self.bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(src_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: output.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: params_buf.as_entire_binding(),
                },
            ],
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Tone Proxy Downsample Encoder"),
        });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("Tone Proxy Downsample Pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &bg, &[]);
            pass.dispatch_workgroups(dst_w.div_ceil(16), dst_h.div_ceil(16), 1);
        }
        encoder.copy_buffer_to_buffer(&output, 0, &readback, 0, size);
        gpu_submit::submit(
            device,
            queue,
            "tone proxy downsample",
            0,
            Some(encoder.finish()),
        );
        let (tx, rx) = std::sync::mpsc::channel();
        readback
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = tx.send(result);
            });
        gpu_submit::wait_without_blocking(device, &rx)?
            .map_err(|e| format!("The Whites/Blacks proxy readback failed: {e}"))?;
        let rgb: Vec<f32> = {
            let mapped = readback
                .slice(..)
                .get_mapped_range()
                .map_err(|e| format!("The Whites/Blacks proxy readback failed: {e}"))?;
            bytemuck::cast_slice::<u8, [f32; 4]>(&mapped)
                .iter()
                .flat_map(|px| [px[0], px[1], px[2]])
                .collect()
        };
        readback.unmap();
        Rgb32FImage::from_raw(dst_w, dst_h, rgb)
            .map(DynamicImage::ImageRgb32F)
            .ok_or_else(|| "The Whites/Blacks proxy has the wrong size.".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image_processing::get_all_adjustments_from_json;
    use serde_json::json;

    #[test]
    fn dims_cap_the_long_edge_and_never_upscale() {
        assert_eq!(dims(6000, 4000), (768, 512));
        assert_eq!(dims(4000, 6000), (512, 768));
        assert_eq!(dims(768, 512), (768, 512));
        assert_eq!(dims(300, 200), (300, 200));
        assert_eq!(dims(1600, 1200), (768, 576));
    }

    #[test]
    fn the_guard_probe_judges_a_layer_correction_on_the_whole_photo() {
        let mut adjustments = get_all_adjustments_from_json(&json!({}), true, Some(2));
        let u = &mut *adjustments.uniforms;
        u.global.highlights = -0.2;
        u.mask_count = 2;
        u.mask_adjustments[0].highlights = -0.5;
        u.mask_adjustments[0].shadows = 0.3;
        u.mask_adjustments[1].highlights = -0.9;
        u.mask_adjustments[1].shadows = 0.6;
        // Beyond the counted layers: not read.
        u.mask_adjustments[2].shadows = 0.8;
        let probe = build_guard_adjustments(&adjustments, 0);
        let g = &probe.uniforms.global;
        assert_eq!(probe.uniforms.mask_count, 0);
        assert_eq!(g.highlights, -GUARD_SLIDER_REACH);
        assert_eq!(g.shadows, 0.6);
        assert_eq!(g.output_space[3], HLSH_GUARD_PROBE);
    }

    #[test]
    fn the_guard_probe_takes_a_layer_by_its_opacity() {
        let layer = |opacity: f64| {
            json!({"masks": [{"id": "a", "name": "A", "visible": true, "invert": false,
                "opacity": opacity, "adjustments": {"highlights": -100, "shadows": 100},
                "subMasks": [{"id": "s", "type": "all", "mode": "additive", "visible": true,
                    "invert": false, "opacity": 100, "parameters": {}}]}]})
        };
        let probe = |recipe: serde_json::Value| {
            let adjustments = get_all_adjustments_from_json(&recipe, true, Some(2));
            assert_eq!(adjustments.uniforms.mask_count, 1);
            let g = build_guard_adjustments(&adjustments, 0).uniforms.global;
            (g.highlights, g.shadows)
        };
        // A layer at 0 % renders nothing, so the guard sees the photo alone.
        assert_eq!(probe(layer(0.0)), (0.0, 0.0));
        let (full_h, full_s) = probe(layer(100.0));
        assert!(full_h < 0.0 && full_s > 0.0, "{full_h} {full_s}");
        let (half_h, half_s) = probe(layer(50.0));
        assert!((half_h - full_h / 2.0).abs() < 1e-6 && (half_s - full_s / 2.0).abs() < 1e-6);
    }

    #[test]
    fn probe_bits_round_trip_into_the_anchors() {
        let pack = |values: &[f32]| -> Vec<u16> {
            values
                .iter()
                .flat_map(|y| {
                    let bits = y.to_bits();
                    [(bits & 0xffff) as u16, (bits >> 16) as u16, 0, 65535]
                })
                .collect()
        };
        let lumas: Vec<f32> = (0..1000).map(|i| i as f32 / 999.0).collect();
        let (h, t) = anchors_from_u16_rgba(&pack(&lumas)).unwrap();
        assert_eq!(
            (h, t),
            rawtonic_engine::whites_blacks::anchors(&lumas).unwrap()
        );
        assert!(h > 99.0 && t == 0.0, "{h} {t}");
    }

    #[test]
    fn the_key_ignores_whites_blacks_and_later_controls_and_follows_the_rest() {
        let key = |recipe: serde_json::Value| {
            proxy_key(&build_proxy_adjustments(&get_all_adjustments_from_json(
                &recipe,
                true,
                Some(2),
            )))
        };
        let base = key(json!({}));
        for same in [
            json!({ "whites": 100 }),
            json!({ "blacks": -100 }),
            json!({ "whites": 50, "blacks": -75 }),
            json!({ "sharpness": 80, "grainAmount": 50 }),
            json!({ "vignetteAmount": -50 }),
        ] {
            assert_eq!(key(same.clone()), base, "{same}");
        }
        for differs in [
            json!({ "exposure": 1.0 }),
            json!({ "highlights": -100 }),
            json!({ "shadows": 100 }),
            json!({ "contrast": 25 }),
            json!({ "temperature": 20 }),
            json!({ "clarity": 30 }),
            json!({ "saturation": 30 }),
        ] {
            assert_ne!(key(differs.clone()), base, "{differs}");
        }
    }

    #[test]
    fn the_guard_is_needed_and_keyed_by_the_whole_edit() {
        // The Camera Raw look (`CAMERA_RAW_MODE`) of a RAW at tone version 30.
        let prepared = |recipe: serde_json::Value| {
            get_all_adjustments_from_json(
                &recipe,
                true,
                Some(rawtonic_engine::baseline_exposure::CAMERA_RAW_MODE),
            )
        };
        let plain = prepared(json!({"toneVersion": 30, "exposure": 2.0}));
        assert!(!needs_guard(&plain.uniforms));
        let lowered = prepared(json!({"toneVersion": 30, "exposure": 2.0, "highlights": -60}));
        assert!(needs_guard(&lowered.uniforms));
        // Tone version 29 has no guard.
        let older = prepared(json!({"toneVersion": 29, "highlights": -60}));
        assert!(!needs_guard(&older.uniforms));
        // The probe keeps the edit's tone sliders, drops layers and detail.
        let probe = build_guard_adjustments(&lowered, 1);
        assert_eq!(
            probe.uniforms.global.output_space,
            [0, 0, 1, HLSH_GUARD_PROBE]
        );
        assert_eq!(probe.uniforms.mask_count, 0);
        assert_eq!(
            probe.uniforms.global.highlights,
            lowered.uniforms.global.highlights
        );
        assert!(!needs_guard(&probe.uniforms));
        // A measured step is kept and ends the need.
        let mut measured = lowered.clone();
        measured.uniforms.set_tone_proxy(ToneProxyMeasures {
            anchors: None,
            guard_step: Some(0.55),
        });
        assert!(!needs_guard(&measured.uniforms));
        assert_eq!(measured.uniforms.highlights_shadows, [1.0, 0.55, 0.0, 0.0]);
        // Whites and Blacks change the guard's key (unlike the anchors').
        let key = |recipe: serde_json::Value| guard_key(&prepared(recipe));
        let base = key(json!({"toneVersion": 30, "highlights": -60}));
        assert_ne!(
            key(json!({"toneVersion": 30, "highlights": -60, "whites": 30})),
            base
        );
        assert_ne!(key(json!({"toneVersion": 30, "highlights": -80})), base);
        assert_eq!(
            key(json!({"toneVersion": 30, "highlights": -60, "sharpness": 40})),
            base
        );
    }

    #[test]
    fn the_guard_is_measured_only_where_it_can_act() {
        // `layers`: Exposure (EV) and Highlights (slider) of each layer.
        let edit = |recipe: serde_json::Value, layers: &[(f32, f32)]| {
            let mut edit = recipe;
            edit["toneVersion"] = json!(30);
            let mut adjustments = get_all_adjustments_from_json(
                &edit,
                true,
                Some(rawtonic_engine::baseline_exposure::CAMERA_RAW_MODE),
            );
            adjustments.uniforms.mask_count = layers.len() as u32;
            for (i, &(exposure, highlights)) in layers.iter().enumerate() {
                let layer = &mut adjustments.uniforms.mask_adjustments[i];
                (layer.exposure, layer.highlights) = (exposure, highlights / 120.0);
            }
            adjustments
        };
        // Nothing to measure: the whole correction, also where a drag brings
        // the guard step of a state before.
        for (recipe, layers) in [
            (json!({"highlights": -100}), &[][..]),
            (json!({"highlights": -100, "shadows": 100}), &[]),
            (json!({"exposure": -1.0, "highlights": -100}), &[]),
            (json!({"exposure": 2.0, "shadows": 100}), &[]),
            (json!({"temperature": -100, "shadows": 100}), &[]),
            (json!({}), &[(0.0, -100.0)]),
            (json!({"exposure": -1.0, "highlights": -100}), &[(0.5, 0.0)]),
            (json!({"exposure": 1.0, "highlights": 50}), &[(0.0, -30.0)]),
        ] {
            let mut adjustments = edit(recipe.clone(), layers);
            assert!(!needs_proxy(&adjustments.uniforms), "{recipe} {layers:?}");
            adjustments.uniforms.set_tone_proxy(ToneProxyMeasures {
                anchors: None,
                guard_step: Some(0.4),
            });
            assert_eq!(
                adjustments.uniforms.highlights_shadows, [0.0; 4],
                "{recipe} {layers:?}"
            );
        }
        // The photo, a layer or both together bring the two.
        for (recipe, layers) in [
            (json!({"exposure": 0.1, "highlights": -10}), &[][..]),
            (json!({"temperature": -100, "highlights": -100}), &[]),
            (json!({"tint": -100, "highlights": -100}), &[]),
            (
                json!({"whiteBalance": "custom", "wbTemperature": 3000, "wbTint": 0, "highlights": -100}),
                &[],
            ),
            (
                json!({"cameraProfile": "profiles/Own.dcp", "highlights": -100}),
                &[],
            ),
            (json!({"highlights": -100}), &[(0.5, 0.0)]),
            (json!({"exposure": 0.5}), &[(0.0, -100.0)]),
            (json!({}), &[(0.5, 0.0), (0.0, -100.0)]),
            (json!({"exposure": -0.5, "highlights": -20}), &[(1.0, 0.0)]),
        ] {
            let adjustments = edit(recipe.clone(), layers);
            assert!(needs_guard(&adjustments.uniforms), "{recipe} {layers:?}");
        }
    }

    #[test]
    fn the_guard_proxy_unpacks_the_probe() {
        let pass0 = [65535u16, 0, 32768, 32768];
        let pass1 = [32768u16, 0, 0, 65535];
        let p = guard_proxy_from_u16(&pass0, &pass1, 1, 1).unwrap();
        assert_eq!(p.rgb[0][0], 1.0);
        assert!((p.z[0] - 50.0).abs() < 1e-2);
        assert!(p.q[0].abs() < 1e-2);
        assert!(guard_proxy_from_u16(&pass0, &pass1, 2, 1).is_none());
    }

    #[test]
    fn the_cpu_downsample_averages_whole_blocks_and_keeps_negative_channels() {
        let img = Rgb32FImage::from_fn(1536, 768, |x, y| {
            let v = if (x + y) % 2 == 0 { 0.8 } else { -0.2 };
            image::Rgb([v, 0.4, 0.1])
        });
        let small = area_downsample_cpu(&DynamicImage::ImageRgb32F(img));
        assert_eq!(small.dimensions(), (768, 384));
        let px = small.as_rgb32f().unwrap().get_pixel(100, 50).0;
        let r = 0.5 * (half::f16::from_f32(0.8).to_f32() + half::f16::from_f32(-0.2).to_f32());
        assert!((px[0] - r).abs() < 1e-6, "{px:?}");
        assert!(
            (px[1] - half::f16::from_f32(0.4).to_f32()).abs() < 1e-6,
            "{px:?}"
        );
    }

    #[test]
    fn the_cache_keeps_the_most_recent_entries() {
        let mut cache = ToneProxyCache::default();
        let measures = |i: u64| ToneProxyMeasures {
            anchors: Some((i as f64, 0.5)),
            guard_step: Some(0.7),
        };
        for i in 0..10u64 {
            cache.insert(i, measures(i));
        }
        assert_eq!(cache.get(0), None);
        assert_eq!(cache.get(1), None);
        assert_eq!(cache.get(2), Some(measures(2)));
        assert_eq!(cache.get(9), Some(measures(9)));
    }
}
