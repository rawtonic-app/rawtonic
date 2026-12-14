// SPDX-License-Identifier: AGPL-3.0-or-later
//! Study-only GPU Luma-NR replacement (`LUMANR1N` / `LUMANR2`).
//!
//! Strictly inactive unless `RAWTONIC_LUMANR1N` is set in the environment.
//! Provides:
//! - Analytic Shot+Read VST (`u = sqrt(max(Y + c, 0))`) fitted blindly from sampled 8x8 blocks
//! - Blind 63-frequency 8x8 colored DCT noise PSD (handles Bayer and X-Trans `smooth_fine_grain`)
//! - Disjoint-phase 2D-Hann WGSL compute implementations (`dct1`, `dct2w`, `bm3d`)
//! - Half-resolution coarse pass (`cmode=1` DCT2W_s4 / `cmode=2` BM3D_s4) against 2-8 px mottle
//! - Exact 2-detector sub-pixel star (`beyond_5x5`) & coherent 2x2 light (`top2_8`) guard
//! - Production-equivalent NRDOT1 5x5 lone-dot shape clamp + `sharpen_keep` gate
//! - Gentler slider curve above NR 40 for 2x2 lights at NR 100
//! - Real Metal/Vulkan GPU timing benchmark (`lumanr1n_gpu_timing_probe`) for 24 MP and Fit.

use rawtonic_rawdecode::gpu_util::create_buffer_init;
use std::sync::{Arc, OnceLock};

use crate::image_processing::GlobalAdjustments;

