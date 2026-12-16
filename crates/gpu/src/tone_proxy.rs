//! Fixed 512 px exposed display-linear proxy statistic (`Y99`, `Y0.05`) for
//! Camera Raw-matching raised Whites and lowered Blacks (WHITES1B, toneVersion
//! 28; notes: benchmark-results/whites1n-2026-12-16).
//!
//! Both preview and export area-downsample the whole linear source to a fixed
//! 512 px long edge, run the global upstream develop pass (`whites = 0`,
//! `blacks = 0`, `mask_count = 0`) through `camera_raw_tonemap` using the
//! export shader (`TONE_PROXY_PROBE`), read back exact IEEE-754 `f32`
//! display-linear luminance `Y`, and compute exact 99.0th (`Y99`) and 0.05th
//! (`Y0.05`) quantiles via `rawtonic_rawdecode::order_statistic::nth`.
//!
//! The 512 px area-downsampled input texture and an LRU of `(upstream_key,
//! [y99, y005])` live on `GpuImageCache` (and `DevelopSession` in the desktop
//! app so fit view, drag drafts, and 100 % regions share the cached statistic),
//! giving 0 ms recomputation while dragging Whites, Blacks, or any downstream
//! control. Preview and export use the same full-resolution source whenever
//! the full decode is loaded without an uncached Fit-only geometry/retouch
//! base transform (falling back to the preview base during interim loading,
//! drafts, or uncached Fit-only transforms).

use crate::gpu_processing::GpuContext;
use crate::image_processing::{
    AllAdjustments, GpuMat3, MAX_MASKS, PreparedAdjustments, TONE_PROXY_PROBE,
};
use bytemuck::{Pod, Zeroable};
use image::{DynamicImage, GenericImageView, Rgb32FImage};
use rawtonic_rawdecode::gpu_submit;
use rayon::prelude::*;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

/// Fixed long edge (pixels) of the area-downsampled tone proxy.
pub const LONG_EDGE: u32 = 512;

/// Maximum cached `(upstream_recipe_key, [y99, y005])` entries per source.
const MAX_CACHE_ENTRIES: usize = 8;

/// Target dimensions of the fixed 512 px long-edge proxy (never upscales).
pub fn dims(width: u32, height: u32) -> (u32, u32) {
    let long = width.max(height);
    if long <= LONG_EDGE {
        return (width.max(1), height.max(1));
    }
    let scale = LONG_EDGE as f64 / long as f64;
    (
        ((width as f64 * scale).round() as u32).max(1),
        ((height as f64 * scale).round() as u32).max(1),
    )
}

/// Whether `adjustments` activates toneVersion 28's image-adaptive raised
/// Whites or lowered Blacks and still needs its 512 px proxy quantiles.
pub fn needs_proxy(adjustments: &AllAdjustments) -> bool {
    let g = &adjustments.global;
    if g.is_raw_image == 0
        || g.tonemapper_mode != 3
        || g.tone_version <= 27.5
        || g.tone_proxy[2] > 0.5
        || g.output_space[3] == TONE_PROXY_PROBE
    {
        return false;
    }
    if g.whites > 0.0 || g.blacks < 0.0 {
        return true;
    }
    let count = (adjustments.mask_count as usize).min(MAX_MASKS);
    adjustments.mask_adjustments[..count]
        .iter()
        .any(|m| m.whites > 0.0 || m.blacks < 0.0)
}

#[inline]
fn hash_f32<H: Hasher>(value: f32, state: &mut H) {
    let canonical = if value == 0.0 { 0.0f32 } else { value };
    canonical.to_bits().hash(state);
}

#[inline]
fn hash_f32_slice<H: Hasher>(values: &[f32], state: &mut H) {
    for &v in values {
        hash_f32(v, state);
    }
}

#[inline]
fn hash_mat3<H: Hasher>(m: &GpuMat3, state: &mut H) {
    hash_f32_slice(bytemuck::cast_slice(std::slice::from_ref(m)), state);
}

