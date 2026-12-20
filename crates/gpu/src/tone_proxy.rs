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
//! The same render gives tone version 30's base median (engine
//! `highlights_shadows::gate`): the median luminance of the photo with the
//! tone stage left out (`ToneProxyMeasures`), from the probe's blue channel.
//!
//! Derived from WHITES1B's tone proxy (`648ca91d2`, 512 px quantiles).

use crate::gpu_processing::GpuContext;
use crate::image_processing::{
    AllAdjustments, PreparedAdjustments, ToneProxyMeasures, WHITES_BLACKS_PROBE,
};
use bytemuck::{Pod, Zeroable};
use image::{DynamicImage, GenericImageView, Rgb32FImage};
use rawtonic_rawdecode::gpu_submit;
use rayon::prelude::*;
use std::hash::{Hash, Hasher};

/// Fixed long edge (pixels) of the area-downsampled proxy.
pub const LONG_EDGE: u32 = 768;

/// Cached `(recipe key, anchors)` entries per source.
const MAX_CACHE_ENTRIES: usize = 8;

/// The proxy's size for a `width` × `height` source (never upscaled).
pub fn dims(width: u32, height: u32) -> (u32, u32) {
    let long = width.max(height);
    if long <= LONG_EDGE {
        return (width.max(1), height.max(1));
    }
    let scale = f64::from(LONG_EDGE) / f64::from(long);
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
    let wants_median = adjustments.uniforms.highlights_shadows_v30();
    let mut proxy = adjustments.clone();
    proxy.photo_placement = None;
    proxy.flare_samples = None;
    proxy.color_noise_measurement = None;
    proxy.drag_effects = Default::default();
    let u = &mut *proxy.uniforms;
    u.mask_count = 0;
    u.whites_blacks = [0.0; 4];
    // The median is measured even when only a layer needs it (`HLSH_V30`).
    u.highlights_shadows = [0.0, 0.0, 0.0, if wants_median { 1.0 } else { 0.0 }];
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

/// The key of the probe's base median (tone version 30): `proxy_key`
/// without Contrast, Highlights, Shadows and Exposure. The median is read
/// from the colour entering the tone stage (shader `hlsh_pre_tone`), which
/// the first three do not touch, so a drag of one of them keeps it; a median
/// of another Exposure is carried over with [`median_at_exposure`].
pub fn median_key(proxy: &PreparedAdjustments) -> u64 {
    let mut global = proxy.uniforms.global;
    global.contrast = 0.0;
    global.highlights = 0.0;
    global.shadows = 0.0;
    global.exposure = 0.0;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    bytemuck::bytes_of(&global).hash(&mut hasher);
    bytemuck::bytes_of(&proxy.uniforms.highlights_shadows).hash(&mut hasher);
    proxy.whole_blur_radius.hash(&mut hasher);
    proxy.specialized_export.hash(&mut hasher);
    hasher.finish()
}

/// A base median measured at Exposure `measured_ev` carried over to `ev`
/// (both in EV, the uniform's `exposure`): scaled by the Exposure change
/// like the shader's estimate from the key median, so a drag frame stays in
/// the measured luminance domain until the settled frame measures its own.
pub fn median_at_exposure(median: f64, measured_ev: f32, ev: f32) -> f64 {
    (median * f64::from(ev - measured_ev).exp2()).clamp(0.0, 1.0)
}

/// The measures of a `WHITES_BLACKS_PROBE` readback (16-bit RGBA): the
/// anchors from red and green, the base median from blue where the probe
/// wrote it (tone version 30; all zero otherwise, then `None` and the shader
/// keeps its estimate from the key median).
pub fn measures_from_u16_rgba(pixels: &[u16]) -> Option<ToneProxyMeasures> {
    let anchors = anchors_from_u16_rgba(pixels)?;
    let mut blue: Vec<u16> = pixels.as_chunks::<4>().0.iter().map(|px| px[2]).collect();
    let base_median = if blue.iter().any(|&b| b != 0) {
        let mid = blue.len() / 2;
        let (_, median, _) = blue.select_nth_unstable(mid);
        Some(f64::from(*median) / 65535.0)
    } else {
        None
    };
    Some(ToneProxyMeasures {
        anchors: Some(anchors),
        base_median,
    })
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

/// Area downsample of a CPU linear image to [`dims`], as
/// `tone_proxy_downsample.wgsl` does on the GPU (the input rounded to f16
/// as its upload). Keeps channels beyond the gamut.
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

/// Per source (`GpuImageCache`): its downsampled input and the measures of
/// the last proxy renders.
#[derive(Default)]
pub struct ToneProxyCache {
    pub input: Option<ToneProxyInput>,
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

    /// Downsamples `src_view` (`src_w` × `src_h`) to [`dims`] and reads the
    /// f32 averages back as an RGB image, which the caller uploads as every
    /// input (`area_downsample_cpu` gives the same image up to f32 rounding).
    pub fn run(
        &self,
        context: &GpuContext,
        src_view: &wgpu::TextureView,
        src_w: u32,
        src_h: u32,
    ) -> Result<DynamicImage, String> {
        let (dst_w, dst_h) = dims(src_w, src_h);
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
        crate::gpu_processing::wait_without_blocking(device, &rx)?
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
        // Blue all zero: no base median.
        assert_eq!(
            measures_from_u16_rgba(&pack(&lumas)).unwrap().base_median,
            None
        );
        // Blue holds the base luminance: its median.
        let mut packed = pack(&lumas);
        for (i, px) in packed.chunks_mut(4).enumerate() {
            px[2] = (i * 60) as u16;
        }
        let measures = measures_from_u16_rgba(&packed).unwrap();
        assert_eq!(measures.anchors, Some((h, t)));
        assert_eq!(measures.base_median, Some(500.0 * 60.0 / 65535.0));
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
    fn the_probe_measures_the_median_when_only_a_layer_lowers_highlights() {
        // The Camera Raw look (`CAMERA_RAW_MODE`) of a RAW at tone version 30.
        let prepared = |recipe: serde_json::Value| {
            get_all_adjustments_from_json(
                &recipe,
                true,
                Some(rawtonic_engine::baseline_exposure::CAMERA_RAW_MODE),
            )
        };
        let mut masked = prepared(json!({"toneVersion": 30, "exposure": 2.0}));
        assert!(!masked.uniforms.highlights_shadows_v30());
        // One layer lowers Highlights, the photo does not.
        masked.uniforms.mask_count = 1;
        masked.uniforms.mask_adjustments[0].highlights = -1.0;
        assert!(masked.uniforms.highlights_shadows_v30());
        let probe = build_proxy_adjustments(&masked);
        assert_eq!(probe.uniforms.mask_count, 0);
        // The probe compiles `HLSH_V30` and writes the median.
        assert!(probe.uniforms.highlights_shadows_v30());
        // Without a layer needing it the probe does not, and the two probes
        // (equal globals) keep their own cache entries.
        let plain = prepared(json!({"toneVersion": 30, "exposure": 2.0, "whites": 50}));
        let plain_probe = build_proxy_adjustments(&plain);
        assert!(!plain_probe.uniforms.highlights_shadows_v30());
        assert_ne!(proxy_key(&probe), proxy_key(&plain_probe));
    }

    #[test]
    fn the_median_key_ignores_the_tone_stage_and_exposure() {
        let key = |recipe: serde_json::Value| {
            median_key(&build_proxy_adjustments(&get_all_adjustments_from_json(
                &recipe,
                true,
                Some(rawtonic_engine::baseline_exposure::CAMERA_RAW_MODE),
            )))
        };
        let base = key(json!({ "toneVersion": 30, "exposure": 2.0, "highlights": -30 }));
        for same in [
            json!({ "toneVersion": 30, "exposure": 2.0, "highlights": -100 }),
            json!({ "toneVersion": 30, "exposure": 2.0, "highlights": -30, "shadows": 80 }),
            json!({ "toneVersion": 30, "exposure": 2.0, "highlights": -30, "contrast": 40 }),
            json!({ "toneVersion": 30, "exposure": 1.0, "highlights": -30 }),
        ] {
            assert_eq!(key(same.clone()), base, "{same}");
        }
        for differs in [
            json!({ "toneVersion": 30, "exposure": 2.0, "highlights": -30, "clarity": 30 }),
            json!({ "toneVersion": 30, "exposure": 2.0, "highlights": -30, "temperature": 20 }),
        ] {
            assert_ne!(key(differs.clone()), base, "{differs}");
        }
    }

    #[test]
    fn a_median_follows_the_exposure_change() {
        assert_eq!(median_at_exposure(0.05, 0.0, 1.5), 0.05 * 1.5f64.exp2());
        assert_eq!(median_at_exposure(0.12, 1.0, 1.0), 0.12);
        assert_eq!(median_at_exposure(0.12, 1.0, 0.0), 0.06);
        assert_eq!(median_at_exposure(0.5, 0.0, 2.0), 1.0);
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
            base_median: Some(0.1),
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