const SHADER_SRC: &str = include_str!("shaders/lumanr1n_study.wgsl");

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
    pub shrink_mode: u32,
    pub stride: u32,
    pub rho: f32,
    pub guard_lo: f32,
    pub guard_hi: f32,
    pub guard_blend: f32,
    pub coh_lo: f32,
    pub coh_hi: f32,
    pub dot_strength: f32,
    pub dot_margin: f32,
    pub sharpen_gate: bool,
    pub coarse_mode: u32, // 0=off, 1=half-res DCT2W_s4, 2=half-res BM3D_s4
    pub coarse_mix: f32,
    pub coarse_tau1: f32,
    pub coarse_tau2: f32,
    pub soft_hi: f32,
    pub chroma: bool,
    pub chroma_sig_l: f32,
    pub chroma_sig_c_mul: f32,
    pub chroma_scales: u32,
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
            tau1: 3.5,
            tau2: 1.15,
            shrink_mode: 0,
            stride: 4,
            rho: 0.30,
            guard_lo: 6.5,
            guard_hi: 9.0,
            guard_blend: 0.85,
            coh_lo: 3.8,
            coh_hi: 5.8,
            dot_strength: 1.0,
            dot_margin: 1.0,
            sharpen_gate: true,
            coarse_mode: 1,
            coarse_mix: 1.0,
            coarse_tau1: 3.0,
            coarse_tau2: 1.25,
            soft_hi: 0.35,
            chroma: false,
            chroma_sig_l: 1.1,
            chroma_sig_c_mul: 2.6,
            chroma_scales: 6,
            psd_scale: 1.0,
            psd_floor: 0.50,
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
            "cohlo" => {
                if let Ok(x) = v.parse() {
                    cfg.coh_lo = x;
                }
            }
            "cohhi" => {
                if let Ok(x) = v.parse() {
                    cfg.coh_hi = x;
                }
            }
            "dot" => {
                if let Ok(x) = v.parse() {
                    cfg.dot_strength = x;
                }
            }
            "dotm" => {
                if let Ok(x) = v.parse() {
                    cfg.dot_margin = x;
                }
            }
            "shgate" => {
                cfg.sharpen_gate = v != "0";
            }
            "cmode" => {
                if let Ok(x) = v.parse() {
                    cfg.coarse_mode = x;
                }
            }
            "cmix" => {
                if let Ok(x) = v.parse() {
                    cfg.coarse_mix = x;
                }
            }
            "ctau1" => {
                if let Ok(x) = v.parse() {
                    cfg.coarse_tau1 = x;
                }
            }
            "ctau2" => {
                if let Ok(x) = v.parse() {
                    cfg.coarse_tau2 = x;
                }
            }
            "softhi" => {
                if let Ok(x) = v.parse() {
                    cfg.soft_hi = x;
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
    coh_lo: f32,
    coh_hi: f32,
    dot_strength: f32,
    dot_margin: f32,
    coarse_mix: f32,
    med_psd: f32,
    half_width: u32,
    half_height: u32,
    psd8: [[f32; 4]; 16],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct SampleBlock {
    meta: [f32; 4],
    extra: [f32; 4],
    pix: [f32; 64],
}

pub struct StudyPipelines {
    bgl: wgpu::BindGroupLayout,
    sample_blocks: wgpu::ComputePipeline,
    sample_blocks_r32: wgpu::ComputePipeline,
    vst_extract: wgpu::ComputePipeline,
    downsample_2x: wgpu::ComputePipeline,
    pack_half_delta: wgpu::ComputePipeline,
    dct1: wgpu::ComputePipeline,
    dct2w: wgpu::ComputePipeline,
    bm3d_gather: wgpu::ComputePipeline,
    combine_coarse_rho: wgpu::ComputePipeline,
    recombine_luma: wgpu::ComputePipeline,
    atrous_chroma: wgpu::ComputePipeline,
    dummy_r32_ro_view: wgpu::TextureView,
    dummy_r32_wo_view: wgpu::TextureView,
    dummy_rgba_ro_view: wgpu::TextureView,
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
        let dummy_r32_ro = create_r32_tex(device, 1, 1, "LUMANR1N dummy_r32_ro");
        let dummy_r32_ro_view = dummy_r32_ro.create_view(&Default::default());
        let dummy_r32_wo = create_r32_tex(device, 1, 1, "LUMANR1N dummy_r32_wo");
        let dummy_r32_wo_view = dummy_r32_wo.create_view(&Default::default());
        let dummy_rgba_ro = create_rgba32_tex(device, 1, 1, "LUMANR1N dummy_rgba_ro");
        let dummy_rgba_ro_view = dummy_rgba_ro.create_view(&Default::default());
        let dummy_rgba_wo = create_rgba32_tex(device, 1, 1, "LUMANR1N dummy_rgba_wo");
        let dummy_rgba_wo_view = dummy_rgba_wo.create_view(&Default::default());
        let dummy_sample_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("LUMANR1N dummy_sample"),
            size: std::mem::size_of::<SampleBlock>() as u64,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        Self {
            bgl,
            sample_blocks: make("sample_blocks_main"),
            sample_blocks_r32: make("sample_blocks_r32_main"),
            vst_extract: make("vst_extract_main"),
            downsample_2x: make("downsample_2x_main"),
            pack_half_delta: make("pack_half_delta_main"),
            dct1: make("dct1_main"),
            dct2w: make("dct2w_main"),
            bm3d_gather: make("bm3d_gather_main"),
            combine_coarse_rho: make("combine_coarse_rho_main"),
            recombine_luma: make("recombine_luma_main"),
            atrous_chroma: make("atrous_chroma_main"),
            dummy_r32_ro_view,
            dummy_r32_wo_view,
            dummy_rgba_ro_view,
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
        return Arc::clone(p);
    }
    let p = Arc::new(StudyPipelines::new(device));
    *guard = Some((key, Arc::clone(&p)));
    p
}

struct EstimatedNoise {
    vst_c: f32,
    psd8: [f32; 64],
    med_psd: f32,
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
        valid_idx.clear();
        for (i, b) in blocks.iter().enumerate() {
            if b.meta[0].is_finite() && b.meta[3] < 0.92 {
                valid_idx.push(i);
            }
        }
    }
    if valid_idx.len() < 16 {
        return EstimatedNoise {
            vst_c: 0.005,
            psd8: [1e-4; 64],
            med_psd: 1e-4,
            guard_sig: 1e-4,
            chroma_sig_c: 0.02,
        };
    }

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
            0.005
        }
    } else {
        0.005
    };

    valid_idx.sort_by(|&a, &b| blocks[a].extra[0].total_cmp(&blocks[b].extra[0]));
    let n_keep = ((valid_idx.len() as f32 * 0.15) as usize)
        .max(24)
        .min(valid_idx.len());
    let flat_idx = &valid_idx[..n_keep];

    let dct = dct8_matrix();
    let mut coeff_abs: Vec<Vec<f32>> = (0..64).map(|_| Vec::with_capacity(n_keep)).collect();
    let mut px_diff_vals: Vec<f32> = Vec::with_capacity(n_keep * 16);
    let mut chroma_lap_vars: Vec<f32> = Vec::with_capacity(n_keep);

    for &bi in flat_idx {
        let b = &blocks[bi];
        chroma_lap_vars.push(b.extra[3]);
        let mut u = [0.0f32; 64];
        for (dst, &src) in u.iter_mut().zip(b.pix.iter()) {
            *dst = (src + vst_c).max(0.0).sqrt();
        }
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
        for r in 0..8 {
            for c in 0..8 {
                let mut s = 0.0f32;
                for n in 0..8 {
                    s += dct[r][n] * tmp[n * 8 + c];
                }
                coeff_abs[r * 8 + c].push(s.abs());
            }
        }
        // Single-pixel VST noise floor from adjacent pixel diffs (matches quiet_quad_sig scale!)
        for r in 1..7usize {
            for c in 1..7usize {
                let d = (u[r * 8 + c] - u[r * 8 + c + 1]).abs() * std::f32::consts::FRAC_1_SQRT_2;
                px_diff_vals.push(d);
            }
        }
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

    let guard_sig = (1.4826 * median_f32(&mut px_diff_vals))
        .max(med_ac * 0.55)
        .max(1e-5);

    let fine_c_var = median_f32(&mut chroma_lap_vars).max(0.0);
    let mut coarse_c_diffs: Vec<f32> = Vec::with_capacity(flat_idx.len());
    for &bi in flat_idx {
        let bx = bi % nx;
        let by = bi / nx;
        if bx + 1 < nx && by < ny {
            let b0 = &blocks[bi];
            let b1 = &blocks[bi + 1];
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
    let chroma_sig_c = fine_c_var.sqrt().max(coarse_c_sig * 2.5).max(0.004);

    EstimatedNoise {
        vst_c,
        psd8,
        med_psd: med_ac.max(1e-5),
        guard_sig,
        chroma_sig_c,
    }
}

/// Estimates the exact 63-bin 8x8 DCT residual PSD directly from half-res R32Float VST blocks.
fn estimate_half_psd_from_blocks(blocks: &[SampleBlock], psd_floor_ratio: f32) -> [f32; 64] {
    let mut valid_idx: Vec<usize> = Vec::with_capacity(blocks.len());
    for (i, b) in blocks.iter().enumerate() {
        if b.meta[0].is_finite() && b.meta[3] < 0.96 {
            valid_idx.push(i);
        }
    }
    if valid_idx.len() < 16 {
        return [1e-5; 64];
    }
    valid_idx.sort_by(|&a, &b| blocks[a].extra[0].total_cmp(&blocks[b].extra[0]));
    let n_keep = ((valid_idx.len() as f32 * 0.15) as usize)
        .max(16)
        .min(valid_idx.len());
    let flat_idx = &valid_idx[..n_keep];
    let dct = dct8_matrix();
    let mut coeff_abs: Vec<Vec<f32>> = (0..64).map(|_| Vec::with_capacity(n_keep)).collect();
    for &bi in flat_idx {
        let u = &blocks[bi].pix;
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
        for r in 0..8 {
            for c in 0..8 {
                let mut s = 0.0f32;
                for n in 0..8 {
                    s += dct[r][n] * tmp[n * 8 + c];
                }
                coeff_abs[r * 8 + c].push(s.abs());
            }
        }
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
    psd8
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

#[allow(clippy::too_many_arguments)]
fn encode_phased(
    device: &wgpu::Device,
    pipes: &StudyPipelines,
    enc: &mut wgpu::CommandEncoder,
    pipeline: &wgpu::ComputePipeline,
    base_uni: &StudyUniforms,
    w: u32,
    h: u32,
    step: u32,
    apply_guard: bool,
    u_in: &wgpu::TextureView,
    p_in: &wgpu::TextureView,
    u_out: &wgpu::TextureView,
    acc_a: &wgpu::TextureView,
    acc_b: &wgpu::TextureView,
) {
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
            w.div_ceil(8)
        } else {
            (w + 8 - px).div_ceil(8)
        };
        let n_by = if py == 0 {
            h.div_ceil(8)
        } else {
            (h + 8 - py).div_ceil(8)
        };
        let is_first = idx == 0;
        let is_last = idx + 1 == n_phases;
        let mut p_uni = *base_uni;
        p_uni.width = w;
        p_uni.height = h;
        p_uni.phase_ox = ox;
        p_uni.phase_oy = oy;
        p_uni.phase_flags = (if is_first { 1u32 } else { 0u32 })
            | (if is_last { 2u32 } else { 0u32 })
            | (if is_last && apply_guard { 8u32 } else { 0u32 });
        let p_buf = create_buffer_init(
            device,
            &wgpu::util::BufferInitDescriptor {
                label: Some("LUMANR1N phase uni"),
                contents: bytemuck::bytes_of(&p_uni),
                usage: wgpu::BufferUsages::UNIFORM,
            },
        );
        let (acc_in, acc_out) = if idx % 2 == 0 {
            (acc_b, acc_a)
        } else {
            (acc_a, acc_b)
        };
        let bg = make_bg(
            device,
            &pipes.bgl,
            &p_buf,
            if is_first {
                &pipes.dummy_rgba_ro_view
            } else {
                acc_in
            },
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
}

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
    // Gentler strength curve above NR 40 (exact match <= 40, softer slope 40..100 for 2x2 lights!)
    let slider_scale = if luma_a <= 0.40 {
        (luma_a / 0.15).max(0.0).sqrt()
    } else {
        (0.40f32 / 0.15).sqrt() + cfg.soft_hi * ((luma_a - 0.40) / 0.60)
    };
    let detail_ref = global.noise_detail[0].clamp(0.0, 1.0);
    let detail_mul = if (detail_ref - 0.5).abs() > 1e-4 {
        2.0_f32.powf((0.5 - detail_ref) * 0.7)
    } else {
        1.0
    };
    let contrast_ref = global.noise_detail[1].clamp(0.0, 1.0);
    // Detail slider modulates 2x2 coherent preservation: Detail 0 -> higher threshold, Detail 100 -> lower
    let coh_scale = (1.0 + 0.50 * (0.5 - detail_ref)).clamp(0.70, 1.30);
    // NRDOT1 fades in up to default NR=15 and tightens margin when Contrast > 0 (NRDOT2 rule)
    let dot_strength = cfg.dot_strength * (luma_a / 0.15).clamp(0.0, 1.0);
    let dot_margin = cfg.dot_margin / (1.0 + 2.5 * contrast_ref);

    let half_w = (width / 2).max(1);
    let half_h = (height / 2).max(1);

    // 1. Sample up to 64x64 = 4096 evenly spaced 8x8 blocks for full-res VST + PSD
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
        vst_c: 0.005,
        tau1: cfg.tau1 * slider_scale * cfg.psd_scale,
        tau2: cfg.tau2 * slider_scale * detail_mul * cfg.psd_scale,
        rho: if cfg.rho > 0.0 {
            (cfg.rho + 0.12 * contrast_ref).clamp(0.0, 0.85)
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
        phase_flags: if cfg.sharpen_gate { 4u32 } else { 0u32 },
        coh_lo: cfg.coh_lo * coh_scale,
        coh_hi: cfg.coh_hi * coh_scale,
        dot_strength,
        dot_margin,
        coarse_mix: if cfg.coarse_mode > 0 {
            cfg.coarse_mix
        } else {
            0.0
        },
        med_psd: 1e-4,
        half_width: half_w,
        half_height: half_h,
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

    // Pass 0A: sample full-res RGB blocks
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
    uni_data.med_psd = est.med_psd;
    for k in 0..64 {
        uni_data.psd8[k / 4][k % 4] = est.psd8[k];
    }
    if cfg.debug_log {
        eprintln!(
            "[LUMANR2] {}x{} vst_c={:.5} med_psd={:.5} psd_lo={:.5} psd_hi={:.5} guard_sig={:.5} scale={:.2}",
            width,
            height,
            est.vst_c,
            est.med_psd,
            est.psd8[1],
            est.psd8[63],
            est.guard_sig,
            slider_scale
        );
    }
    queue.write_buffer(&uni_buf, 0, bytemuck::bytes_of(&uni_data));

    // Allocate full-res transient textures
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

    // Encode full-res Pass 1 (vst_extract), Pass 2 (DCT1 pilot), Pass 3 (BM3D / DCT2W)
    let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("LUMANR2 full-res"),
    });

    // Pass 1: vst_extract -> view_u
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

    // Pass 2: Stage-1 Pilot DCT1 -> view_p (with 2-detector star/2x2 guard)
    encode_phased(
        device,
        &pipes,
        &mut enc,
        &pipes.dct1,
        &uni_data,
        width,
        height,
        step,
        true,
        &view_u,
        &pipes.dummy_r32_ro_view,
        &view_p,
        &view_rgb_a,
        &view_rgb_b,
    );

    // Pass 3: Stage-2 Empirical Wiener -> view_out_u
    let fine_u_view = match cfg.mode {
        StudyMode::Dct1 => &view_p,
        StudyMode::Dct2w => {
            encode_phased(
                device,
                &pipes,
                &mut enc,
                &pipes.dct2w,
                &uni_data,
                width,
                height,
                step,
                false,
                &view_u,
                &view_p,
                &view_out_u,
                &view_rgb_a,
                &view_rgb_b,
            );
            &view_out_u
        }
        StudyMode::Bm3d => {
            encode_phased(
                device,
                &pipes,
                &mut enc,
                &pipes.bm3d_gather,
                &uni_data,
                width,
                height,
                step,
                false,
                &view_u,
                &view_p,
                &view_out_u,
                &view_rgb_a,
                &view_rgb_b,
            );
            &view_out_u
        }
    };

    // Optional Pass 4: Half-resolution coarse pass against 2-8 px mottle (only when coarse_mode > 0 && half_w >= 32)
    let use_coarse = cfg.coarse_mode > 0 && cfg.coarse_mix > 0.001 && half_w >= 32 && half_h >= 32;
    let (_tex_half_delta_opt, half_delta_view_opt) = if use_coarse {
        let tex_uh = create_r32_tex(device, half_w, half_h, "LUMANR2 U_half");
        let view_uh = tex_uh.create_view(&Default::default());
        let tex_ph = create_r32_tex(device, half_w, half_h, "LUMANR2 P_half");
        let view_ph = tex_ph.create_view(&Default::default());
        let tex_oh = create_r32_tex(device, half_w, half_h, "LUMANR2 O_half");
        let view_oh = tex_oh.create_view(&Default::default());
        let tex_ha = create_rgba32_tex(device, half_w, half_h, "LUMANR2 H_A");
        let view_ha = tex_ha.create_view(&Default::default());
        let tex_hb = create_rgba32_tex(device, half_w, half_h, "LUMANR2 H_B");
        let view_hb = tex_hb.create_view(&Default::default());

        // Downsample 2x2 fine_u_view -> view_uh
        {
            let bg = make_bg(
                device,
                &pipes.bgl,
                &uni_buf,
                &pipes.dummy_rgba_ro_view,
                fine_u_view,
                &pipes.dummy_r32_ro_view,
                &view_uh,
                &pipes.dummy_rgba_wo_view,
                &pipes.dummy_sample_buf,
            );
            let mut pass = enc.begin_compute_pass(&Default::default());
            pass.set_pipeline(&pipes.downsample_2x);
            pass.set_bind_group(0, &bg, &[]);
            pass.dispatch_workgroups(half_w.div_ceil(16), half_h.div_ceil(16), 1);
        }

        // Sample up to 32x32 = 1024 blocks from view_uh to measure exact residual half-res PSD!
        let hmx = (half_w / 20).max(4);
        let hmy = (half_h / 20).max(4);
        let hspan_x = half_w.saturating_sub(2 * hmx + 8).max(8);
        let hspan_y = half_h.saturating_sub(2 * hmy + 8).max(8);
        let hnx = (hspan_x / 8).clamp(1, 32);
        let hny = (hspan_y / 8).clamp(1, 32);
        let hstep_x = (hspan_x / hnx).max(8);
        let hstep_y = (hspan_y / hny).max(8);
        let hn_blocks = (hnx * hny) as usize;
        let hbuf_bytes = (hn_blocks * std::mem::size_of::<SampleBlock>()) as u64;

        let hsample_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("LUMANR2 hsample_buf"),
            size: hbuf_bytes,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let hread_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("LUMANR2 hsample_read"),
            size: hbuf_bytes,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let mut hs_uni = uni_data;
        hs_uni.width = half_w;
        hs_uni.height = half_h;
        hs_uni.sample_nx = hnx;
        hs_uni.sample_ny = hny;
        hs_uni.sample_step_x = hstep_x;
        hs_uni.sample_step_y = hstep_y;
        hs_uni.sample_ox = hmx;
        hs_uni.sample_oy = hmy;
        let hs_buf = create_buffer_init(
            device,
            &wgpu::util::BufferInitDescriptor {
                label: Some("LUMANR2 hs_uni"),
                contents: bytemuck::bytes_of(&hs_uni),
                usage: wgpu::BufferUsages::UNIFORM,
            },
        );
        {
            let bg = make_bg(
                device,
                &pipes.bgl,
                &hs_buf,
                &pipes.dummy_rgba_ro_view,
                &view_uh,
                &pipes.dummy_r32_ro_view,
                &pipes.dummy_r32_wo_view,
                &pipes.dummy_rgba_wo_view,
                &hsample_buf,
            );
            let mut pass = enc.begin_compute_pass(&Default::default());
            pass.set_pipeline(&pipes.sample_blocks_r32);
            pass.set_bind_group(0, &bg, &[]);
            pass.dispatch_workgroups(hnx.div_ceil(8), hny.div_ceil(8), 1);
        }
        enc.copy_buffer_to_buffer(&hsample_buf, 0, &hread_buf, 0, hbuf_bytes);
        queue.submit(Some(enc.finish()));

        // Read back 1024 half-res blocks & fit exact 63-bin half-res residual PSD
        let (htx, hrx) = std::sync::mpsc::channel();
        hread_buf
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |res| {
                let _ = htx.send(res);
            });
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        hrx.recv()
            .map_err(|_| "LUMANR2 half sample recv failed".to_string())?
            .map_err(|e| format!("LUMANR2 half sample map failed: {e:?}"))?;
        let h_psd8 = {
            let data = hread_buf
                .slice(..)
                .get_mapped_range()
                .map_err(|e| format!("LUMANR2 half mapped range failed: {e:?}"))?;
            let blocks: &[SampleBlock] = bytemuck::cast_slice(&data);
            estimate_half_psd_from_blocks(blocks, 0.40)
        };
        hread_buf.unmap();

        let mut c_uni = uni_data;
        c_uni.width = half_w;
        c_uni.height = half_h;
        c_uni.tau1 = cfg.coarse_tau1 * slider_scale;
        c_uni.tau2 = cfg.coarse_tau2 * slider_scale * detail_mul;
        c_uni.guard_lo = 0.0;
        c_uni.coh_lo = 0.0;
        for (k, &val) in h_psd8.iter().enumerate() {
            c_uni.psd8[k / 4][k % 4] = val;
        }

        // Start fresh command encoder for half-res coarse pass + Pass 5 + Pass 6!
        enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("LUMANR2 coarse+final"),
        });

        // Half-res pilot DCT1 (stride 4) -> view_ph
        encode_phased(
            device,
            &pipes,
            &mut enc,
            &pipes.dct1,
            &c_uni,
            half_w,
            half_h,
            4,
            false,
            &view_uh,
            &pipes.dummy_r32_ro_view,
            &view_ph,
            &view_ha,
            &view_hb,
        );
        // Half-res Stage 2 (DCT2W_s4 or BM3D_s4) -> view_oh
        let coarse_pipe = if cfg.coarse_mode >= 2 {
            &pipes.bm3d_gather
        } else {
            &pipes.dct2w
        };
        encode_phased(
            device,
            &pipes,
            &mut enc,
            coarse_pipe,
            &c_uni,
            half_w,
            half_h,
            4,
            false,
            &view_uh,
            &view_ph,
            &view_oh,
            &view_ha,
            &view_hb,
        );
        // Pack (U_half_dn - U_half) into view_ha
        {
            let bg = make_bg(
                device,
                &pipes.bgl,
                &uni_buf,
                &pipes.dummy_rgba_ro_view,
                &view_uh,
                &view_oh,
                &pipes.dummy_r32_wo_view,
                &view_ha,
                &pipes.dummy_sample_buf,
            );
            let mut pass = enc.begin_compute_pass(&Default::default());
            pass.set_pipeline(&pipes.pack_half_delta);
            pass.set_bind_group(0, &bg, &[]);
            pass.dispatch_workgroups(half_w.div_ceil(16), half_h.div_ceil(16), 1);
        }
        (Some(tex_ha), Some(view_ha))
    } else {
        (None, None)
    };

    // Pass 5: Combine full-res fine_u + half-res coarse delta + bounded rho + 2-detector star guard -> view_p (reused!)
    // Note: if fine_u_view == &view_p (DCT1 mode), write to view_out_u instead to avoid RO/WO aliasing!
    let pre_dot_view = if cfg.mode == StudyMode::Dct1 {
        &view_out_u
    } else {
        &view_p
    };
    {
        let bg = make_bg(
            device,
            &pipes.bgl,
            &uni_buf,
            half_delta_view_opt
                .as_ref()
                .unwrap_or(&pipes.dummy_rgba_ro_view),
            &view_u,
            fine_u_view,
            pre_dot_view,
            &pipes.dummy_rgba_wo_view,
            &pipes.dummy_sample_buf,
        );
        let mut pass = enc.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipes.combine_coarse_rho);
        pass.set_bind_group(0, &bg, &[]);
        pass.dispatch_workgroups(wg16_x, wg16_y, 1);
    }

    // Pass 6: Production-equivalent NRDOT1 5x5 lone-dot shape clamp + RGB recombine + sharpen_keep (.a) -> view_rgb_a
    {
        let bg = make_bg(
            device,
            &pipes.bgl,
            &uni_buf,
            input_view,
            &view_u,
            pre_dot_view,
            &pipes.dummy_r32_wo_view,
            &view_rgb_a,
            &pipes.dummy_sample_buf,
        );
        let mut pass = enc.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipes.recombine_luma);
        pass.set_bind_group(0, &bg, &[]);
        pass.dispatch_workgroups(wg16_x, wg16_y, 1);
    }

    // Optional Pass 7: Multi-scale À-Trous Luminance-Guided Chroma NR (disabled in LUMANR2)
    let mut cur_is_a = true;
    if cfg.chroma && global.color_noise_reduction > 0.001 {
        let color_scale = (global.color_noise_reduction / 0.25).clamp(0.2, 2.0).sqrt();
        let base_sig_c = est.chroma_sig_c * cfg.chroma_sig_c_mul * color_scale;
        let base_sig_l = if cfg.chroma_sig_l >= 0.2 {
            est.med_psd * cfg.chroma_sig_l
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
            step_uni.is_raw = 1;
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
                pre_dot_view,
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
        let mut seed: u64 = 0x51a7_9f12_34cd_8801;
        let mut next_u = || -> f32 {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            ((seed >> 40) as f32) / ((1u32 << 24) as f32)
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
                let z = (-2.0 * u1.ln()).sqrt() * (std::f32::consts::TAU * u2).cos();
                let g = (base + 0.015 * z).max(0.0);
                let i = (y * (w as usize) + x) * 4;
                data[i] = half::f16::from_f32(g * 1.05);
                data[i + 1] = half::f16::from_f32(g);
                data[i + 2] = half::f16::from_f32(g * 0.95);
                data[i + 3] = half::f16::from_f32(1.0);
            }
        }
        let tex = context.device.create_texture_with_data(
            &context.queue,
            &wgpu::TextureDescriptor {
                label: Some("LUMANR2 Bench Input"),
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
    #[ignore = "requires a native GPU; LUMANR2 GPU timing benchmark (24 MP and Fit)"]
    fn lumanr1n_gpu_timing_probe() {
        let context = GpuContext::headless().expect("GPU context");
        context.device.on_uncaptured_error(Arc::new(|err| {
            panic!("WGPU uncaptured error during LUMANR2 benchmark: {err}");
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

            let configs: Vec<(&str, StudyConfig)> = vec![
                (
                    "BM3D_s4_noCoarse",
                    StudyConfig {
                        mode: StudyMode::Bm3d,
                        stride: 4,
                        coarse_mode: 0,
                        ..Default::default()
                    },
                ),
                (
                    "BM3D_s4+C1_DCT2W",
                    StudyConfig {
                        mode: StudyMode::Bm3d,
                        stride: 4,
                        coarse_mode: 1,
                        ..Default::default()
                    },
                ),
                (
                    "BM3D_s4+C2_BM3D",
                    StudyConfig {
                        mode: StudyMode::Bm3d,
                        stride: 4,
                        coarse_mode: 2,
                        ..Default::default()
                    },
                ),
                (
                    "BM3D_s4+C1+Chroma6",
                    StudyConfig {
                        mode: StudyMode::Bm3d,
                        stride: 4,
                        coarse_mode: 1,
                        chroma: true,
                        ..Default::default()
                    },
                ),
            ];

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
            measure_full(
                "BM3D_s4_noCoarse",
                15,
                25,
                Some("mode=bm3d,stride=4,cmode=0"),
            );
            measure_full(
                "BM3D_s4+C1_DCT2W",
                15,
                25,
                Some("mode=bm3d,stride=4,cmode=1"),
            );
            measure_full(
                "BM3D_s4+C2_BM3D",
                15,
                25,
                Some("mode=bm3d,stride=4,cmode=2"),
            );
            measure_full(
                "BM3D_s4+C1+Chroma6",
                15,
                25,
                Some("mode=bm3d,stride=4,cmode=1,chroma=1,csigl=1.1,csigc=2.6,cscales=6"),
            );
            unsafe {
                std::env::remove_var("RAWTONIC_LUMANR1N");
            }
        }
    }
}