/// Cache key of the global upstream recipe state before Whites and Blacks.
///
/// Independent of `whites`, `blacks`, masks, pixel-scale detail ops
/// (sharpening, noise reduction, CA, defringe, moiré), and every post-tonemap
/// stage (base curve, colour ranges, B&W, LUTs, grading, curves, levels,
/// grain, vignette, output space, clipping overlay).
pub fn upstream_recipe_key(adjustments: &AllAdjustments) -> u64 {
    let g = &adjustments.global;
    let mut h = DefaultHasher::new();

    // Tone & exposure before Highlights/Shadows/Whites/Blacks (Highlights and
    // Shadows are zeroed in the proxy so Highlights -100 / Shadows +100 cannot
    // distort the Whites/Blacks anchors in combinations like hlshwb).
    hash_f32(g.exposure, &mut h);
    hash_f32(g.contrast, &mut h);
    hash_f32(g.temperature, &mut h);
    hash_f32(g.tint, &mut h);
    g.temperature_version.hash(&mut h);
    g.phone_defaults.hash(&mut h);

    // Local tone / presence before camera_raw_tonemap
    hash_f32(g.clarity, &mut h);
    g.clarity_version.hash(&mut h);
    hash_f32(g.dehaze, &mut h);
    g.dehaze_version.hash(&mut h);
    hash_f32(g.airlight, &mut h);
    hash_f32(g.structure, &mut h);
    g.structure_version.hash(&mut h);
    hash_f32(g.centré, &mut h);
    hash_f32(g.glow_amount, &mut h);
    hash_f32(g.halation_amount, &mut h);
    hash_f32(g.flare_amount, &mut h);

    // Base look, tone version, image key, profile curve
    g.tonemapper_mode.hash(&mut h);
    hash_f32(g.tone_version, &mut h);
    hash_f32(g.baseline_exposure, &mut h);
    g.is_raw_image.hash(&mut h);
    hash_f32(g.image_key, &mut h);
    hash_f32(g.image_key_low, &mut h);
    hash_f32(g.image_key_median, &mut h);
    for row in &g.profile_curve {
        hash_f32_slice(row, &mut h);
    }

    // Camera profile & calibration
    g.camera_profile.hash(&mut h);
    hash_mat3(&g.camera_profile_matrix, &mut h);
    g.camera_profile_hue_sat.hash(&mut h);
    g.camera_profile_look.hash(&mut h);
    hash_f32_slice(&g.white_balance, &mut h);
    hash_f32(g.color_calibration.shadows_tint, &mut h);
    hash_f32(g.color_calibration.red_hue, &mut h);
    hash_f32(g.color_calibration.red_saturation, &mut h);
    hash_f32(g.color_calibration.green_hue, &mut h);
    hash_f32(g.color_calibration.green_saturation, &mut h);
    hash_f32(g.color_calibration.blue_hue, &mut h);
    hash_f32(g.color_calibration.blue_saturation, &mut h);
    hash_mat3(&g.calibration_matrix, &mut h);
    hash_f32_slice(&g.calibration_tint, &mut h);
    g.calibration_active.hash(&mut h);
    hash_f32_slice(&g.calibration_luma, &mut h);

    // Relight (runs right after exposure, before tone map)
    for row in &g.relight {
        hash_f32_slice(row, &mut h);
    }
    g.relight_depth.hash(&mut h);
    hash_f32_slice(&g.relight_surface, &mut h);
    hash_f32_slice(&g.relight_camera, &mut h);
    hash_f32_slice(&g.relight_geometry, &mut h);
    for row in &g.relight_source {
        hash_f32_slice(row, &mut h);
    }

    h.finish()
}

/// Clones `adjustments` into a global upstream proxy probe request with
/// `whites = 0`, `blacks = 0`, `mask_count = 0`, pixel-scale detail ops off,
/// and `output_space[3] = TONE_PROXY_PROBE`.
pub fn build_proxy_adjustments(adjustments: &PreparedAdjustments) -> PreparedAdjustments {
    let mut proxy = adjustments.clone();
    proxy.photo_placement = None;
    proxy.flare_samples = None;
    proxy.color_noise_measurement = None;
    proxy.drag_effects = Default::default();
    proxy.uniforms.mask_count = 0;

    let g = &mut proxy.uniforms.global;
    g.highlights = 0.0;
    g.shadows = 0.0;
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
    g.output_space = [0, 0, 0, TONE_PROXY_PROBE];
    g.tone_proxy = [0.0; 4];
    proxy
}

