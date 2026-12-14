// SPDX-License-Identifier: AGPL-3.0-or-later
//! Study-only GPU Luma-NR replacement + Luminance-Guided Chroma-NR (`LUMANR1N`).
//!
//! Strictly inactive unless `RAWTONIC_LUMANR1N` is set in the environment.
//! Provides:
//! - Analytic Shot+Read VST (`u = sqrt(max(Y + c, 0))`) fitted blindly from sampled 8x8 blocks
//! - Blind 63-frequency 8x8 colored DCT noise PSD (handles Bayer and X-Trans `smooth_fine_grain`)
//! - WGSL compute implementations of:
//!   - `dct1`: overlapping 8x8 2D-DCT thresholding + sparsity aggregation
//!   - `dct2w`: two-stage 8x8 2D-DCT (DCT1 pilot -> empirical Wiener DCT)
//!   - `bm3d`: gather-only Light BM3D (DCT1 pilot -> top-K=4 2D-DCT + 1D-WHT empirical Wiener)
//! - Optional À-Trous 5-scale luminance-guided chroma NR
//! - Real Metal/Vulkan GPU timing benchmark (`lumanr1n_gpu_timing_probe`) for 24 MP (100%) and Fit.

use rawtonic_rawdecode::gpu_util::create_buffer_init;
use std::sync::{Arc, OnceLock};

use crate::image_processing::GlobalAdjustments;

const SHADER_SRC: &str = include_str!("shaders/lumanr1n_study.wgsl");

/// Orthonormal 8x8 DCT-II matrix for host-side blind PSD estimation.
fn dct8_matrix() -> [[f32; 8]; 8] {
    let mut d = [[0.0f32; 8]; 8];
    for (k, row) in d.iter_mut().enumerate() {
        let alpha = if k == 0 {
            (1.0f64 / 8.0).sqrt()
        } else {
            (2.0f64 / 8.0).sqrt()
        };
        for (n, cell) in row.iter_mut().enumerate() {
            *cell = (alpha
                * (std::f64::consts::PI * (2.0 * n as f64 + 1.0) * k as f64 / 16.0).cos())
                as f32;
        }
    }
    d
}

