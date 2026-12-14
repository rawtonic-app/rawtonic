// SPDX-License-Identifier: AGPL-3.0-or-later
//! Study-only X-Trans isolated-dot experiments (XTDOT1N), gated by `RAWTONIC_XTDOT_MODE`.
//! Never alters Bayer mosaics.

use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;

use rayon::prelude::*;

use crate::demosaic::{
    BORDER, Cancel, Cancelled, CfaPattern, DirectionalTables, phase_taps, smooth_fine_grain,
    xtrans_cpu,
};

#[inline]
fn encode(v: f32) -> f32 {
    v.max(0.0).sqrt()
}

#[inline]
fn decode(v: f32) -> f32 {
    let v = v.max(0.0);
    v * v
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    if edge1 <= edge0 {
        return if x >= edge1 { 1.0 } else { 0.0 };
    }
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn luma_sqrt(p: &[f32; 3]) -> f32 {
    encode((p[0] + 2.0 * p[1] + p[2]) * 0.25)
}

fn run_base_xtrans(
    mosaic: &[f32],
    width: usize,
    height: usize,
    cfa: &CfaPattern,
    tables: &DirectionalTables,
    cancelled: Cancel,
) -> Result<Vec<[f32; 3]>, Cancelled> {
    match crate::gpu_demosaic::xtrans(mosaic, width, height, cfa, tables, cancelled) {
        Some(out) => out,
        None => Ok(xtrans_cpu(mosaic, width, height, cfa, tables)),
    }
}

/// Global pixel-scale noise estimate in sqrt-luma (identical to `smooth_fine_grain`).
fn global_sigma_y(y: &[f32], width: usize, height: usize) -> f32 {
    if width < 8 || height < 8 {
        return 0.0;
    }
    let mut deviations: Vec<f32> = (1..height - 1)
        .step_by(7)
        .flat_map(|r| (1..width - 1).step_by(7).map(move |c| (r, c)))
        .map(|(r, c)| {
            let mut sum = 0.0;
            for dr in 0..3 {
                for dc in 0..3 {
                    sum += y[(r + dr - 1) * width + c + dc - 1];
                }
            }
            (y[r * width + c] - sum / 9.0).abs()
        })
        .collect();
    if deviations.is_empty() {
        return 0.0;
    }
    let mid = deviations.len() / 2;
    let (_, median, _) = deviations.select_nth_unstable_by(mid, f32::total_cmp);
    let sigma = 1.4826 * *median;
    if sigma.is_finite() && sigma > 1e-5 {
        sigma
    } else {
        0.0
    }
}

/// Brightness-binned pixel-scale noise in sqrt-luma (16 bins covering y in 0..=1.5).
struct YNoiseProfile {
    global: f32,
    bins: [f32; 16],
}

impl YNoiseProfile {
    fn measure(y: &[f32], width: usize, height: usize) -> Self {
        let global = global_sigma_y(y, width, height);
        let mut buckets: [Vec<f32>; 16] = Default::default();
        for r in (1..height.saturating_sub(1)).step_by(5) {
            for c in (1..width.saturating_sub(1)).step_by(5) {
                let mut sum = 0.0;
                for dr in 0..3 {
                    for dc in 0..3 {
                        sum += y[(r + dr - 1) * width + c + dc - 1];
                    }
                }
                let mean = sum / 9.0;
                let bin = Self::bin(mean);
                buckets[bin].push((y[r * width + c] - mean).abs());
            }
        }
        let mut raw_bins = [None; 16];
        for (i, b) in buckets.iter_mut().enumerate() {
            if b.len() >= 128 {
                let mid = b.len() / 2;
                let (_, med, _) = b.select_nth_unstable_by(mid, f32::total_cmp);
                let s = 1.4826 * *med;
                if s.is_finite() && s > 1e-5 {
                    raw_bins[i] = Some(s);
                }
            }
        }
        let mut bins = [global; 16];
        for i in 0..16 {
            if let Some(s) = raw_bins[i] {
                bins[i] = s;
            } else {
                // Nearest populated bin
                let mut best = None;
                for d in 1..16 {
                    if i >= d && raw_bins[i - d].is_some() {
                        best = raw_bins[i - d];
                        break;
                    }
                    if i + d < 16 && raw_bins[i + d].is_some() {
                        best = raw_bins[i + d];
                        break;
                    }
                }
                if let Some(s) = best {
                    bins[i] = s;
                }
            }
        }
        Self { global, bins }
    }

    #[inline]
    fn bin(v: f32) -> usize {
        ((v / 1.2).clamp(0.0, 0.9999) * 16.0) as usize
    }

    #[inline]
    fn at(&self, v: f32) -> f32 {
        self.bins[Self::bin(v)]
    }
}

fn apply_luma_scale(rgb: &mut [[f32; 3]], y_old: &[f32], y_new: &[f32]) {
    rgb.par_iter_mut()
        .zip(y_old.par_iter().zip(y_new.par_iter()))
        .for_each(|(px, (&yo, &yn))| {
            if yo > 1e-4 {
                let ratio = decode(yn) / decode(yo);
                for ch in px.iter_mut() {
                    *ch *= ratio;
                }
            }
        });
}

fn dump_y_file(path: &Path, y: &[f32], width: usize, height: usize) {
    if let Some(p) = path.parent() {
        let _ = std::fs::create_dir_all(p);
    }
    let mut f = File::create(path).expect("create dump_y file");
    f.write_all(&(width as u32).to_le_bytes()).unwrap();
    f.write_all(&(height as u32).to_le_bytes()).unwrap();
    f.write_all(bytemuck::cast_slice(y)).unwrap();
}

fn load_y_file(path: &Path) -> (usize, usize, Vec<f32>) {
    let mut f = File::open(path).expect("open oracle gt_y file");
    let mut hdr = [0u8; 8];
    f.read_exact(&mut hdr).unwrap();
    let w = u32::from_le_bytes(hdr[0..4].try_into().unwrap()) as usize;
    let h = u32::from_le_bytes(hdr[4..8].try_into().unwrap()) as usize;
    let mut buf = vec![0u8; w * h * 4];
    f.read_exact(&mut buf).unwrap();
    let y: Vec<f32> = bytemuck::cast_slice(&buf).to_vec();
    (w, h, y)
}

/// Oracle ceiling: joint bilateral filter on noisy `y`, guided by aligned clean GT `y_gt`.
fn oracle_gt_filter(
    rgb: &mut [[f32; 3]],
    width: usize,
    height: usize,
    gt_path: &Path,
    dx: f32,
    dy: f32,
    range_mult: f32,
    spatial_sigma: f32,
    radius: isize,
) {
    let y: Vec<f32> = rgb.par_iter().map(luma_sqrt).collect();
    let sigma = global_sigma_y(&y, width, height);
    if sigma <= 1e-5 {
        return;
    }
    let (gw, gh, y_gt_raw) = load_y_file(gt_path);
    assert_eq!((gw, gh), (width, height), "oracle GT dimensions differ");

    // Shift GT by (dx, dy) via bilinear interpolation and match exposure scale in sqrt-luma
    let mut y_gt = vec![0.0f32; width * height];
    y_gt.par_chunks_mut(width).enumerate().for_each(|(r, row)| {
        let sy = (r as f32 - dy).clamp(0.0, (height - 1) as f32);
        let y0 = sy.floor() as usize;
        let y1 = (y0 + 1).min(height - 1);
        let fy = sy - y0 as f32;
        for (c, dst) in row.iter_mut().enumerate() {
            let sx = (c as f32 - dx).clamp(0.0, (width - 1) as f32);
            let x0 = sx.floor() as usize;
            let x1 = (x0 + 1).min(width - 1);
            let fx = sx - x0 as f32;
            let a = y_gt_raw[y0 * width + x0] * (1.0 - fx) + y_gt_raw[y0 * width + x1] * fx;
            let b = y_gt_raw[y1 * width + x0] * (1.0 - fx) + y_gt_raw[y1 * width + x1] * fx;
            *dst = a * (1.0 - fy) + b * fy;
        }
    });

    // Global gain match in sqrt-luma (handles exposure offsets like LouveFire +2.38 EV)
    let (mut num, mut den) = (0.0f64, 0.0f64);
    for i in (0..y.len()).step_by(17) {
        let g = y_gt[i] as f64;
        let n = y[i] as f64;
        if g > 0.05 && g < 0.90 && n < 0.95 {
            num += n * g;
            den += g * g;
        }
    }
    let scale = if den > 1e-6 { (num / den) as f32 } else { 1.0 };

    let range = range_mult * sigma;
    let inv_range = -0.5 / (range * range);
    let inv_spat = -0.5 / (spatial_sigma * spatial_sigma);
    let mut y_new = y.clone();
    let rad = radius as usize;
    y_new
        .par_chunks_mut(width)
        .enumerate()
        .for_each(|(r, row)| {
            if r < rad || r + rad >= height {
                return;
            }
            for c in rad..width - rad {
                let g0 = y_gt[r * width + c] * scale;
                let (mut sum, mut wsum) = (0.0f32, 0.0f32);
                for dr in -radius..=radius {
                    let rr = (r as isize + dr) as usize;
                    for dc in -radius..=radius {
                        let cc = (c as isize + dc) as usize;
                        let d2 = (dr * dr + dc * dc) as f32;
                        let dg = y_gt[rr * width + cc] * scale - g0;
                        let w = (d2 * inv_spat + dg * dg * inv_range).exp();
                        sum += y[rr * width + cc] * w;
                        wsum += w;
                    }
                }
                row[c] = if wsum > 0.0 {
                    sum / wsum
                } else {
                    y[r * width + c]
                };
            }
        });
    apply_luma_scale(rgb, &y, &y_new);
}

/// Family 2: Bilateral filter where the center weight is bounded by neighbor agreement
/// (`use_second`: 2nd highest neighbor weight, else max neighbor weight), with star/far guard.
fn sfg_nlm_center(
    rgb: &mut [[f32; 3]],
    width: usize,
    height: usize,
    use_second: bool,
    c_mult: f32,
    range_mult: f32,
    far_k: f32,
    local_noise: bool,
) {
    let y: Vec<f32> = rgb.par_iter().map(luma_sqrt).collect();
    let prof = YNoiseProfile::measure(&y, width, height);
    if prof.global <= 1e-5 {
        return;
    }
    const SPATIAL_SIGMA: f32 = 0.8;
    let w_edge = (-1.0 / (2.0 * SPATIAL_SIGMA * SPATIAL_SIGMA)).exp();
    let w_corner = (-2.0 / (2.0 * SPATIAL_SIGMA * SPATIAL_SIGMA)).exp();
    let offs: [(isize, isize, f32); 8] = [
        (-1, -1, w_corner),
        (-1, 0, w_edge),
        (-1, 1, w_corner),
        (0, -1, w_edge),
        (0, 1, w_edge),
        (1, -1, w_corner),
        (1, 0, w_edge),
        (1, 1, w_corner),
    ];

    let mut y_new = y.clone();
    y_new
        .par_chunks_mut(width)
        .enumerate()
        .for_each(|(r, row)| {
            if r < 2 || r + 2 >= height {
                return;
            }
            for c in 2..width - 2 {
                let center = y[r * width + c];
                let sigma = if local_noise {
                    prof.at(center)
                } else {
                    prof.global
                };
                let range = range_mult * sigma;
                let inv_range = -0.5 / (range * range);

                let mut sum = 0.0f32;
                let mut wsum = 0.0f32;
                let mut max1 = 0.0f32;
                let mut max2 = 0.0f32;
                let mut n_lo = f32::INFINITY;
                let mut n_hi = f32::NEG_INFINITY;
                for &(dr, dc, ws) in &offs {
                    let v = y[(r as isize + dr) as usize * width + (c as isize + dc) as usize];
                    n_lo = n_lo.min(v);
                    n_hi = n_hi.max(v);
                    let d = v - center;
                    let wr = (d * d * inv_range).exp();
                    let w = ws * wr;
                    sum += v * w;
                    wsum += w;
                    if wr > max1 {
                        max2 = max1;
                        max1 = wr;
                    } else if wr > max2 {
                        max2 = wr;
                    }
                }
                let beyond = (center - n_hi).max(n_lo - center).max(0.0);
                let far_keep = if far_k > 0.0 {
                    smoothstep(far_k, far_k + 2.0, beyond / sigma.max(1e-6))
                } else {
                    0.0
                };
                let ref_w = if use_second { max2 } else { max1 };
                let w_c = ((c_mult * ref_w).min(1.0) * (1.0 - far_keep) + far_keep).max(1e-6);
                let smoothed = (sum + w_c * center) / (wsum + w_c);
                row[c] = smoothed;
            }
        });
    apply_luma_scale(rgb, &y, &y_new);
}

#[inline]
fn median4(mut a: [f32; 4]) -> f32 {
    if a[0] > a[1] {
        a.swap(0, 1);
    }
    if a[2] > a[3] {
        a.swap(2, 3);
    }
    let lo = a[0].max(a[2]);
    let hi = a[1].min(a[3]);
    0.5 * (lo + hi)
}

/// Family 3A: Hybrid-directional-median guided bilateral filter (Rangfilter-Führung).
/// Uses a 5x5 outer-ring isolation test (exact geometric star/line guard) + far guard so that
/// real edges, 1-px thin lines, and PSF stars keep center-guided bilateral weights, while
/// lone 1-px / 2-px noise spikes are guided by the 4-direction hybrid median (background!).
#[allow(clippy::too_many_arguments)]
fn sfg_hmed_guided(
    rgb: &mut [[f32; 3]],
    width: usize,
    height: usize,
    range_mult: f32,
    lone_lo: f32,
    lone_hi: f32,
    far_k: f32,
    local_noise: bool,
    spatial_sigma: f32,
) {
    let y: Vec<f32> = rgb.par_iter().map(luma_sqrt).collect();
    let prof = YNoiseProfile::measure(&y, width, height);
    if prof.global <= 1e-5 {
        return;
    }
    let w_edge = (-1.0 / (2.0 * spatial_sigma * spatial_sigma)).exp();
    let w_corner = (-2.0 / (2.0 * spatial_sigma * spatial_sigma)).exp();
    let spatial = [
        w_corner, w_edge, w_corner, w_edge, 1.0, w_edge, w_corner, w_edge, w_corner,
    ];

    let mut y_new = y.clone();
    y_new
        .par_chunks_mut(width)
        .enumerate()
        .for_each(|(r, row)| {
            if r < 2 || r + 2 >= height {
                return;
            }
            for c in 2..width - 2 {
                let center = y[r * width + c];
                // 3x3 values
                let p00 = y[(r - 1) * width + c - 1];
                let p01 = y[(r - 1) * width + c];
                let p02 = y[(r - 1) * width + c + 1];
                let p10 = y[r * width + c - 1];
                let p12 = y[r * width + c + 1];
                let p20 = y[(r + 1) * width + c - 1];
                let p21 = y[(r + 1) * width + c];
                let p22 = y[(r + 1) * width + c + 1];
                let win = [p00, p01, p02, p10, center, p12, p20, p21, p22];

                // 4 directional 3-tap medians (preserve 1-px lines, corners, edges; reject lone spikes)
                let mh = center.clamp(p10.min(p12), p10.max(p12));
                let mv = center.clamp(p01.min(p21), p01.max(p21));
                let md1 = center.clamp(p00.min(p22), p00.max(p22));
                let md2 = center.clamp(p02.min(p20), p02.max(p20));
                let g_hmed = median4([mh, mv, md1, md2]);

                // 5x5 outer ring mean & range (16 pixels) for geometric isolation test
                let mut ring_sum = 0.0f32;
                let mut ring_lo = f32::INFINITY;
                let mut ring_hi = f32::NEG_INFINITY;
                for dr in -2..=2isize {
                    let rr = (r as isize + dr) as usize;
                    for dc in -2..=2isize {
                        if dr.abs() < 2 && dc.abs() < 2 {
                            continue;
                        }
                        let v = y[rr * width + (c as isize + dc) as usize];
                        ring_sum += v;
                        ring_lo = ring_lo.min(v);
                        ring_hi = ring_hi.max(v);
                    }
                }
                let base = ring_sum * (1.0 / 16.0);

                // Local noise: either global/binned or local quietest-quadrant MAD
                let sigma = if local_noise {
                    prof.at(base)
                } else {
                    prof.global
                };
                let range = range_mult * sigma;
                let inv_range = -0.5 / (range * range);

                // Top-2 and bottom-2 of the 8 inner neighbors
                let mut top1 = f32::NEG_INFINITY;
                let mut top2 = f32::NEG_INFINITY;
                let mut bot1 = f32::INFINITY;
                let mut bot2 = f32::INFINITY;
                for (k, &v) in win.iter().enumerate() {
                    if k == 4 {
                        continue;
                    }
                    if v > top1 {
                        top2 = top1;
                        top1 = v;
                    } else if v > top2 {
                        top2 = v;
                    }
                    if v < bot1 {
                        bot2 = bot1;
                        bot1 = v;
                    } else if v < bot2 {
                        bot2 = v;
                    }
                }

                let bright = center >= base;
                let rise = if bright { center - base } else { base - center };
                let second = if bright { top2 - base } else { base - bot2 };
                let ratio = rise / second.max(1e-6 * rise.max(1e-6));
                let lone = if lone_hi > 0.0 {
                    smoothstep(lone_lo, lone_hi, ratio)
                } else {
                    1.0
                };
                let beyond_ring = (center - ring_hi).max(ring_lo - center).max(0.0);
                let keep_far = if far_k > 0.0 {
                    1.0 - smoothstep(far_k, far_k + 2.0, beyond_ring / sigma.max(1e-6))
                } else {
                    1.0
                };
                let alpha = lone * keep_far;
                let guide = center + alpha * (g_hmed - center);

                let (mut sum, mut wsum) = (0.0f32, 0.0f32);
                for (i, &v) in win.iter().enumerate() {
                    let d = v - guide;
                    let w = spatial[i] * (d * d * inv_range).exp();
                    sum += v * w;
                    wsum += w;
                }
                row[c] = if wsum > 0.0 { sum / wsum } else { center };
            }
        });
    apply_luma_scale(rgb, &y, &y_new);
}

/// Family 3B: Pure rank / alpha-trimmed filter replacing bilateral (edge- & star-gated).
fn sfg_rank_atrim(rgb: &mut [[f32; 3]], width: usize, height: usize, k_edge: f32, far_k: f32) {
    let y: Vec<f32> = rgb.par_iter().map(luma_sqrt).collect();
    let sigma = global_sigma_y(&y, width, height);
    if sigma <= 1e-5 {
        return;
    }
    let mut y_new = y.clone();
    y_new
        .par_chunks_mut(width)
        .enumerate()
        .for_each(|(r, row)| {
            if r < 2 || r + 2 >= height {
                return;
            }
            for c in 2..width - 2 {
                let center = y[r * width + c];
                let mut vals = [
                    y[(r - 1) * width + c - 1],
                    y[(r - 1) * width + c],
                    y[(r - 1) * width + c + 1],
                    y[r * width + c - 1],
                    center,
                    y[r * width + c + 1],
                    y[(r + 1) * width + c - 1],
                    y[(r + 1) * width + c],
                    y[(r + 1) * width + c + 1],
                ];
                vals.sort_unstable_by(f32::total_cmp);
                // Middle 5 values (trim 2 lowest and 2 highest: strong spike rejection)
                let trimmed = (vals[2] + vals[3] + vals[4] + vals[5] + vals[6]) * 0.2;
                // Robust spread of the 3x3 window (vals[7] - vals[1] ignores single outlier)
                let spread = vals[7] - vals[1];
                // Expected spread of 7-of-9 Gaussian order stats ~ 2.0 * sigma
                let edge_gate = 1.0 - smoothstep(k_edge * sigma, (k_edge * 2.0) * sigma, spread);
                // Star guard via far excess from second-extreme
                let beyond = (center - vals[7]).max(vals[1] - center).max(0.0);
                let keep_far = if far_k > 0.0 {
                    1.0 - smoothstep(far_k, far_k + 2.0, beyond / sigma.max(1e-6))
                } else {
                    1.0
                };
                // Also blend trimmed even on moderate texture if center is an isolated spike beyond [vals[1], vals[7]]
                let is_spike = smoothstep(0.5 * sigma, 1.5 * sigma, beyond) * keep_far;
                let blend = edge_gate.max(is_spike);
                row[c] = center + blend * (trimmed - center);
            }
        });
    apply_luma_scale(rgb, &y, &y_new);
}

/// Family 4: 5x5 outer-ring lone-dot clamp in sqrt-luma right inside demosaic.
/// Uses local quietest-quadrant noise + global/binned floor, 2nd-inner-neighbor isolation, and far guard.
fn demosaic_dot_clamp(
    rgb: &mut [[f32; 3]],
    width: usize,
    height: usize,
    margin_k: f32,
    lone_lo: f32,
    lone_hi: f32,
    far_k: f32,
    use_local_quad: bool,
) {
    let y: Vec<f32> = rgb.par_iter().map(luma_sqrt).collect();
    let prof = YNoiseProfile::measure(&y, width, height);
    if prof.global <= 1e-5 {
        return;
    }
    let mut y_new = y.clone();
    y_new
        .par_chunks_mut(width)
        .enumerate()
        .for_each(|(r, row)| {
            if r < 2 || r + 2 >= height {
                return;
            }
            for c in 2..width - 2 {
                let center = y[r * width + c];
                let mut ring_lo = f32::INFINITY;
                let mut ring_hi = f32::NEG_INFINITY;
                let mut ring_sum = 0.0f32;
                let mut top1 = f32::NEG_INFINITY;
                let mut top2 = f32::NEG_INFINITY;
                let mut bot1 = f32::INFINITY;
                let mut bot2 = f32::INFINITY;

                // Also accumulate 4 quadrant variances around ring mean for local noise if enabled
                let mut q_sum = [0.0f32; 4];
                let mut q_sq = [0.0f32; 4];
                for dr in -2..=2isize {
                    let rr = (r as isize + dr) as usize;
                    for dc in -2..=2isize {
                        if dr == 0 && dc == 0 {
                            continue;
                        }
                        let v = y[rr * width + (c as isize + dc) as usize];
                        if dr.abs() == 2 || dc.abs() == 2 {
                            ring_lo = ring_lo.min(v);
                            ring_hi = ring_hi.max(v);
                            ring_sum += v;
                        } else {
                            if v > top1 {
                                top2 = top1;
                                top1 = v;
                            } else if v > top2 {
                                top2 = v;
                            }
                            if v < bot1 {
                                bot2 = bot1;
                                bot1 = v;
                            } else if v < bot2 {
                                bot2 = v;
                            }
                        }
                        if use_local_quad {
                            if dr <= 0 && dc <= 0 {
                                q_sum[0] += v;
                                q_sq[0] += v * v;
                            }
                            if dr <= 0 && dc >= 0 {
                                q_sum[1] += v;
                                q_sq[1] += v * v;
                            }
                            if dr >= 0 && dc <= 0 {
                                q_sum[2] += v;
                                q_sq[2] += v * v;
                            }
                            if dr >= 0 && dc >= 0 {
                                q_sum[3] += v;
                                q_sq[3] += v * v;
                            }
                        }
                    }
                }
                let base = ring_sum * (1.0 / 16.0);
                let mut sig = prof.at(base);
                if use_local_quad {
                    let mut min_var = f32::INFINITY;
                    for q in 0..4 {
                        let m = q_sum[q] * 0.125; // 8 pixels per quadrant (excluding center)
                        let var = (q_sq[q] * 0.125 - m * m).max(0.0);
                        min_var = min_var.min(var);
                    }
                    // Quietest of 4 quadrants of 8 i.i.d. draws biases std down by ~0.74 -> *1.35
                    let local_sig = 1.35 * min_var.sqrt();
                    sig = sig.max(local_sig);
                }
                let margin = margin_k * sig;
                let beyond = (center - ring_hi).max(ring_lo - center);
                if beyond <= margin {
                    continue;
                }
                let bright = center > ring_hi;
                let rise = if bright { center - base } else { base - center };
                let second = if bright { top2 - base } else { base - bot2 };
                let lone = smoothstep(lone_lo, lone_hi, rise / second.max(1e-6 * rise.max(1e-6)));
                let keep_far = if far_k > 0.0 {
                    1.0 - smoothstep(far_k, far_k + 2.0, beyond / sig.max(1e-6))
                } else {
                    1.0
                };
                let share = lone * keep_far;
                if share > 0.0 {
                    let clamped = center.clamp(ring_lo - margin, ring_hi + margin);
                    row[c] = center + share * (clamped - center);
                }
            }
        });
    apply_luma_scale(rgb, &y, &y_new);
}

/// Family 1: Pre-demosaic per-color-plane CFA outlier suppression on white-balanced X-Trans mosaic.
/// Estimates per-color (R, G, B) sqrt-domain noise across 16 brightness bins, checks same-color
/// ±2 neighbors AND cross-color 3x3 isolation so real stars and 1-px lines stay untouched.
fn cfa_suppress_outliers(
    mosaic: &[f32],
    width: usize,
    height: usize,
    cfa: &CfaPattern,
    margin_k: f32,
    cross_lone: f32,
    far_k: f32,
    soft_to_median: bool,
) -> Vec<f32> {
    if width < 10 || height < 10 {
        return mosaic.to_vec();
    }
    let u: Vec<f32> = mosaic.par_iter().map(|&v| encode(v)).collect();

    // Precompute same-color offsets within ±2 for each of the 36 X-Trans phases
    let mut same_offs: Vec<Vec<(isize, isize)>> = Vec::with_capacity(36);
    for r in 0..6isize {
        for c in 0..6isize {
            let own = cfa.color(r, c);
            let mut s = Vec::new();
            for dy in -2..=2isize {
                for dx in -2..=2isize {
                    if dy == 0 && dx == 0 {
                        continue;
                    }
                    if cfa.color(r + dy, c + dx) == own {
                        s.push((dy, dx));
                    }
                }
            }
            same_offs.push(s);
        }
    }

    // Per-color noise profile across 16 sqrt-level bins using nearest same-color pairs
    let mut buckets: [[Vec<f32>; 16]; 3] = Default::default();
    for r in (2..height - 2).step_by(5) {
        for c in (2..width - 2).step_by(5) {
            let own = cfa.color(r as isize, c as isize);
            let phase = (r % 6) * 6 + (c % 6);
            // Nearest same-color neighbor
            let (dy, dx) = same_offs[phase]
                .iter()
                .copied()
                .min_by_key(|&(dy, dx)| dy * dy + dx * dx)
                .unwrap_or((0, 0));
            if dy == 0 && dx == 0 {
                continue;
            }
            let a = u[r * width + c];
            let b = u[(r as isize + dy) as usize * width + (c as isize + dx) as usize];
            let bin = YNoiseProfile::bin(0.5 * (a + b));
            buckets[own][bin].push((a - b).abs());
        }
    }
    let mut sigma_bins = [[0.0f32; 16]; 3];
    for col in 0..3 {
        let mut all_diffs = Vec::new();
        let mut raw = [None; 16];
        for bin in 0..16 {
            let b = &mut buckets[col][bin];
            if b.len() >= 96 {
                let mid = b.len() / 2;
                let (_, med, _) = b.select_nth_unstable_by(mid, f32::total_cmp);
                // std(a - b) = sqrt(2)*sigma -> MAD(a-b) = 0.6745 * sqrt(2) * sigma -> sigma = 1.4826/sqrt(2) * med = 1.0484 * med
                let s = 1.0484 * *med;
                if s.is_finite() && s > 1e-5 {
                    raw[bin] = Some(s);
                }
            }
            all_diffs.extend_from_slice(b);
        }
        let fallback = if !all_diffs.is_empty() {
            let mid = all_diffs.len() / 2;
            let (_, med, _) = all_diffs.select_nth_unstable_by(mid, f32::total_cmp);
            (1.0484 * *med).max(1e-5)
        } else {
            0.0
        };
        for i in 0..16 {
            if let Some(s) = raw[i] {
                sigma_bins[col][i] = s;
            } else {
                let mut best = fallback;
                for d in 1..16 {
                    if i >= d && raw[i - d].is_some() {
                        best = raw[i - d].unwrap();
                        break;
                    }
                    if i + d < 16 && raw[i + d].is_some() {
                        best = raw[i + d].unwrap();
                        break;
                    }
                }
                sigma_bins[col][i] = best;
            }
        }
    }

    let mut out = mosaic.to_vec();
    out.par_chunks_mut(width).enumerate().for_each(|(r, row)| {
        if r < 2 || r + 2 >= height {
            return;
        }
        let mut vals = [0.0f32; 16];
        for c in 2..width - 2 {
            let own = cfa.color(r as isize, c as isize);
            let phase = (r % 6) * 6 + (c % 6);
            let center = u[r * width + c];
            // Don't touch clipped highlights
            if mosaic[r * width + c] >= 0.95 {
                continue;
            }
            let same = &same_offs[phase];
            let mut lo = f32::INFINITY;
            let mut hi = f32::NEG_INFINITY;
            let mut n = 0usize;
            for &(dy, dx) in same {
                let v = u[(r as isize + dy) as usize * width + (c as isize + dx) as usize];
                lo = lo.min(v);
                hi = hi.max(v);
                if n < vals.len() {
                    vals[n] = v;
                    n += 1;
                }
            }
            let sig = sigma_bins[own][YNoiseProfile::bin(0.5 * (lo + hi))];
            if sig <= 1e-5 {
                continue;
            }
            let margin = margin_k * sig;
            let beyond = (center - hi).max(lo - center);
            if beyond <= margin {
                continue;
            }

            // Cross-color isolation test in white-balanced sqrt space (5x5 ring vs 3x3 inner neighbors)
            let mut ring_sum = 0.0f32;
            let mut top1 = f32::NEG_INFINITY;
            let mut top2 = f32::NEG_INFINITY;
            let mut bot1 = f32::INFINITY;
            let mut bot2 = f32::INFINITY;
            for dr in -2..=2isize {
                let rr = (r as isize + dr) as usize;
                for dc in -2..=2isize {
                    if dr == 0 && dc == 0 {
                        continue;
                    }
                    let v = u[rr * width + (c as isize + dc) as usize];
                    if dr.abs() == 2 || dc.abs() == 2 {
                        ring_sum += v;
                    } else {
                        if v > top1 {
                            top2 = top1;
                            top1 = v;
                        } else if v > top2 {
                            top2 = v;
                        }
                        if v < bot1 {
                            bot2 = bot1;
                            bot1 = v;
                        } else if v < bot2 {
                            bot2 = v;
                        }
                    }
                }
            }
            let base = ring_sum * (1.0 / 16.0);
            let bright = center > hi;
            let rise = if bright { center - base } else { base - center };
            let second = if bright { top2 - base } else { base - bot2 };
            let lone = if cross_lone > 0.0 {
                smoothstep(
                    cross_lone,
                    cross_lone + 1.0,
                    rise / second.max(1e-6 * rise.max(1e-6)),
                )
            } else {
                1.0
            };
            let keep_far = if far_k > 0.0 {
                1.0 - smoothstep(far_k, far_k + 2.0, beyond / sig.max(1e-6))
            } else {
                1.0
            };
            let share = lone * keep_far;
            if share > 0.0 {
                let target = if soft_to_median && n > 0 {
                    vals[..n].sort_unstable_by(f32::total_cmp);
                    vals[n / 2]
                } else {
                    center.clamp(lo - margin, hi + margin)
                };
                let new_u = center + share * (target - center);
                row[c] = decode(new_u);
            }
        }
    });
    out
}

/// Family 0/4: X-Trans CPU demosaic with optional refine clamping or 0 refine passes.
fn xtrans_cpu_ablation(
    mosaic: &[f32],
    width: usize,
    height: usize,
    cfa: &CfaPattern,
    tables: &DirectionalTables,
    refine_passes: usize,
    clamp_refine_green: bool,
) -> Vec<[f32; 3]> {
    const TILE: usize = 512;
    const DIRECTIONS: [(isize, isize); 4] = [(0, 1), (1, 0), (1, 1), (1, -1)];
    const EDGE_K: f32 = 0.2;
    const CHROMA_A: f32 = 2.0;
    const CHROMA_B: f32 = 1.0;

    let mut out = vec![[0.0f32; 3]; width * height];
    let tiles_x = width.div_ceil(TILE);
    let tiles_y = height.div_ceil(TILE);
    let ptr = out.as_mut_ptr() as usize;
    let taps = phase_taps(tables);

    (0..tiles_x * tiles_y).into_par_iter().for_each(|index| {
        let ty = index / tiles_x;
        let tx = index % tiles_x;
        let y0 = ty * TILE;
        let x0 = tx * TILE;
        let th = TILE.min(height - y0);
        let tw = TILE.min(width - x0);
        let w = tw + 2 * BORDER;
        let h = th + 2 * BORDER;
        let top = y0 as isize - BORDER as isize;
        let left = x0 as isize - BORDER as isize;
        let n = w * h;
        let mut data = vec![0.0f32; n];
        let mut col = vec![0u8; n];
        for r in 0..h {
            let ay = top + r as isize;
            let cy = ay.clamp(0, height as isize - 1);
            for c in 0..w {
                let ax = left + c as isize;
                let cx = ax.clamp(0, width as isize - 1);
                let color = cfa.color(ay, ax);
                col[r * w + c] = color as u8;
                let raw_v = if ay >= 0 && ax >= 0 && (ay as usize) < height && (ax as usize) < width
                {
                    mosaic[ay as usize * width + ax as usize]
                } else {
                    let mut best = (isize::MAX, 0.0f32);
                    for dy in -6..=6isize {
                        for dx in -6..=6isize {
                            let yy = cy + dy;
                            let xx = cx + dx;
                            if yy >= 0
                                && xx >= 0
                                && (yy as usize) < height
                                && (xx as usize) < width
                                && cfa.color(yy, xx) == color
                            {
                                let d = (yy - ay).pow(2) + (xx - ax).pow(2);
                                if d < best.0 {
                                    best = (d, mosaic[yy as usize * width + xx as usize]);
                                }
                            }
                        }
                    }
                    best.1
                };
                data[r * w + c] = encode(raw_v);
            }
        }
        let phase = |r: usize, c: usize| -> usize {
            let rr = (top + r as isize).rem_euclid(tables.period_h as isize) as usize;
            let cc = (left + c as isize).rem_euclid(tables.period_w as isize) as usize;
            rr * tables.period_w + cc
        };
        let phases: Vec<u8> = (0..n).map(|i| phase(i / w, i % w) as u8).collect();

        // 1. Initial green
        let mut greens: [Vec<f32>; 4] = std::array::from_fn(|_| data.clone());
        let mut g_lo = vec![0.0f32; n];
        let mut g_hi = vec![f32::MAX; n];
        for r in 3..h - 3 {
            for c in 3..w - 3 {
                let i = r * w + c;
                if col[i] == 1 {
                    continue;
                }
                let mut lo = f32::MAX;
                let mut hi = f32::MIN;
                for dy in -1..=1isize {
                    for dx in -1..=1isize {
                        let k = (i as isize + dy * w as isize + dx) as usize;
                        if col[k] == 1 {
                            lo = lo.min(data[k]);
                            hi = hi.max(data[k]);
                        }
                    }
                }
                g_lo[i] = lo;
                g_hi[i] = hi;
                let lines = &tables.green[phases[i] as usize];
                let fallback = if lo <= hi { 0.5 * (lo + hi) } else { 0.0 };
                for (d, &(dy, dx)) in DIRECTIONS.iter().enumerate() {
                    let step = dy * w as isize + dx;
                    let at = |k: isize| data[(i as isize + k * step) as usize];
                    let val = match lines[d] {
                        Some(line) if r >= 6 && r < h - 6 && c >= 6 && c < w - 6 => {
                            let (a, b) = (line.a as f32, line.b as f32);
                            let mut g = (b * at(-line.a) + a * at(line.b)) / (a + b);
                            if let Some((s1, s2)) = line.own {
                                let (f1, f2) = (s1 as f32, s2 as f32);
                                let own_interp = (f2 * at(-s1) + f1 * at(s2)) / (f1 + f2);
                                g += a * b / (f1 * f2) * (data[i] - own_interp);
                            }
                            if lo <= hi {
                                g.clamp(lo, hi)
                            } else {
                                g.max(0.0)
                            }
                        }
                        _ => fallback,
                    };
                    greens[d][i] = val;
                }
            }
        }

        let rb_pass = |greens: &[Vec<f32>; 4], candidates: &mut [Vec<[f32; 3]>; 4]| {
            for d in 0..4 {
                let g = &greens[d];
                let out_c = &mut candidates[d];
                for r in 2..h - 2 {
                    for c in 2..w - 2 {
                        let i = r * w + c;
                        let own = col[i] as usize;
                        let gi = g[i];
                        let pt = &taps[phases[i] as usize][d];
                        let mut px = [0.0f32, gi, 0.0f32];
                        for (slot, x) in [0usize, 2].into_iter().enumerate() {
                            if x == own {
                                px[x] = data[i];
                                continue;
                            }
                            let (mut s, mut wt) = (0.0f32, 0.0f32);
                            for &(oy, ox, geo) in &pt[slot] {
                                let k = (i as isize + oy * w as isize + ox) as usize;
                                let gk = g[k];
                                let scale = EDGE_K * (gk + gi) + 1e-4;
                                let dg = gk - gi;
                                let wgt = geo * scale * scale / (scale * scale + dg * dg);
                                s += wgt * (data[k] - gk);
                                wt += wgt;
                            }
                            px[x] = if wt > 0.0 { (gi + s / wt).max(0.0) } else { gi };
                        }
                        out_c[i] = px;
                    }
                }
            }
        };

        let mut candidates: [Vec<[f32; 3]>; 4] = std::array::from_fn(|_| vec![[0.0f32; 3]; n]);
        rb_pass(&greens, &mut candidates);

        for _ in 0..refine_passes {
            for (d, &(dy, dx)) in DIRECTIONS.iter().enumerate() {
                let step = dy * w as isize + dx;
                for r in 8..h - 8 {
                    for c in 8..w - 8 {
                        let i = r * w + c;
                        let own = col[i] as usize;
                        if own == 1 {
                            continue;
                        }
                        let Some(line) = tables.green[phases[i] as usize][d] else {
                            continue;
                        };
                        let qa = (i as isize - line.a * step) as usize;
                        let qb = (i as isize + line.b * step) as usize;
                        let (a, b) = (line.a as f32, line.b as f32);
                        let da = data[qa] - candidates[d][qa][own];
                        let db = data[qb] - candidates[d][qb][own];
                        let g_new = (data[i] + (b * da + a * db) / (a + b)).max(0.0);
                        greens[d][i] = if clamp_refine_green && g_lo[i] <= g_hi[i] {
                            g_new.clamp(g_lo[i], g_hi[i])
                        } else {
                            g_new
                        };
                    }
                }
            }
            rb_pass(&greens, &mut candidates);
        }

        // Smoothness selection
        let mut lab = vec![[0.0f32; 3]; n];
        let mut roughness: [Vec<f32>; 4] = std::array::from_fn(|_| vec![0.0f32; n]);
        for (d, &(dy, dx)) in DIRECTIONS.iter().enumerate() {
            let cand = &candidates[d];
            for r in 2..h - 2 {
                for c in 2..w - 2 {
                    let i = r * w + c;
                    let [pr, pg, pb] = cand[i];
                    lab[i] = [
                        0.25 * pr + 0.5 * pg + 0.25 * pb,
                        CHROMA_A * (pr - pg),
                        CHROMA_B * (pg - pb),
                    ];
                }
            }
            let step = dy * w as isize + dx;
            let rough = &mut roughness[d];
            for r in 3..h - 3 {
                for c in 3..w - 3 {
                    let i = r * w + c;
                    let a = lab[(i as isize - step) as usize];
                    let b = lab[(i as isize + step) as usize];
                    let m = lab[i];
                    let dl = 2.0 * m[0] - a[0] - b[0];
                    let da = 2.0 * m[1] - a[1] - b[1];
                    let db = 2.0 * m[2] - a[2] - b[2];
                    rough[i] = dl * dl + da * da + db * db;
                }
            }
        }
        let triples: [Vec<f32>; 4] = std::array::from_fn(|d| {
            let rough = &roughness[d];
            let mut t = vec![0.0f32; n];
            for r in 0..h {
                for c in 1..w - 1 {
                    let i = r * w + c;
                    t[i] = rough[i - 1] + rough[i] + rough[i + 1];
                }
            }
            t
        });
        let out_ptr = ptr as *mut [f32; 3];
        for r in 0..th {
            let dst =
                unsafe { std::slice::from_raw_parts_mut(out_ptr.add((y0 + r) * width + x0), tw) };
            let rr = r + BORDER;
            for c in 0..tw {
                let cc = c + BORDER;
                let i = rr * w + cc;
                let mut sums = [0.0f32; 4];
                for (d, triple) in triples.iter().enumerate() {
                    sums[d] = triple[i - w] + triple[i] + triple[i + w];
                }
                let best = sums.iter().cloned().fold(f32::MAX, f32::min);
                let limit = best * 1.5 + 1e-6;
                let mut acc = [0.0f32; 3];
                let mut count = 0.0f32;
                for d in 0..4 {
                    if sums[d] <= limit {
                        for k in 0..3 {
                            acc[k] += candidates[d][i][k];
                        }
                        count += 1.0;
                    }
                }
                let mut px = [acc[0] / count, acc[1] / count, acc[2] / count];
                px[col[i] as usize] = data[i];
                dst[c] = px.map(decode);
            }
        }
    });
    out
}

/// Phase 2A: Line-preserving directional-bounds guide (`g_line`) + bilateral filter.
/// `g_hi = max_d min(a_d, b_d)`, `g_lo = min_d max(a_d, b_d)`, `g_line = center.clamp(g_lo, g_hi)`.
/// Preserves step edges, corners, AND 1-px thin lines / star trails in all 4 orientations;
/// rejects 1-px and 2-px noise spikes; amplitude guard (`far_lo..far_hi` sigma) protects
/// razor-sharp FWHM=1.0-1.3 stars.
fn sfg_line_guided(
    rgb: &mut [[f32; 3]],
    width: usize,
    height: usize,
    range_mult: f32,
    far_lo: f32,
    far_hi: f32,
    spatial_sigma: f32,
    local_noise: bool,
) {
    let y: Vec<f32> = rgb.par_iter().map(luma_sqrt).collect();
    let prof = YNoiseProfile::measure(&y, width, height);
    if prof.global <= 1e-5 {
        return;
    }
    let w_edge = (-1.0 / (2.0 * spatial_sigma * spatial_sigma)).exp();
    let w_corner = (-2.0 / (2.0 * spatial_sigma * spatial_sigma)).exp();
    let spatial = [
        w_corner, w_edge, w_corner, w_edge, 1.0, w_edge, w_corner, w_edge, w_corner,
    ];
    let mut y_new = y.clone();
    y_new
        .par_chunks_mut(width)
        .enumerate()
        .for_each(|(r, row)| {
            if r < 1 || r + 1 >= height {
                return;
            }
            for c in 1..width - 1 {
                let center = y[r * width + c];
                let p00 = y[(r - 1) * width + c - 1];
                let p01 = y[(r - 1) * width + c];
                let p02 = y[(r - 1) * width + c + 1];
                let p10 = y[r * width + c - 1];
                let p12 = y[r * width + c + 1];
                let p20 = y[(r + 1) * width + c - 1];
                let p21 = y[(r + 1) * width + c];
                let p22 = y[(r + 1) * width + c + 1];
                let win = [p00, p01, p02, p10, center, p12, p20, p21, p22];

                let g_hi = p10
                    .min(p12)
                    .max(p01.min(p21))
                    .max(p00.min(p22))
                    .max(p02.min(p20));
                let g_lo = p10
                    .max(p12)
                    .min(p01.max(p21))
                    .min(p00.max(p22))
                    .min(p02.max(p20));
                let g_line = center.clamp(g_lo.min(g_hi), g_lo.max(g_hi));

                let sigma = if local_noise {
                    prof.at(g_line)
                } else {
                    prof.global
                };
                let range = range_mult * sigma;
                let inv_range = -0.5 / (range * range);

                // Amplitude guard: real sharp stars stand far above their directional support (>4.5-6 sigma),
                // whereas 99.9% of Gaussian noise spikes sit at 2.0-4.5 sigma.
                let dev = (center - g_line).abs() / sigma.max(1e-6);
                let keep_far = if far_hi > 0.0 {
                    1.0 - smoothstep(far_lo, far_hi, dev)
                } else {
                    1.0
                };
                let guide = center + keep_far * (g_line - center);

                let (mut sum, mut wsum) = (0.0f32, 0.0f32);
                for (i, &v) in win.iter().enumerate() {
                    let d = v - guide;
                    let w = spatial[i] * (d * d * inv_range).exp();
                    sum += v * w;
                    wsum += w;
                }
                row[c] = if wsum > 0.0 { sum / wsum } else { center };
            }
        });
    apply_luma_scale(rgb, &y, &y_new);
}

/// Phase 2B: Trimmed-variance local 3x3 Wiener filter (linear shrinkage -> ZERO tail stretching!).
/// Drops the single most extreme pixel in 3x3 before computing local variance V_trim, so a lone
/// noise spike sees V_trim ~ sigma^2 and gets linearly smoothed into the 3x3 weighted mean (k -> 0),
/// while edges, 1-px lines, and FWHM>=1.3 stars keep high V_trim (k -> 1). Amplitude guard protects
/// FWHM=1.0 stars.
fn sfg_trimmed_wiener(
    rgb: &mut [[f32; 3]],
    width: usize,
    height: usize,
    noise_mult: f32,
    far_lo: f32,
    far_hi: f32,
    spatial_sigma: f32,
    local_noise: bool,
) {
    let y: Vec<f32> = rgb.par_iter().map(luma_sqrt).collect();
    let prof = YNoiseProfile::measure(&y, width, height);
    if prof.global <= 1e-5 {
        return;
    }
    let w_edge = (-1.0 / (2.0 * spatial_sigma * spatial_sigma)).exp();
    let w_corner = (-2.0 / (2.0 * spatial_sigma * spatial_sigma)).exp();
    let spatial = [
        w_corner, w_edge, w_corner, w_edge, 1.0, w_edge, w_corner, w_edge, w_corner,
    ];
    let w_tot: f32 = spatial.iter().sum();

    let mut y_new = y.clone();
    y_new
        .par_chunks_mut(width)
        .enumerate()
        .for_each(|(r, row)| {
            if r < 1 || r + 1 >= height {
                return;
            }
            for c in 1..width - 1 {
                let center = y[r * width + c];
                let win = [
                    y[(r - 1) * width + c - 1],
                    y[(r - 1) * width + c],
                    y[(r - 1) * width + c + 1],
                    y[r * width + c - 1],
                    center,
                    y[r * width + c + 1],
                    y[(r + 1) * width + c - 1],
                    y[(r + 1) * width + c],
                    y[(r + 1) * width + c + 1],
                ];
                let mut sorted = win;
                sorted.sort_unstable_by(f32::total_cmp);
                let med = sorted[4];
                // Drop whichever of sorted[0] or sorted[8] is furthest from median (1-pixel outlier immunity)
                let drop_hi = (sorted[8] - med) >= (med - sorted[0]);
                let slice = if drop_hi {
                    &sorted[0..8]
                } else {
                    &sorted[1..9]
                };
                let m8: f32 = slice.iter().sum::<f32>() * 0.125;
                let v8: f32 = slice.iter().map(|&v| (v - m8) * (v - m8)).sum::<f32>() * 0.125;

                // Weighted linear 3x3 mean
                let mut lin_sum = 0.0f32;
                for (i, &v) in win.iter().enumerate() {
                    lin_sum += spatial[i] * v;
                }
                let lin_mean = lin_sum / w_tot;

                let sigma = if local_noise {
                    prof.at(med)
                } else {
                    prof.global
                };
                // Variance of 8-of-9 trimmed Gaussian samples is ~0.68 * sigma^2 (empirical scale via noise_mult)
                let nv = (noise_mult * sigma) * (noise_mult * sigma);
                let sig_v = (v8 - nv).max(0.0);
                let mut k = sig_v / (sig_v + nv + 1e-12);

                // Amplitude star guard (protects sharp FWHM=1.0 stars even when 1 pixel dominates)
                if far_hi > 0.0 {
                    let dev = (center - med).abs() / sigma.max(1e-6);
                    let star_k = smoothstep(far_lo, far_hi, dev);
                    k = k.max(star_k);
                }
                row[c] = lin_mean + k * (center - lin_mean);
            }
        });
    apply_luma_scale(rgb, &y, &y_new);
}

/// Phase 2C: Symmetric-pair directional filter using `g_line` + amplitude star guard.
/// Weights each opposite pair (a_d, b_d) by `(a_d - b_d)^2 + (2*guide - a_d - b_d)^2`:
/// - On flat noise (including +4 sigma lone spikes): guide ~ flat mean -> all 4 pairs have high weight ->
///   pure linear smoothing of spikes (zero tail stretching!).
/// - On edges & 1-px lines / star trails: guide == center -> smooths ONLY along the edge/line!
/// - On sharp stars (> far_lo sigma): guide -> center -> all 4 pair weights -> 0 -> 100% preserved!
fn sfg_sympair(
    rgb: &mut [[f32; 3]],
    width: usize,
    height: usize,
    range_mult: f32,
    far_lo: f32,
    far_hi: f32,
    spatial_sigma: f32,
    local_noise: bool,
) {
    let y: Vec<f32> = rgb.par_iter().map(luma_sqrt).collect();
    let prof = YNoiseProfile::measure(&y, width, height);
    if prof.global <= 1e-5 {
        return;
    }
    let w_edge = (-1.0 / (2.0 * spatial_sigma * spatial_sigma)).exp();
    let w_corner = (-2.0 / (2.0 * spatial_sigma * spatial_sigma)).exp();

    let mut y_new = y.clone();
    y_new
        .par_chunks_mut(width)
        .enumerate()
        .for_each(|(r, row)| {
            if r < 1 || r + 1 >= height {
                return;
            }
            for c in 1..width - 1 {
                let center = y[r * width + c];
                let p00 = y[(r - 1) * width + c - 1];
                let p01 = y[(r - 1) * width + c];
                let p02 = y[(r - 1) * width + c + 1];
                let p10 = y[r * width + c - 1];
                let p12 = y[r * width + c + 1];
                let p20 = y[(r + 1) * width + c - 1];
                let p21 = y[(r + 1) * width + c];
                let p22 = y[(r + 1) * width + c + 1];

                let g_hi = p10
                    .min(p12)
                    .max(p01.min(p21))
                    .max(p00.min(p22))
                    .max(p02.min(p20));
                let g_lo = p10
                    .max(p12)
                    .min(p01.max(p21))
                    .min(p00.max(p22))
                    .min(p02.max(p20));
                let g_line = center.clamp(g_lo.min(g_hi), g_lo.max(g_hi));

                let sigma = if local_noise {
                    prof.at(g_line)
                } else {
                    prof.global
                };
                let range = range_mult * sigma;
                let inv_range = -0.5 / (range * range);

                let dev = (center - g_line).abs() / sigma.max(1e-6);
                let keep_far = if far_hi > 0.0 {
                    1.0 - smoothstep(far_lo, far_hi, dev)
                } else {
                    1.0
                };
                let guide = center + keep_far * (g_line - center);

                // Symmetric pairs: H, V, D1, D2
                let pairs = [
                    (p10, p12, w_edge),
                    (p01, p21, w_edge),
                    (p00, p22, w_corner),
                    (p02, p20, w_corner),
                ];
                let mut sum = center;
                let mut wsum = 1.0f32;
                for &(a, b, ws) in &pairs {
                    let da = a - guide;
                    let db = b - guide;
                    // Pair weight uses both endpoint deviations from guide (plus slope across pair)
                    let e2 = 0.5 * (da * da + db * db);
                    let w = ws * (e2 * inv_range).exp();
                    sum += w * (a + b);
                    wsum += 2.0 * w;
                }
                row[c] = sum / wsum;
            }
        });
    apply_luma_scale(rgb, &y, &y_new);
}

fn parse_f32(parts: &[&str], idx: usize, default: f32) -> f32 {
    parts
        .get(idx)
        .and_then(|s| s.parse().ok())
        .unwrap_or(default)
}

/// Dispatch X-Trans study mode from `RAWTONIC_XTDOT_MODE`.
pub fn run(
    mosaic: &[f32],
    width: usize,
    height: usize,
    cfa: &CfaPattern,
    tables: &DirectionalTables,
    cancelled: Cancel,
    mode: &str,
) -> Result<Vec<[f32; 3]>, Cancelled> {
    let parts: Vec<&str> = mode.split(':').collect();
    match parts[0] {
        "no_sfg" => run_base_xtrans(mosaic, width, height, cfa, tables, cancelled),
        "dump_y" => {
            let out = run_base_xtrans(mosaic, width, height, cfa, tables, cancelled)?;
            let y: Vec<f32> = out.par_iter().map(luma_sqrt).collect();
            dump_y_file(Path::new(parts[1]), &y, width, height);
            let mut out = out;
            smooth_fine_grain(&mut out, width, height, cancelled)?;
            Ok(out)
        }
        "oracle_gt" => {
            // oracle_gt:<gt_y_path>:<dx>:<dy>:<range_mult>:<spatial_sigma>:<radius>
            let mut out = run_base_xtrans(mosaic, width, height, cfa, tables, cancelled)?;
            let path = Path::new(parts[1]);
            let dx = parse_f32(&parts, 2, 0.0);
            let dy = parse_f32(&parts, 3, 0.0);
            let rm = parse_f32(&parts, 4, 2.0);
            let ss = parse_f32(&parts, 5, 0.8);
            let rad = parse_f32(&parts, 6, 1.0) as isize;
            oracle_gt_filter(&mut out, width, height, path, dx, dy, rm, ss, rad);
            Ok(out)
        }
        "refine_clamp" => {
            let mut out = xtrans_cpu_ablation(mosaic, width, height, cfa, tables, 1, true);
            smooth_fine_grain(&mut out, width, height, cancelled)?;
            Ok(out)
        }
        "refine_clamp_nosfg" => Ok(xtrans_cpu_ablation(
            mosaic, width, height, cfa, tables, 1, true,
        )),
        "no_refine_nosfg" => Ok(xtrans_cpu_ablation(
            mosaic, width, height, cfa, tables, 0, false,
        )),
        "no_refine_sfg" => {
            let mut out = xtrans_cpu_ablation(mosaic, width, height, cfa, tables, 0, false);
            smooth_fine_grain(&mut out, width, height, cancelled)?;
            Ok(out)
        }
        "sfg_wmax" => {
            // sfg_wmax:<c_mult>:<range_mult>:<far_k>:<local_0_or_1>
            let mut out = run_base_xtrans(mosaic, width, height, cfa, tables, cancelled)?;
            let c_mult = parse_f32(&parts, 1, 1.0);
            let rm = parse_f32(&parts, 2, 2.0);
            let far_k = parse_f32(&parts, 3, 7.0);
            let local = parts.get(4).copied() == Some("1");
            sfg_nlm_center(&mut out, width, height, false, c_mult, rm, far_k, local);
            Ok(out)
        }
        "sfg_w2nd" => {
            // sfg_w2nd:<c_mult>:<range_mult>:<far_k>:<local_0_or_1>
            let mut out = run_base_xtrans(mosaic, width, height, cfa, tables, cancelled)?;
            let c_mult = parse_f32(&parts, 1, 1.0);
            let rm = parse_f32(&parts, 2, 2.0);
            let far_k = parse_f32(&parts, 3, 7.0);
            let local = parts.get(4).copied() == Some("1");
            sfg_nlm_center(&mut out, width, height, true, c_mult, rm, far_k, local);
            Ok(out)
        }
        "sfg_hmed" => {
            // sfg_hmed:<range_mult>:<lone_lo>:<lone_hi>:<far_k>:<local_0_or_1>:<spatial_sigma>
            let mut out = run_base_xtrans(mosaic, width, height, cfa, tables, cancelled)?;
            let rm = parse_f32(&parts, 1, 2.0);
            let l0 = parse_f32(&parts, 2, 1.5);
            let l1 = parse_f32(&parts, 3, 2.5);
            let far = parse_f32(&parts, 4, 8.0);
            let local = parts.get(5).copied() == Some("1");
            let ss = parse_f32(&parts, 6, 0.8);
            sfg_hmed_guided(&mut out, width, height, rm, l0, l1, far, local, ss);
            Ok(out)
        }
        "sfg_rank_atrim" => {
            // sfg_rank_atrim:<k_edge>:<far_k>
            let mut out = run_base_xtrans(mosaic, width, height, cfa, tables, cancelled)?;
            let k_edge = parse_f32(&parts, 1, 2.5);
            let far = parse_f32(&parts, 2, 8.0);
            sfg_rank_atrim(&mut out, width, height, k_edge, far);
            Ok(out)
        }
        "sfg_dotclamp" => {
            // sfg_dotclamp:<margin>:<lone_lo>:<lone_hi>:<far>:<quad_0_or_1>
            let mut out = run_base_xtrans(mosaic, width, height, cfa, tables, cancelled)?;
            smooth_fine_grain(&mut out, width, height, cancelled)?;
            let m = parse_f32(&parts, 1, 1.0);
            let l0 = parse_f32(&parts, 2, 1.5);
            let l1 = parse_f32(&parts, 3, 2.5);
            let far = parse_f32(&parts, 4, 8.0);
            let quad = parts.get(5).copied() == Some("1");
            demosaic_dot_clamp(&mut out, width, height, m, l0, l1, far, quad);
            Ok(out)
        }
        "dotclamp_before_sfg" => {
            let mut out = run_base_xtrans(mosaic, width, height, cfa, tables, cancelled)?;
            let m = parse_f32(&parts, 1, 1.0);
            let l0 = parse_f32(&parts, 2, 1.5);
            let l1 = parse_f32(&parts, 3, 2.5);
            let far = parse_f32(&parts, 4, 8.0);
            let quad = parts.get(5).copied() == Some("1");
            demosaic_dot_clamp(&mut out, width, height, m, l0, l1, far, quad);
            smooth_fine_grain(&mut out, width, height, cancelled)?;
            Ok(out)
        }
        "dotclamp_only" => {
            let mut out = run_base_xtrans(mosaic, width, height, cfa, tables, cancelled)?;
            let m = parse_f32(&parts, 1, 1.0);
            let l0 = parse_f32(&parts, 2, 1.5);
            let l1 = parse_f32(&parts, 3, 2.5);
            let far = parse_f32(&parts, 4, 8.0);
            let quad = parts.get(5).copied() == Some("1");
            demosaic_dot_clamp(&mut out, width, height, m, l0, l1, far, quad);
            Ok(out)
        }
        "cfa_clamp" | "cfa_soft" => {
            // cfa_clamp:<margin>:<cross_lone>:<far>:<post>
            // post in: nosfg, sfg, hmed, w2nd
            let soft = parts[0] == "cfa_soft";
            let m = parse_f32(&parts, 1, 1.0);
            let cl = parse_f32(&parts, 2, 1.5);
            let far = parse_f32(&parts, 3, 8.0);
            let post = parts.get(4).copied().unwrap_or("sfg");
            let cleaned = cfa_suppress_outliers(mosaic, width, height, cfa, m, cl, far, soft);
            let mut out = run_base_xtrans(&cleaned, width, height, cfa, tables, cancelled)?;
            match post {
                "nosfg" => {}
                "sfg" => smooth_fine_grain(&mut out, width, height, cancelled)?,
                "hmed" => sfg_hmed_guided(&mut out, width, height, 2.0, 1.5, 2.5, 8.0, false, 0.8),
                "w2nd" => sfg_nlm_center(&mut out, width, height, true, 1.0, 2.0, 8.0, false),
                _ => smooth_fine_grain(&mut out, width, height, cancelled)?,
            }
            Ok(out)
        }
        "sfg_hmed_clamp" => {
            // sfg_hmed_clamp:<rm>:<margin>:<lone_lo>:<lone_hi>:<far>
            let mut out = run_base_xtrans(mosaic, width, height, cfa, tables, cancelled)?;
            let rm = parse_f32(&parts, 1, 2.0);
            let m = parse_f32(&parts, 2, 1.0);
            let l0 = parse_f32(&parts, 3, 1.5);
            let l1 = parse_f32(&parts, 4, 2.5);
            let far = parse_f32(&parts, 5, 8.0);
            sfg_hmed_guided(&mut out, width, height, rm, l0, l1, far, false, 0.8);
            demosaic_dot_clamp(&mut out, width, height, m, l0, l1, far, true);
            Ok(out)
        }
        "refine_clamp_hmed" => {
            let rm = parse_f32(&parts, 1, 2.0);
            let l0 = parse_f32(&parts, 2, 1.5);
            let l1 = parse_f32(&parts, 3, 2.5);
            let far = parse_f32(&parts, 4, 8.0);
            let mut out = xtrans_cpu_ablation(mosaic, width, height, cfa, tables, 1, true);
            sfg_hmed_guided(&mut out, width, height, rm, l0, l1, far, false, 0.8);
            Ok(out)
        }
        "sfg_line" => {
            // sfg_line:<range_mult>:<far_lo>:<far_hi>:<spatial_sigma>:<local_0_or_1>
            let mut out = run_base_xtrans(mosaic, width, height, cfa, tables, cancelled)?;
            let rm = parse_f32(&parts, 1, 2.0);
            let flo = parse_f32(&parts, 2, 4.5);
            let fhi = parse_f32(&parts, 3, 6.0);
            let ss = parse_f32(&parts, 4, 0.72);
            let local = parts.get(5).copied() == Some("1");
            sfg_line_guided(&mut out, width, height, rm, flo, fhi, ss, local);
            Ok(out)
        }
        "sfg_wiener" => {
            // sfg_wiener:<noise_mult>:<far_lo>:<far_hi>:<spatial_sigma>:<local_0_or_1>
            let mut out = run_base_xtrans(mosaic, width, height, cfa, tables, cancelled)?;
            let nm = parse_f32(&parts, 1, 1.3);
            let flo = parse_f32(&parts, 2, 4.5);
            let fhi = parse_f32(&parts, 3, 6.0);
            let ss = parse_f32(&parts, 4, 0.72);
            let local = parts.get(5).copied() == Some("1");
            sfg_trimmed_wiener(&mut out, width, height, nm, flo, fhi, ss, local);
            Ok(out)
        }
        "sfg_sympair" => {
            // sfg_sympair:<range_mult>:<far_lo>:<far_hi>:<spatial_sigma>:<local_0_or_1>
            let mut out = run_base_xtrans(mosaic, width, height, cfa, tables, cancelled)?;
            let rm = parse_f32(&parts, 1, 2.0);
            let flo = parse_f32(&parts, 2, 4.5);
            let fhi = parse_f32(&parts, 3, 6.0);
            let ss = parse_f32(&parts, 4, 0.72);
            let local = parts.get(5).copied() == Some("1");
            sfg_sympair(&mut out, width, height, rm, flo, fhi, ss, local);
            Ok(out)
        }
        "cfa_line" => {
            // cfa_line:<cfa_margin>:<cfa_far>:<rm>:<far_lo>:<far_hi>:<ss>
            let cm = parse_f32(&parts, 1, 1.2);
            let cfar = parse_f32(&parts, 2, 5.0);
            let rm = parse_f32(&parts, 3, 2.0);
            let flo = parse_f32(&parts, 4, 4.5);
            let fhi = parse_f32(&parts, 5, 6.0);
            let ss = parse_f32(&parts, 6, 0.72);
            let cleaned = cfa_suppress_outliers(mosaic, width, height, cfa, cm, 1.5, cfar, false);
            let mut out = run_base_xtrans(&cleaned, width, height, cfa, tables, cancelled)?;
            sfg_line_guided(&mut out, width, height, rm, flo, fhi, ss, false);
            Ok(out)
        }
        "cfa_hmed_f" => {
            // cfa_hmed_f:<cfa_m>:<cfa_far>:<rm>:<far>:<ss>
            let cm = parse_f32(&parts, 1, 1.0);
            let cfar = parse_f32(&parts, 2, 3.0);
            let rm = parse_f32(&parts, 3, 2.0);
            let far = parse_f32(&parts, 4, 3.0);
            let ss = parse_f32(&parts, 5, 0.65);
            let cleaned = cfa_suppress_outliers(mosaic, width, height, cfa, cm, 1.5, cfar, false);
            let mut out = run_base_xtrans(&cleaned, width, height, cfa, tables, cancelled)?;
            sfg_hmed_guided(&mut out, width, height, rm, 1.5, 2.5, far, false, ss);
            Ok(out)
        }
        "cfa_dc_sfg" => {
            // cfa_dc_sfg:<cfa_m>:<cfa_far>:<dc_m>:<dc_far>
            let cm = parse_f32(&parts, 1, 1.0);
            let cfar = parse_f32(&parts, 2, 3.0);
            let dm = parse_f32(&parts, 3, 1.0);
            let dfar = parse_f32(&parts, 4, 3.0);
            let cleaned = cfa_suppress_outliers(mosaic, width, height, cfa, cm, 1.5, cfar, false);
            let mut out = run_base_xtrans(&cleaned, width, height, cfa, tables, cancelled)?;
            demosaic_dot_clamp(&mut out, width, height, dm, 1.5, 2.5, dfar, true);
            smooth_fine_grain(&mut out, width, height, cancelled)?;
            Ok(out)
        }
        _ => {
            let mut out = run_base_xtrans(mosaic, width, height, cfa, tables, cancelled)?;
            smooth_fine_grain(&mut out, width, height, cancelled)?;
            Ok(out)
        }
    }
}