/// Decodes exact IEEE-754 `f32` display-linear luminance `Y` (R/G) and
/// highlight-guarded luminance (B/A, matching `Y` on normal scenes and blending
/// toward `max(R, G, B)` where `Y / cmax` is small) from a `TONE_PROXY_PROBE`
/// 16-bit RGBA readback, and computes exact `[Y99, Y0.05]` quantiles via
/// `rawtonic_rawdecode::order_statistic::nth`.
pub fn extract_quantiles_from_u16_rgba(pixels: &[u16]) -> [f32; 2] {
    let n = pixels.len() / 4;
    let mut lumas: Vec<f32> = Vec::with_capacity(n);
    let mut hi_lumas: Vec<f32> = Vec::with_capacity(n);
    for px in pixels.as_chunks::<4>().0 {
        let bits = u32::from(px[0]) | (u32::from(px[1]) << 16);
        let y = f32::from_bits(bits);
        if y.is_finite() {
            lumas.push(y.clamp(0.0, 1.0));
        }
        let hi_bits = u32::from(px[2]) | (u32::from(px[3]) << 16);
        let y_hi = f32::from_bits(hi_bits);
        if y_hi.is_finite() {
            hi_lumas.push(y_hi.clamp(0.0, 1.0));
        }
    }
    if lumas.is_empty() || hi_lumas.is_empty() {
        return [1.0, 0.0];
    }
    let idx99 = ((hi_lumas.len() - 1) as f64 * 0.99).round() as usize;
    let idx995 = ((hi_lumas.len() - 1) as f64 * 0.995).round() as usize;
    let idx005 = ((lumas.len() - 1) as f64 * 0.0005).round() as usize;
    let y99 = rawtonic_rawdecode::order_statistic::nth(&[&hi_lumas], idx99);
    let y995 = rawtonic_rawdecode::order_statistic::nth(&[&hi_lumas], idx995);
    // Keep exact Y99 on normal scenes (where Y99.5 / Y99 <= 1.5x), while
    // guarding small bright subjects in pitch-black frames (e.g. moon or
    // spotlight occupying 0.5-1% of a dark frame) where Y99 lands in black
    // sky and would otherwise over-boost Whites gain.
    let y_hi = y99.max(0.65 * y995);
    let y005 = rawtonic_rawdecode::order_statistic::nth(&[&lumas], idx005);
    [y_hi, y005]
}