#[derive(Clone, Debug)]
pub struct StudyConfig {
    pub mode: StudyMode,
    pub tau1: f32,
    pub tau2: f32,
    pub shrink_mode: u32, // 0=garrote4, 1=garrote6, 2=hard
    pub stride: u32,      // 2 or 4
    pub rho: f32,
    pub guard_lo: f32,
    pub guard_hi: f32,
    pub guard_blend: f32,
    pub chroma: bool,
    pub chroma_sig_l: f32,
    pub chroma_sig_c_mul: f32,
    pub chroma_scales: u32, // 5 (1..16) or 6 (1..32)
    pub psd_scale: f32,
    pub psd_floor: f32,
    pub keep_sharpen_noise: bool,
    pub debug_log: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StudyMode {
    Dct1,
    Dct2w,
    Bm3d,
}

impl Default for StudyConfig {
    fn default() -> Self {
        Self {
            mode: StudyMode::Bm3d,
            tau1: 2.7,
            tau2: 1.25,
            shrink_mode: 0,
            stride: 2,
            rho: 0.25,
            guard_lo: 6.5,
            guard_hi: 9.0,
            guard_blend: 0.8,
            chroma: false,
            chroma_sig_l: 0.030,
            chroma_sig_c_mul: 3.5,
            chroma_scales: 5,
            psd_scale: 1.0,
            psd_floor: 0.45,
            keep_sharpen_noise: true,
            debug_log: false,
        }
    }
}

pub fn config_from_env() -> Option<StudyConfig> {
    let raw = std::env::var("RAWTONIC_LUMANR1N").ok()?;
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "0" || trimmed.eq_ignore_ascii_case("off") {
        return None;
    }
    let mut cfg = StudyConfig::default();
    for part in trimmed.split(',') {
        let Some((k, v)) = part.split_once('=') else {
            continue;
        };
        let (k, v) = (k.trim(), v.trim());
        match k {
            "mode" => {
                cfg.mode = match v {
                    "dct1" => StudyMode::Dct1,
                    "dct2w" => StudyMode::Dct2w,
                    "bm3d" => StudyMode::Bm3d,
                    _ => cfg.mode,
                };
            }
            "tau1" => {
                if let Ok(x) = v.parse() {
                    cfg.tau1 = x;
                }
            }
            "tau2" => {
                if let Ok(x) = v.parse() {
                    cfg.tau2 = x;
                }
            }
            "shrink" => {
                if let Ok(x) = v.parse() {
                    cfg.shrink_mode = x;
                }
            }
            "stride" => {
                if let Ok(x) = v.parse::<u32>() {
                    cfg.stride = if x >= 4 { 4 } else { 2 };
                }
            }
            "rho" => {
                if let Ok(x) = v.parse() {
                    cfg.rho = x;
                }
            }
            "glo" => {
                if let Ok(x) = v.parse() {
                    cfg.guard_lo = x;
                }
            }
            "ghi" => {
                if let Ok(x) = v.parse() {
                    cfg.guard_hi = x;
                }
            }
            "gbl" => {
                if let Ok(x) = v.parse() {
                    cfg.guard_blend = x;
                }
            }
            "chroma" => {
                cfg.chroma = v == "1" || v.eq_ignore_ascii_case("true");
            }
            "csigl" => {
                if let Ok(x) = v.parse() {
                    cfg.chroma_sig_l = x;
                }
            }
            "csigc" => {
                if let Ok(x) = v.parse() {
                    cfg.chroma_sig_c_mul = x;
                }
            }
            "cscales" => {
                if let Ok(x) = v.parse() {
                    cfg.chroma_scales = x;
                }
            }
            "psd_scale" => {
                if let Ok(x) = v.parse() {
                    cfg.psd_scale = x;
                }
            }
            "pfloor" => {
                if let Ok(x) = v.parse() {
                    cfg.psd_floor = x;
                }
            }
            "sh_noise" => {
                cfg.keep_sharpen_noise = v != "0";
            }
            "log" => {
                cfg.debug_log = v == "1";
            }
            _ => {}
        }
    }
    Some(cfg)
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct StudyUniforms {
    width: u32,
    height: u32,
    is_raw: u32,
    shrink_mode: u32,
    vst_c: f32,
    tau1: f32,
    tau2: f32,
    rho: f32,
    guard_lo: f32,
    guard_hi: f32,
    guard_sig: f32,
    guard_blend: f32,
    phase_ox: i32,
    chroma_scale: i32,
    chroma_sig_l: f32,
    chroma_sig_c: f32,
    sample_nx: u32,
    sample_ny: u32,
    sample_step_x: u32,
    sample_step_y: u32,
    sample_ox: u32,
    sample_oy: u32,
    phase_oy: i32,
    phase_flags: u32,
    psd8: [[f32; 4]; 16],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct SampleBlock {
    meta: [f32; 4],  // mean_y, lap_var, min_y, max_y
    extra: [f32; 4], // grad_e, chroma_a_mean, chroma_b_mean, chroma_lap_var
    pix: [f32; 64],
}

pub struct StudyPipelines {
    bgl: wgpu::BindGroupLayout,
    sample_blocks: wgpu::ComputePipeline,
    vst_extract: wgpu::ComputePipeline,
    dct1: wgpu::ComputePipeline,
    dct2w: wgpu::ComputePipeline,
    bm3d_gather: wgpu::ComputePipeline,
    recombine_luma: wgpu::ComputePipeline,
    atrous_chroma: wgpu::ComputePipeline,
    dummy_r32_ro_view: wgpu::TextureView,
    dummy_r32_wo_view: wgpu::TextureView,
    dummy_rgba_wo_view: wgpu::TextureView,
    dummy_sample_buf: wgpu::Buffer,
}

impl StudyPipelines {
    pub fn new(device: &wgpu::Device) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("LUMANR1N Study Shader"),
            source: wgpu::ShaderSource::Wgsl(SHADER_SRC.into()),
        });
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("LUMANR1N Study BGL"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::StorageTexture {
                        access: wgpu::StorageTextureAccess::WriteOnly,
                        format: wgpu::TextureFormat::R32Float,
                        view_dimension: wgpu::TextureViewDimension::D2,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::StorageTexture {
                        access: wgpu::StorageTextureAccess::WriteOnly,
                        format: wgpu::TextureFormat::Rgba32Float,
                        view_dimension: wgpu::TextureViewDimension::D2,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 6,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: false },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("LUMANR1N Study PL"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let make = |entry: &str| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: Some(&layout),
                module: &module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let make_1x1 = |label: &str, format: wgpu::TextureFormat, usage: wgpu::TextureUsages| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d {
                        width: 1,
                        height: 1,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage,
                    view_formats: &[],
                })
                .create_view(&Default::default())
        };
        let dummy_r32_ro_view = make_1x1(
            "LUMANR1N dummy r32 ro",
            wgpu::TextureFormat::R32Float,
            wgpu::TextureUsages::TEXTURE_BINDING,
        );
        let dummy_r32_wo_view = make_1x1(
            "LUMANR1N dummy r32 wo",
            wgpu::TextureFormat::R32Float,
            wgpu::TextureUsages::STORAGE_BINDING,
        );
        let dummy_rgba_wo_view = make_1x1(
            "LUMANR1N dummy rgba wo",
            wgpu::TextureFormat::Rgba32Float,
            wgpu::TextureUsages::STORAGE_BINDING,
        );
        let dummy_sample_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("LUMANR1N dummy sample"),
            size: std::mem::size_of::<SampleBlock>() as u64,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        Self {
            bgl,
            sample_blocks: make("sample_blocks_main"),
            vst_extract: make("vst_extract_main"),
            dct1: make("dct1_main"),
            dct2w: make("dct2w_main"),
            bm3d_gather: make("bm3d_gather_main"),
            recombine_luma: make("recombine_luma_main"),
            atrous_chroma: make("atrous_chroma_main"),
            dummy_r32_ro_view,
            dummy_r32_wo_view,
            dummy_rgba_wo_view,
            dummy_sample_buf,
        }
    }
}

type PipelineCache = std::sync::Mutex<Option<(usize, Arc<StudyPipelines>)>>;

fn pipelines_cache() -> &'static PipelineCache {
    static CACHE: OnceLock<PipelineCache> = OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(None))
}

fn get_pipelines(device: &wgpu::Device) -> Arc<StudyPipelines> {
    let key = device as *const wgpu::Device as usize;
    let mut guard = pipelines_cache().lock().unwrap_or_else(|e| e.into_inner());
    if let Some((k, p)) = &*guard
        && *k == key
    {
        return p.clone();
    }
    let p = Arc::new(StudyPipelines::new(device));
    *guard = Some((key, p.clone()));
    p
}