/// Exact box/area downsample of a CPU linear image to `dims(w, h)` (512 px
/// long edge), matching `tone_proxy_downsample.wgsl` and `cv2.INTER_AREA`.
/// Preserves signed wide-gamut channels.
pub fn area_downsample_cpu(image: &DynamicImage) -> DynamicImage {
    let (src_w, src_h) = image.dimensions();
    let (dst_w, dst_h) = dims(src_w, src_h);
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
                        // Match `create_input_texture`'s Rgba16Float upload so
                        // CPU and GPU area-downsampling produce identical proxy
                        // inputs (0 codes between placed regions and exports).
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

/// Cached 512 px area-downsampled source texture for one `GpuImageCache`.
pub struct ToneProxyInput {
    pub _texture: wgpu::Texture,
    pub view: wgpu::TextureView,
    pub width: u32,
    pub height: u32,
}

/// Per-source tone-proxy cache stored on `GpuImageCache`: holds the 512 px
/// downsampled input texture and an LRU of `(upstream_recipe_key, [y99, y005])`.
#[derive(Default)]
pub struct ToneProxyCache {
    pub input: Option<ToneProxyInput>,
    entries: Vec<(u64, [f32; 2])>,
}

impl ToneProxyCache {
    pub fn get(&mut self, key: u64) -> Option<[f32; 2]> {
        let pos = self.entries.iter().position(|(k, _)| *k == key)?;
        let entry = self.entries.remove(pos);
        self.entries.insert(0, entry);
        Some(entry.1)
    }

    pub fn insert(&mut self, key: u64, stats: [f32; 2]) {
        if let Some(pos) = self.entries.iter().position(|(k, _)| *k == key) {
            self.entries.remove(pos);
        }
        self.entries.insert(0, (key, stats));
        self.entries.truncate(MAX_CACHE_ENTRIES);
    }
}

/// Lazily compiled GPU compute pipeline for `tone_proxy_downsample.wgsl`.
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

    /// Area-downsamples `src_view` (`src_w × src_h`) into a new `Rgba16Float`
    /// texture of size `dims(src_w, src_h)`.
    pub fn run(
        &self,
        context: &GpuContext,
        src_view: &wgpu::TextureView,
        src_w: u32,
        src_h: u32,
    ) -> ToneProxyInput {
        let (dst_w, dst_h) = dims(src_w, src_h);
        let device = &context.device;
        let queue = &context.queue;
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Tone Proxy Input"),
            size: wgpu::Extent3d {
                width: dst_w,
                height: dst_h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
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
                    resource: wgpu::BindingResource::TextureView(&view),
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
        gpu_submit::submit(
            device,
            queue,
            "tone proxy downsample",
            0,
            Some(encoder.finish()),
        );
        ToneProxyInput {
            _texture: texture,
            view,
            width: dst_w,
            height: dst_h,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image_processing::get_all_adjustments_from_json;
    use serde_json::json;

    #[test]
    fn dims_caps_long_edge_at_512_and_never_upscales() {
        assert_eq!(dims(6000, 4000), (512, 341));
        assert_eq!(dims(4000, 6000), (341, 512));
        assert_eq!(dims(512, 341), (512, 341));
        assert_eq!(dims(300, 200), (300, 200));
        assert_eq!(dims(1600, 1200), (512, 384));
    }

    #[test]
    fn u16_bit_split_round_trips_exact_f32_luminances() {
        let samples = [
            0.0f32, 1e-7, 0.0001234, 0.008856, 0.05, 0.18, 0.5, 0.99, 0.9995, 1.0,
        ];
        let mut rgba = Vec::with_capacity(samples.len() * 4);
        for &y in &samples {
            let bits = y.to_bits();
            let lo = ((bits & 0xffff) as f32 / 65535.0 * 65535.0).round() as u16;
            let hi = ((bits >> 16) as f32 / 65535.0 * 65535.0).round() as u16;
            rgba.extend_from_slice(&[lo, hi, lo, hi]);
        }
        let [y99, y005] = extract_quantiles_from_u16_rgba(&rgba);
        assert_eq!(y99.to_bits(), 1.0f32.to_bits());
        assert_eq!(y005.to_bits(), 0.0f32.to_bits());
        // Verify exact bit round-trip of every value individually across both
        // (R, G) = Y and (B, A) = y_hi pairs.
        for &y in &samples {
            let bits = y.to_bits();
            let lo = ((bits & 0xffff) as f32 / 65535.0 * 65535.0).round() as u16;
            let hi = ((bits >> 16) as f32 / 65535.0 * 65535.0).round() as u16;
            let [got_hi, got_lo] = extract_quantiles_from_u16_rgba(&[lo, hi, lo, hi]);
            assert_eq!(got_hi.to_bits(), y.to_bits(), "y99 failed for {y}");
            assert_eq!(got_lo.to_bits(), y.to_bits(), "y005 failed for {y}");
        }
        // Verify (R, G) feeds Y0.05 and (B, A) feeds Y99 independently.
        let b_lo = 0.02f32.to_bits();
        let b_hi = 0.85f32.to_bits();
        let [got_y99, got_y005] = extract_quantiles_from_u16_rgba(&[
            (b_lo & 0xffff) as u16,
            (b_lo >> 16) as u16,
            (b_hi & 0xffff) as u16,
            (b_hi >> 16) as u16,
        ]);
        assert_eq!(got_y99.to_bits(), 0.85f32.to_bits());
        assert_eq!(got_y005.to_bits(), 0.02f32.to_bits());
    }

    #[test]
    fn upstream_recipe_key_ignores_whites_blacks_and_downstream_tracks_upstream() {
        let base = get_all_adjustments_from_json(&json!({"toneVersion": 28}), true, Some(2));
        let k_base = upstream_recipe_key(&base);

        for recipe in [
            json!({"toneVersion": 28, "whites": 100}),
            json!({"toneVersion": 28, "blacks": -100}),
            json!({"toneVersion": 28, "whites": 50, "blacks": -75}),
            json!({"toneVersion": 28, "highlights": -100}),
            json!({"toneVersion": 28, "shadows": 100}),
            json!({"toneVersion": 28, "saturation": 40, "vibrance": 30, "sharpness": 80, "grainAmount": 50}),
            json!({"toneVersion": 28, "vignetteAmount": -50, "baseCurve": "highContrast"}),
        ] {
            let adj = get_all_adjustments_from_json(&recipe, true, Some(2));
            assert_eq!(
                upstream_recipe_key(&adj),
                k_base,
                "key changed for downstream/ignored recipe {recipe}"
            );
        }

        for recipe in [
            json!({"toneVersion": 28, "exposure": 1.0}),
            json!({"toneVersion": 28, "contrast": 25}),
            json!({"toneVersion": 28, "temperature": 20}),
            json!({"toneVersion": 28, "clarity": 30}),
            json!({"toneVersion": 28, "dehaze": 20}),
        ] {
            let adj = get_all_adjustments_from_json(&recipe, true, Some(2));
            assert_ne!(
                upstream_recipe_key(&adj),
                k_base,
                "key stayed equal for upstream recipe {recipe}"
            );
        }
    }

    #[test]
    fn area_downsample_cpu_averages_exact_blocks_and_keeps_negative_channels() {
        let img = Rgb32FImage::from_fn(1024, 512, |x, y| {
            let v = if (x + y) % 2 == 0 { 0.8 } else { -0.2 };
            image::Rgb([v, 0.4, 0.1])
        });
        let small = area_downsample_cpu(&DynamicImage::ImageRgb32F(img));
        assert_eq!(small.dimensions(), (512, 256));
        let rgb = small.as_rgb32f().unwrap();
        let px = rgb.get_pixel(100, 50).0;
        let exp_r = 0.5 * (half::f16::from_f32(0.8).to_f32() + half::f16::from_f32(-0.2).to_f32());
        let exp_g = half::f16::from_f32(0.4).to_f32();
        let exp_b = half::f16::from_f32(0.1).to_f32();
        assert!((px[0] - exp_r).abs() < 1e-6, "got {:?}", px);
        assert!((px[1] - exp_g).abs() < 1e-6, "got {:?}", px);
        assert!((px[2] - exp_b).abs() < 1e-6, "got {:?}", px);
    }

    #[test]
    fn cache_lru_returns_hit_and_evicts_oldest() {
        let mut cache = ToneProxyCache::default();
        for i in 0..10u64 {
            cache.insert(i, [i as f32 * 0.125, 0.01]);
        }
        assert_eq!(cache.get(0), None);
        assert_eq!(cache.get(1), None);
        assert_eq!(cache.get(2), Some([0.25, 0.01]));
        assert_eq!(cache.get(9), Some([1.125, 0.01]));
    }

    #[test]
    fn sparse_bright_subject_in_dark_frame_uses_p995_guard_while_normal_keeps_p99() {
        let pack = |vals: &[f32]| -> Vec<u16> {
            let mut out = Vec::with_capacity(vals.len() * 4);
            for &y in vals {
                let bits = y.to_bits();
                let lo = (bits & 0xffff) as u16;
                let hi = (bits >> 16) as u16;
                out.extend_from_slice(&[lo, hi, lo, hi]);
            }
            out
        };
        // Normal ramp: Y99 = 0.99, Y99.5 = 0.995 -> 0.65 * Y99.5 < Y99 -> exact Y99.
        let normal: Vec<f32> = (0..=1000).map(|i| i as f32 / 1000.0).collect();
        let [y_hi_norm, _] = extract_quantiles_from_u16_rgba(&pack(&normal));
        assert!((y_hi_norm - 0.99).abs() < 1e-6, "normal got {y_hi_norm}");

        // Moon in pitch-black sky: 99.1% at 0.01, 0.9% at 0.80 -> Y99 = 0.01, Y99.5 = 0.80.
        let mut moon = vec![0.01f32; 991];
        moon.extend(std::iter::repeat_n(0.80f32, 9));
        let [y_hi_moon, _] = extract_quantiles_from_u16_rgba(&pack(&moon));
        assert!(
            (y_hi_moon - 0.65 * 0.80).abs() < 1e-5,
            "moon guard got {y_hi_moon}"
        );
    }
}