struct EstimatedNoise {
    vst_c: f32,
    psd8: [f32; 64],
    guard_sig: f32,
    chroma_sig_c: f32,
}

fn median_f32(vals: &mut [f32]) -> f32 {
    if vals.is_empty() {
        return 0.0;
    }
    let mid = vals.len() / 2;
    *vals.select_nth_unstable_by(mid, f32::total_cmp).1
}

fn percentile_f32(vals: &mut [f32], q: f32) -> f32 {
    if vals.is_empty() {
        return 0.0;
    }
    let idx = ((vals.len() - 1) as f32 * q.clamp(0.0, 1.0)) as usize;
    *vals.select_nth_unstable_by(idx, f32::total_cmp).1
}

fn estimate_noise_from_blocks(
    blocks: &[SampleBlock],
    nx: usize,
    ny: usize,
    psd_floor_ratio: f32,
) -> EstimatedNoise {
    // 1. Collect valid unclipped interior blocks
    let mut valid_idx: Vec<usize> = Vec::with_capacity(blocks.len());
    for (i, b) in blocks.iter().enumerate() {
        let mean_y = b.meta[0];
        let min_y = b.meta[2];
        let max_y = b.meta[3];
        if mean_y.is_finite() && min_y > 0.0002 && max_y < 0.85 {
            valid_idx.push(i);
        }
    }
    if valid_idx.len() < 32 {
        // Fallback: relax black floor (e.g. very dark night sky)
        valid_idx.clear();
        for (i, b) in blocks.iter().enumerate() {
            if b.meta[0].is_finite() && b.meta[3] < 0.92 {
                valid_idx.push(i);
            }
        }
    }
    if valid_idx.len() < 16 {
        return EstimatedNoise {
            vst_c: 0.004,
            psd8: [1e-4; 64],
            guard_sig: 1e-4,
            chroma_sig_c: 0.02,
        };
    }

    // 2. Fit affine shot+read variance model Var(Y) = a * Y + b over brightness bins -> vst_c = b / a
    let mut ys: Vec<(f32, f32)> = valid_idx
        .iter()
        .map(|&i| (blocks[i].meta[0], blocks[i].meta[1]))
        .collect();
    ys.sort_by(|a, b| a.0.total_cmp(&b.0));
    let nbins = 8usize;
    let mut pts: Vec<(f64, f64)> = Vec::new();
    for bin in 0..nbins {
        let s = bin * ys.len() / nbins;
        let e = (bin + 1) * ys.len() / nbins;
        if e.saturating_sub(s) < 8 {
            continue;
        }
        let mean_y = ys[s..e].iter().map(|p| f64::from(p.0)).sum::<f64>() / (e - s) as f64;
        let mut vars: Vec<f32> = ys[s..e].iter().map(|p| p.1).collect();
        let v_p15 = f64::from(percentile_f32(&mut vars, 0.15));
        pts.push((mean_y, v_p15));
    }
    let vst_c = if pts.len() >= 3 {
        let n = pts.len() as f64;
        let sx: f64 = pts.iter().map(|p| p.0).sum();
        let sy: f64 = pts.iter().map(|p| p.1).sum();
        let sxx: f64 = pts.iter().map(|p| p.0 * p.0).sum();
        let sxy: f64 = pts.iter().map(|p| p.0 * p.1).sum();
        let den = n * sxx - sx * sx;
        if den > 1e-12 {
            let a = (n * sxy - sx * sy) / den;
            let b = (sy - a * sx) / n;
            if a > 1e-9 && b > 0.0 {
                (b / a).clamp(0.003, 0.04) as f32
            } else {
                0.005
            }
        } else {
            0.003
        }
    } else {
        0.003
    };

    // 3. Select flattest 15% of valid blocks by macro quadrant gradient grad_e
    valid_idx.sort_by(|&a, &b| blocks[a].extra[0].total_cmp(&blocks[b].extra[0]));
    let n_keep = ((valid_idx.len() as f32 * 0.15) as usize)
        .max(24)
        .min(valid_idx.len());
    let flat_idx = &valid_idx[..n_keep];

    // 4. Compute 8x8 2D-DCT of VST u = sqrt(max(Y + vst_c, 0)) on the flattest blocks
    let dct = dct8_matrix();
    let mut coeff_abs: Vec<Vec<f32>> = (0..64).map(|_| Vec::with_capacity(n_keep)).collect();
    let mut bp_vals: Vec<f32> = Vec::with_capacity(n_keep * 16);
    let mut chroma_lap_vars: Vec<f32> = Vec::with_capacity(n_keep);

    for &bi in flat_idx {
        let b = &blocks[bi];
        chroma_lap_vars.push(b.extra[3]);
        let mut u = [0.0f32; 64];
        for (dst, &src) in u.iter_mut().zip(b.pix.iter()) {
            *dst = (src + vst_c).max(0.0).sqrt();
        }
        // Row DCT
        let mut tmp = [0.0f32; 64];
        for r in 0..8 {
            for c in 0..8 {
                let mut s = 0.0f32;
                for n in 0..8 {
                    s += u[r * 8 + n] * dct[c][n];
                }
                tmp[r * 8 + c] = s;
            }
        }
        // Col DCT
        for r in 0..8 {
            for c in 0..8 {
                let mut s = 0.0f32;
                for n in 0..8 {
                    s += dct[r][n] * tmp[n * 8 + c];
                }
                coeff_abs[r * 8 + c].push(s.abs());
            }
        }
        // Also measure exact 3x3-Gaussian minus 7x7-ring noise std for the S2 guard!
        let mut ring_sum = 0.0f32;
        let mut ring_n = 0.0f32;
        for dy in 0..7usize {
            for dx in 0..7usize {
                if dy == 0 || dy == 6 || dx == 0 || dx == 6 {
                    ring_sum += u[dy * 8 + dx];
                    ring_n += 1.0;
                }
            }
        }
        let ring_bg = ring_sum / ring_n;
        let mut sm = 0.0f32;
        for dy in 0..3usize {
            for dx in 0..3usize {
                let w = match (dx == 1, dy == 1) {
                    (true, true) => 0.25,
                    (true, false) | (false, true) => 0.125,
                    (false, false) => 0.0625,
                };
                sm += w * u[(2 + dy) * 8 + (2 + dx)];
            }
        }
        bp_vals.push((sm - ring_bg).abs());
    }

    let mut psd8 = [0.0f32; 64];
    for k in 1..64 {
        psd8[k] = 1.4826 * median_f32(&mut coeff_abs[k]);
    }
    let mut ac_copy: Vec<f32> = psd8[1..64].to_vec();
    let med_ac = median_f32(&mut ac_copy);
    let floor = (med_ac * psd_floor_ratio.clamp(0.05, 1.0)).max(1e-5);
    for v in &mut psd8[1..64] {
        *v = v.max(floor);
    }
    psd8[0] = 0.0;

    let guard_sig = (1.4826 * median_f32(&mut bp_vals))
        .max(med_ac * 0.15)
        .max(1e-5);

    // 5. Blind chroma noise sigma (combines fine 1-px Laplacian + coarse block-to-block chroma diff!)
    let fine_c_var = median_f32(&mut chroma_lap_vars).max(0.0);
    let mut coarse_c_diffs: Vec<f32> = Vec::with_capacity(flat_idx.len());
    for &bi in flat_idx {
        let bx = bi % nx;
        let by = bi / nx;
        if bx + 1 < nx && by < ny {
            let b0 = &blocks[bi];
            let b1 = &blocks[bi + 1];
            // Only pair adjacent flat blocks with similar luminance (no edge between them)
            if (b0.meta[0] - b1.meta[0]).abs() < 0.03 {
                let da = b0.extra[1] - b1.extra[1];
                let db = b0.extra[2] - b1.extra[2];
                coarse_c_diffs.push((da * da + db * db).sqrt() * std::f32::consts::FRAC_1_SQRT_2);
            }
        }
    }
    let coarse_c_sig = if coarse_c_diffs.len() >= 12 {
        1.4826 * median_f32(&mut coarse_c_diffs)
    } else {
        0.0
    };
    // Total sqrt-chroma sigma captures both fine noise AND coarse blotch amplitude (Kortlek fix!)
    let chroma_sig_c = (fine_c_var.sqrt()).max(coarse_c_sig * 2.5).max(0.004);

    EstimatedNoise {
        vst_c,
        psd8,
        guard_sig,
        chroma_sig_c,
    }
}

fn create_r32_tex(device: &wgpu::Device, w: u32, h: u32, label: &str) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R32Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING,
        view_formats: &[],
    })
}

fn create_rgba32_tex(device: &wgpu::Device, w: u32, h: u32, label: &str) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba32Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING,
        view_formats: &[],
    })
}

#[allow(clippy::too_many_arguments)]
fn make_bg(
    device: &wgpu::Device,
    bgl: &wgpu::BindGroupLayout,
    uni: &wgpu::Buffer,
    rgb_in: &wgpu::TextureView,
    u_in: &wgpu::TextureView,
    p_in: &wgpu::TextureView,
    u_out: &wgpu::TextureView,
    rgb_out: &wgpu::TextureView,
    sample_buf: &wgpu::Buffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("LUMANR1N BG"),
        layout: bgl,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: uni.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(rgb_in),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(u_in),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(p_in),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::TextureView(u_out),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: wgpu::BindingResource::TextureView(rgb_out),
            },
            wgpu::BindGroupEntry {
                binding: 6,
                resource: sample_buf.as_entire_binding(),
            },
        ],
    })
}

/// Runs the replacement Luma-NR (and optional Luminance-Guided Chroma NR) on `input_view`,
/// returning a new linear RGB texture + view of size `(width, height)`.
pub fn denoise_input_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    input_view: &wgpu::TextureView,
    width: u32,
    height: u32,
    global: &GlobalAdjustments,
    cfg: &StudyConfig,
) -> Result<(wgpu::Texture, wgpu::TextureView), String> {
    let pipes = get_pipelines(device);
    let luma_a = global.luma_noise_reduction.clamp(0.0, 1.0);
    let slider_scale = (luma_a / 0.15).max(0.0).sqrt();
    // Detail slider (0..1, default 0.5) scales tau2 gently (higher Detail -> lower tau2)
    let detail_ref = global.noise_detail[0];
    let detail_mul = if (detail_ref - 0.5).abs() > 1e-4 {
        2.0_f32.powf((0.5 - detail_ref) * 0.7)
    } else {
        1.0
    };
    let contrast_ref = global.noise_detail[1].clamp(0.0, 1.0);

    // 1. Sample evenly spaced 8x8 blocks (up to 64x64 = 4096 blocks) inside 5% margin
    let mx = (width / 20).max(8);
    let my = (height / 20).max(8);
    let span_x = width.saturating_sub(2 * mx + 8).max(8);
    let span_y = height.saturating_sub(2 * my + 8).max(8);
    let nx = (span_x / 8).clamp(1, 64);
    let ny = (span_y / 8).clamp(1, 64);
    let step_x = (span_x / nx).max(8);
    let step_y = (span_y / ny).max(8);
    let n_blocks = (nx * ny) as usize;
    let buf_bytes = (n_blocks * std::mem::size_of::<SampleBlock>()) as u64;

    let sample_buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("LUMANR1N sample_buf"),
        size: buf_bytes,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let read_buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("LUMANR1N sample_read"),
        size: buf_bytes,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });

    let mut uni_data = StudyUniforms {
        width,
        height,
        is_raw: global.is_raw_image,
        shrink_mode: cfg.shrink_mode,
        vst_c: 0.003,
        tau1: cfg.tau1 * slider_scale * cfg.psd_scale,
        tau2: cfg.tau2 * slider_scale * detail_mul * cfg.psd_scale,
        rho: if cfg.rho > 0.0 {
            (cfg.rho + 0.15 * contrast_ref).clamp(0.0, 0.85)
        } else {
            0.0
        },
        guard_lo: cfg.guard_lo,
        guard_hi: cfg.guard_hi,
        guard_sig: 1e-4,
        guard_blend: cfg.guard_blend,
        phase_ox: 0,
        chroma_scale: 1,
        chroma_sig_l: cfg.chroma_sig_l,
        chroma_sig_c: 0.02,
        sample_nx: nx,
        sample_ny: ny,
        sample_step_x: step_x,
        sample_step_y: step_y,
        sample_ox: mx,
        sample_oy: my,
        phase_oy: 0,
        phase_flags: 0,
        psd8: [[0.0; 4]; 16],
    };

    let uni_buf = create_buffer_init(
        device,
        &wgpu::util::BufferInitDescriptor {
            label: Some("LUMANR1N uni"),
            contents: bytemuck::bytes_of(&uni_data),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        },
    );

    // Dispatch Pass 0: sample_blocks + copy to readback
    {
        let bg = make_bg(
            device,
            &pipes.bgl,
            &uni_buf,
            input_view,
            &pipes.dummy_r32_ro_view,
            &pipes.dummy_r32_ro_view,
            &pipes.dummy_r32_wo_view,
            &pipes.dummy_rgba_wo_view,
            &sample_buf,
        );
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("LUMANR1N sample"),
        });
        {
            let mut pass = enc.begin_compute_pass(&Default::default());
            pass.set_pipeline(&pipes.sample_blocks);
            pass.set_bind_group(0, &bg, &[]);
            pass.dispatch_workgroups(nx.div_ceil(8), ny.div_ceil(8), 1);
        }
        enc.copy_buffer_to_buffer(&sample_buf, 0, &read_buf, 0, buf_bytes);
        queue.submit(Some(enc.finish()));
    }

    let (tx, rx) = std::sync::mpsc::channel();
    read_buf
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
    let _ = device.poll(wgpu::PollType::wait_indefinitely());
    rx.recv()
        .map_err(|_| "LUMANR1N sample readback recv failed".to_string())?
        .map_err(|e| format!("LUMANR1N sample map failed: {e:?}"))?;

    let est = {
        let data = read_buf
            .slice(..)
            .get_mapped_range()
            .map_err(|e| format!("LUMANR1N mapped range failed: {e:?}"))?;
        let blocks: &[SampleBlock] = bytemuck::cast_slice(&data);
        estimate_noise_from_blocks(blocks, nx as usize, ny as usize, cfg.psd_floor)
    };
    read_buf.unmap();

    uni_data.vst_c = est.vst_c;
    uni_data.guard_sig = est.guard_sig;
    for k in 0..64 {
        uni_data.psd8[k / 4][k % 4] = est.psd8[k];
    }
    if cfg.debug_log {
        let mut ac: Vec<f32> = est.psd8[1..64].to_vec();
        let med_ac = median_f32(&mut ac);
        eprintln!(
            "[LUMANR1N] {}x{} vst_c={:.5} med_psd={:.5} psd_lo={:.5} psd_hi={:.5} guard_sig={:.5} c_sig={:.5}",
            width,
            height,
            est.vst_c,
            med_ac,
            est.psd8[1],
            est.psd8[63],
            est.guard_sig,
            est.chroma_sig_c
        );
    }

    queue.write_buffer(&uni_buf, 0, bytemuck::bytes_of(&uni_data));

    // Allocate transient R32Float VST textures (U, pilot, out) & ping-pong Rgba32Float textures
    let tex_u = create_r32_tex(device, width, height, "LUMANR1N U");
    let view_u = tex_u.create_view(&Default::default());
    let tex_p = create_r32_tex(device, width, height, "LUMANR1N P");
    let view_p = tex_p.create_view(&Default::default());
    let tex_out_u = create_r32_tex(device, width, height, "LUMANR1N U_out");
    let view_out_u = tex_out_u.create_view(&Default::default());
    let tex_rgb_a = create_rgba32_tex(device, width, height, "LUMANR1N RGB_A");
    let view_rgb_a = tex_rgb_a.create_view(&Default::default());
    let tex_rgb_b = create_rgba32_tex(device, width, height, "LUMANR1N RGB_B");
    let view_rgb_b = tex_rgb_b.create_view(&Default::default());

    let wg16_x = width.div_ceil(16);
    let wg16_y = height.div_ceil(16);
    let step = if cfg.stride >= 4 { 4u32 } else { 2u32 };

    #[allow(clippy::too_many_arguments)]
    let encode_phased = |enc: &mut wgpu::CommandEncoder,
                         pipeline: &wgpu::ComputePipeline,
                         u_in: &wgpu::TextureView,
                         p_in: &wgpu::TextureView,
                         u_out: &wgpu::TextureView| {
        let mut phases: Vec<(u32, u32)> = Vec::new();
        let mut py = 0u32;
        while py < 8 {
            let mut px = 0u32;
            while px < 8 {
                phases.push((px, py));
                px += step;
            }
            py += step;
        }
        let n_phases = phases.len();
        for (idx, &(px, py)) in phases.iter().enumerate() {
            let ox = if px == 0 { 0i32 } else { px as i32 - 8 };
            let oy = if py == 0 { 0i32 } else { py as i32 - 8 };
            let n_bx = if px == 0 {
                width.div_ceil(8)
            } else {
                (width + 8 - px).div_ceil(8)
            };
            let n_by = if py == 0 {
                height.div_ceil(8)
            } else {
                (height + 8 - py).div_ceil(8)
            };
            let is_first = idx == 0;
            let is_last = idx + 1 == n_phases;
            let mut p_uni = uni_data;
            p_uni.phase_ox = ox;
            p_uni.phase_oy = oy;
            p_uni.phase_flags =
                (if is_first { 1u32 } else { 0u32 }) | (if is_last { 2u32 } else { 0u32 });
            let p_buf = create_buffer_init(
                device,
                &wgpu::util::BufferInitDescriptor {
                    label: Some("LUMANR1N phase uni"),
                    contents: bytemuck::bytes_of(&p_uni),
                    usage: wgpu::BufferUsages::UNIFORM,
                },
            );
            // Ping-pong acc_a / acc_b: even idx writes A (reads B), odd idx writes B (reads A)
            let (acc_in, acc_out) = if idx % 2 == 0 {
                (&view_rgb_b, &view_rgb_a)
            } else {
                (&view_rgb_a, &view_rgb_b)
            };
            let bg = make_bg(
                device,
                &pipes.bgl,
                &p_buf,
                if is_first { input_view } else { acc_in },
                u_in,
                p_in,
                if is_last {
                    u_out
                } else {
                    &pipes.dummy_r32_wo_view
                },
                if is_last {
                    &pipes.dummy_rgba_wo_view
                } else {
                    acc_out
                },
                &pipes.dummy_sample_buf,
            );
            let mut pass = enc.begin_compute_pass(&Default::default());
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &bg, &[]);
            pass.dispatch_workgroups(n_bx, n_by, 1);
        }
    };

    // Encode all Luma-NR + optional Chroma-NR passes into ONE command buffer!
    let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("LUMANR1N luma"),
    });

    // Pass 1: vst_extract
    {
        let bg = make_bg(
            device,
            &pipes.bgl,
            &uni_buf,
            input_view,
            &pipes.dummy_r32_ro_view,
            &pipes.dummy_r32_ro_view,
            &view_u,
            &pipes.dummy_rgba_wo_view,
            &pipes.dummy_sample_buf,
        );
        let mut pass = enc.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipes.vst_extract);
        pass.set_bind_group(0, &bg, &[]);
        pass.dispatch_workgroups(wg16_x, wg16_y, 1);
    }

    // Pass 2: Stage-1 Pilot DCT1 -> view_p
    encode_phased(
        &mut enc,
        &pipes.dct1,
        &view_u,
        &pipes.dummy_r32_ro_view,
        &view_p,
    );

    // Pass 3: Stage-2 Empirical Wiener (DCT2W or BM3D-lite) -> view_out_u
    let final_u_view = match cfg.mode {
        StudyMode::Dct1 => &view_p,
        StudyMode::Dct2w => {
            encode_phased(&mut enc, &pipes.dct2w, &view_u, &view_p, &view_out_u);
            &view_out_u
        }
        StudyMode::Bm3d => {
            encode_phased(&mut enc, &pipes.bm3d_gather, &view_u, &view_p, &view_out_u);
            &view_out_u
        }
    };

    // Pass 4: Recombine denoised VST luminance + optional rho fine-grain return -> view_rgb_a
    {
        let bg = make_bg(
            device,
            &pipes.bgl,
            &uni_buf,
            input_view,
            &view_u,
            final_u_view,
            &pipes.dummy_r32_wo_view,
            &view_rgb_a,
            &pipes.dummy_sample_buf,
        );
        let mut pass = enc.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipes.recombine_luma);
        pass.set_bind_group(0, &bg, &[]);
        pass.dispatch_workgroups(wg16_x, wg16_y, 1);
    }

    // Optional Pass 5: Multi-scale À-Trous Luminance-Guided Chroma NR (in same command buffer!)
    let mut cur_is_a = true;
    if cfg.chroma && global.color_noise_reduction > 0.001 {
        let mut ac_for_c: Vec<f32> = est.psd8[1..64].to_vec();
        let med_l_sig = median_f32(&mut ac_for_c).max(1e-4);
        let color_scale = (global.color_noise_reduction / 0.25).clamp(0.2, 2.0).sqrt();
        let base_sig_c = est.chroma_sig_c * cfg.chroma_sig_c_mul * color_scale;
        // Scale-invariant luminance guide: if csigl >= 0.2 treat as multiplier of med_l_sig, else raw VST units
        let base_sig_l = if cfg.chroma_sig_l >= 0.2 {
            med_l_sig * cfg.chroma_sig_l
        } else {
            cfg.chroma_sig_l
        };
        let scales: &[i32] = if cfg.chroma_scales >= 6 {
            &[1, 2, 4, 8, 16, 24]
        } else {
            &[1, 2, 4, 8, 16]
        };
        for &sc in scales {
            let mut step_uni = uni_data;
            step_uni.is_raw = 1; // RGB_A/B are already linear working RGB
            step_uni.chroma_scale = sc;
            step_uni.chroma_sig_l = base_sig_l;
            step_uni.chroma_sig_c = base_sig_c / (sc as f32).powf(0.35);
            let step_buf = create_buffer_init(
                device,
                &wgpu::util::BufferInitDescriptor {
                    label: Some("LUMANR1N chroma step uni"),
                    contents: bytemuck::bytes_of(&step_uni),
                    usage: wgpu::BufferUsages::UNIFORM,
                },
            );
            let (src_v, dst_v) = if cur_is_a {
                (&view_rgb_a, &view_rgb_b)
            } else {
                (&view_rgb_b, &view_rgb_a)
            };
            let bg = make_bg(
                device,
                &pipes.bgl,
                &step_buf,
                src_v,
                final_u_view,
                &pipes.dummy_r32_ro_view,
                &pipes.dummy_r32_wo_view,
                dst_v,
                &pipes.dummy_sample_buf,
            );
            let mut pass = enc.begin_compute_pass(&Default::default());
            pass.set_pipeline(&pipes.atrous_chroma);
            pass.set_bind_group(0, &bg, &[]);
            pass.dispatch_workgroups(wg16_x, wg16_y, 1);
            cur_is_a = !cur_is_a;
        }
    }
    queue.submit(Some(enc.finish()));

    if cur_is_a {
        Ok((tex_rgb_a, view_rgb_a))
    } else {
        Ok((tex_rgb_b, view_rgb_b))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu_processing::{GpuContext, GpuProcessor, RenderOutputPrecision, RenderRequest};
    use crate::image_processing::get_all_adjustments_from_json;
    use serde_json::json;
    use std::time::Instant;
    use wgpu::util::DeviceExt;

    fn make_noisy_linear_texture(
        context: &GpuContext,
        w: u32,
        h: u32,
    ) -> (wgpu::Texture, wgpu::TextureView, f32) {
        let mut state = 0x1234_5678_9ABC_DEF0u64;
        let mut next_u = || -> f32 {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((state >> 40) as f32 + 0.5) / (1u64 << 24) as f32
        };
        let n = (w as usize) * (h as usize);
        let mut data = vec![half::f16::ZERO; n * 4];
        for y in 0..h as usize {
            let base = if y < (h as usize) / 2 {
                0.18f32
            } else {
                0.45f32
            };
            for x in 0..w as usize {
                let u1 = next_u().max(1e-6);
                let u2 = next_u();
                let g = (-2.0 * u1.ln()).sqrt() * (std::f32::consts::TAU * u2).cos();
                let sig = (base * 0.0005 + 1.5e-5).sqrt();
                let v = (base + sig * g).max(0.0);
                let i = (y * w as usize + x) * 4;
                let hf = half::f16::from_f32(v);
                data[i] = hf;
                data[i + 1] = hf;
                data[i + 2] = hf;
                data[i + 3] = half::f16::ONE;
            }
        }
        let tex = context.device.create_texture_with_data(
            &context.queue,
            &wgpu::TextureDescriptor {
                label: Some("LUMANR1N timing src"),
                size: wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba16Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            bytemuck::cast_slice(&data),
        );
        let view = tex.create_view(&Default::default());
        (tex, view, 0.012)
    }

    #[test]
    #[ignore = "requires a native GPU; LUMANR1N GPU timing benchmark (24 MP and Fit)"]
    fn lumanr1n_gpu_timing_probe() {
        let context = GpuContext::headless().expect("GPU context");
        context.device.on_uncaptured_error(Arc::new(|err| {
            panic!("WGPU uncaptured error during LUMANR1N benchmark: {err}");
        }));
        let sizes = [
            ("Fit_2304x1536", 2304u32, 1536u32),
            ("Full_24MP_6000x4000", 6000u32, 4000u32),
        ];

        for (label, w, h) in sizes {
            let (_tex, view, noise) = make_noisy_linear_texture(&context, w, h);
            let mut adj = get_all_adjustments_from_json(
                &json!({"sharpness": 40, "lumaNoiseReduction": 15, "colorNoiseReduction": 25}),
                true,
                None,
            );
            adj.global.noise_level = noise;
            adj.global.luma_nr_noise = noise;
            adj.uniforms.global.noise_level = noise;
            adj.uniforms.global.luma_nr_noise = noise;

            // Standalone NR pass timings (warm, median of 5 runs after 2 warmups)
            let configs: Vec<(&str, StudyConfig)> = vec![
                (
                    "DCT1_s2",
                    StudyConfig {
                        mode: StudyMode::Dct1,
                        stride: 2,
                        ..Default::default()
                    },
                ),
                (
                    "DCT2W_s2",
                    StudyConfig {
                        mode: StudyMode::Dct2w,
                        stride: 2,
                        ..Default::default()
                    },
                ),
                (
                    "DCT2W_s4",
                    StudyConfig {
                        mode: StudyMode::Dct2w,
                        stride: 4,
                        ..Default::default()
                    },
                ),
                (
                    "BM3D_s2",
                    StudyConfig {
                        mode: StudyMode::Bm3d,
                        stride: 2,
                        ..Default::default()
                    },
                ),
                (
                    "BM3D_s4",
                    StudyConfig {
                        mode: StudyMode::Bm3d,
                        stride: 4,
                        ..Default::default()
                    },
                ),
                (
                    "DCT2W_s2+Chroma6",
                    StudyConfig {
                        mode: StudyMode::Dct2w,
                        stride: 2,
                        chroma: true,
                        chroma_scales: 6,
                        chroma_sig_l: 1.1,
                        chroma_sig_c_mul: 2.6,
                        ..Default::default()
                    },
                ),
                (
                    "BM3D_s4+Chroma6",
                    StudyConfig {
                        mode: StudyMode::Bm3d,
                        stride: 4,
                        chroma: true,
                        chroma_scales: 6,
                        chroma_sig_l: 1.1,
                        chroma_sig_c_mul: 2.6,
                        ..Default::default()
                    },
                ),
            ];

            // Helper to truly wait for all submitted Metal/Vulkan GPU work to finish!
            let sync_gpu = || {
                let (tx, rx) = std::sync::mpsc::channel();
                context.queue.on_submitted_work_done(move || {
                    let _ = tx.send(());
                });
                let _ = context.device.poll(wgpu::PollType::wait_indefinitely());
                let _ = rx.recv();
            };

            println!("=== STANDALONE GPU NR TIME: {label} ({w}x{h}) ===");
            for (cname, cfg) in &configs {
                // Warmup 2x
                for _ in 0..2 {
                    let _ = denoise_input_texture(
                        &context.device,
                        &context.queue,
                        &view,
                        w,
                        h,
                        &adj.uniforms.global,
                        cfg,
                    )
                    .unwrap();
                    sync_gpu();
                }
                let mut ms = Vec::new();
                for _ in 0..5 {
                    let t0 = Instant::now();
                    let _ = denoise_input_texture(
                        &context.device,
                        &context.queue,
                        &view,
                        w,
                        h,
                        &adj.uniforms.global,
                        cfg,
                    )
                    .unwrap();
                    sync_gpu();
                    ms.push(t0.elapsed().as_secs_f64() * 1000.0);
                }
                ms.sort_by(f64::total_cmp);
                println!(
                    "  {cname:18}: median={:6.2} ms (min={:6.2}, max={:6.2})",
                    ms[2], ms[0], ms[4]
                );
            }

            // Also measure full GpuProcessor::run (today's baseline vs L0 vs new NR!)
            let proc = GpuProcessor::new(context.clone(), w, h).unwrap();
            let measure_full = |name: &str, luma: i32, color: i32, env_val: Option<&str>| {
                unsafe {
                    match env_val {
                        Some(v) => std::env::set_var("RAWTONIC_LUMANR1N", v),
                        None => std::env::remove_var("RAWTONIC_LUMANR1N"),
                    }
                }
                let run_once = || {
                    let mut a = get_all_adjustments_from_json(
                        &json!({"sharpness": 40, "lumaNoiseReduction": luma, "colorNoiseReduction": color}),
                        true,
                        None,
                    );
                    a.global.noise_level = noise;
                    a.global.luma_nr_noise = noise;
                    a.uniforms.global.noise_level = noise;
                    a.uniforms.global.luma_nr_noise = noise;
                    let _ = proc
                        .run(
                            &view,
                            w,
                            h,
                            RenderRequest {
                                adjustments: a,
                                mask_bitmaps: &[],
                                lut: None,
                                roi: None,
                            },
                            false,
                            RenderOutputPrecision::SixteenBit,
                        )
                        .unwrap();
                };
                for _ in 0..2 {
                    run_once();
                }
                let mut ms = Vec::new();
                for _ in 0..5 {
                    let t0 = Instant::now();
                    run_once();
                    ms.push(t0.elapsed().as_secs_f64() * 1000.0);
                }
                ms.sort_by(f64::total_cmp);
                println!(
                    "  FULL {name:20}: median={:6.2} ms (min={:6.2}, max={:6.2})",
                    ms[2], ms[0], ms[4]
                );
            };
            println!("=== FULL PIPELINE (16-bit readback): {label} ===");
            measure_full("main_L0_C25", 0, 25, None);
            measure_full("main_L15_C25 (today)", 15, 25, None);
            measure_full("DCT2W_s2_L15_C25", 15, 25, Some("mode=dct2w,stride=2"));
            measure_full("DCT2W_s4_L15_C25", 15, 25, Some("mode=dct2w,stride=4"));
            measure_full("BM3D_s2_L15_C25", 15, 25, Some("mode=bm3d,stride=2"));
            measure_full("BM3D_s4_L15_C25", 15, 25, Some("mode=bm3d,stride=4"));
            measure_full(
                "DCT2W_s2+Chroma6",
                15,
                25,
                Some(
                    "mode=dct2w,stride=2,tau1=3.7,tau2=1.15,rho=0.25,pfloor=0.50,glo=7.5,ghi=10.5,gbl=0.75,chroma=1,csigl=1.1,csigc=2.6,cscales=6",
                ),
            );
            measure_full(
                "BM3D_s4+Chroma6",
                15,
                25,
                Some(
                    "mode=bm3d,stride=4,tau1=3.7,tau2=1.15,rho=0.25,pfloor=0.50,glo=7.5,ghi=10.5,gbl=0.75,chroma=1,csigl=1.1,csigc=2.6,cscales=6",
                ),
            );
            unsafe {
                std::env::remove_var("RAWTONIC_LUMANR1N");
            }
        }
    }
}
