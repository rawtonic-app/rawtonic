// SPDX-License-Identifier: AGPL-3.0-or-later
//! Study-only X-Trans ablation and ceiling testbed (XTRANS1N, G17 gap 3).
//! Inactive (no-op) unless `RAWTONIC_XTRANS1N_DEMOSAIC` is set.
//! Bayer mosaics never reach this module.

use rayon::prelude::*;

use crate::demosaic::{BORDER, Cancel, Cancelled, CfaPattern, DirectionalTables, phase_taps};

#[derive(Clone, Debug, Default)]
pub struct Config {
    pub diag: bool,
    pub no_xtdot2: bool,
    pub no_clamp_mosaic: bool,
    pub no_clamp_luma: bool,
    pub no_sfg: bool,
    pub no_refine: bool,
    pub clamp_refine: bool,
    /// Fixed blend of refine green with pass-1 green (0.0 = pass-1, 1.0 = full refine).
    pub refine_blend: Option<f32>,
    /// Noise-adaptive inverse-variance refine blend factor (in sigma units).
    pub refine_ivw: Option<f32>,
    /// Blend of raw sensel restore at end of select_pass (1.0 = default exact restore).
    pub own_blend: Option<f32>,
    /// Noise-adaptive raw sensel restore (keeps raw when |data - interp| > k * sigma_c).
    pub own_ivw: Option<f32>,
    /// Post-demosaic chroma median in sqrt camera RGB: 1 = 3x3 median, 2 = 3x3 hybrid median.
    pub chroma_med: u32,
    /// Post-demosaic chroma bilateral in sqrt camera RGB: (chroma_k, green_k, radius).
    pub chroma_bilat: Option<(f32, f32, i32)>,
    /// Keep camera luma (R+2G+B)/4 invariant during chroma smoothing instead of keeping G fixed.
    pub chroma_luma_keep: bool,
    /// Per-36-phase noise sigma in smooth_fine_grain, center weight exponent k (0 = range only, >0 = equalise variance).
    pub phase_sfg: Option<f32>,
    /// Override smooth_fine_grain range_noise (default 2.0).
    pub sfg_range: Option<f32>,
    /// Use per-36-phase sigma in clamp_luma.
    pub phase_clamp: bool,
    /// Override clamp_luma / clamp_mosaic margin (default 1.0).
    pub clamp_margin: Option<f32>,
    /// Override clamp_luma / clamp_mosaic far high bound (default 5.0; low = 0.6 * high).
    pub clamp_far: Option<f32>,
    /// Override clamp_luma / clamp_mosaic lone threshold (default 1.5..2.5).
    pub clamp_lone: Option<(f32, f32)>,
    /// Force blend = 1.0 regardless of noise_blend threshold (for ceiling on mid-ISO like 1600).
    pub force_blend: bool,
}

impl Config {
    pub fn from_env() -> Option<Self> {
        let raw = std::env::var("RAWTONIC_XTRANS1N_DEMOSAIC").ok()?;
        if raw.trim().is_empty() {
            return None;
        }
        let mut cfg = Self::default();
        for part in raw.split(',') {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            let (k, v) = part.split_once('=').unwrap_or((part, "1"));
            match k.trim() {
                "diag" => cfg.diag = v != "0",
                "no_xtdot2" => cfg.no_xtdot2 = v != "0",
                "no_clamp_mosaic" => cfg.no_clamp_mosaic = v != "0",
                "no_clamp_luma" => cfg.no_clamp_luma = v != "0",
                "no_sfg" => cfg.no_sfg = v != "0",
                "no_refine" => cfg.no_refine = v != "0",
                "clamp_refine" => cfg.clamp_refine = v != "0",
                "refine_blend" => cfg.refine_blend = v.parse().ok(),
                "refine_ivw" => cfg.refine_ivw = v.parse().ok(),
                "own_blend" => cfg.own_blend = v.parse().ok(),
                "own_ivw" => cfg.own_ivw = v.parse().ok(),
                "chroma_med" => cfg.chroma_med = v.parse().unwrap_or(0),
                "chroma_bilat" => {
                    let ps: Vec<f32> = v.split(':').filter_map(|s| s.parse().ok()).collect();
                    if ps.len() == 3 {
                        cfg.chroma_bilat = Some((ps[0], ps[1], ps[2] as i32));
                    }
                }
                "chroma_luma_keep" => cfg.chroma_luma_keep = v != "0",
                "phase_sfg" => cfg.phase_sfg = v.parse().ok(),
                "sfg_range" => cfg.sfg_range = v.parse().ok(),
                "phase_clamp" => cfg.phase_clamp = v != "0",
                "clamp_margin" => cfg.clamp_margin = v.parse().ok(),
                "clamp_far" => cfg.clamp_far = v.parse().ok(),
                "clamp_lone" => {
                    let ps: Vec<f32> = v.split(':').filter_map(|s| s.parse().ok()).collect();
                    if ps.len() == 2 {
                        cfg.clamp_lone = Some((ps[0], ps[1]));
                    }
                }
                "force_blend" => cfg.force_blend = v != "0",
                _ => eprintln!("xtrans1n_study: unknown key {k}"),
            }
        }
        Some(cfg)
    }

    pub fn needs_custom_directional(&self) -> bool {
        self.no_refine
            || self.clamp_refine
            || self.refine_blend.is_some()
            || self.refine_ivw.is_some()
            || self.own_blend.is_some()
            || self.own_ivw.is_some()
    }
}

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
fn smoothstep(low: f32, high: f32, x: f32) -> f32 {
    let t = ((x - low) / (high - low)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn median(values: &mut [f32]) -> f32 {
    if values.is_empty() {
        return 0.0;
    }
    let mid = values.len() / 2;
    *values.select_nth_unstable_by(mid, f32::total_cmp).1
}

fn median9(mut v: [f32; 9]) -> f32 {
    v.sort_unstable_by(f32::total_cmp);
    v[4]
}

fn median5(mut v: [f32; 5]) -> f32 {
    v.sort_unstable_by(f32::total_cmp);
    v[2]
}

fn median3(a: f32, b: f32, c: f32) -> f32 {
    a.min(b).max(a.max(b).min(c))
}

fn level_bin(level: f32) -> usize {
    ((level / 1.2).clamp(0.0, 0.9999) * 16.0) as usize
}

fn luma(p: &[f32; 3]) -> f32 {
    encode((p[0] + 2.0 * p[1] + p[2]) * 0.25)
}

fn mean3(y: &[f32], i: usize, w: usize) -> f32 {
    let mut sum = 0.0;
    for r in [i - w, i, i + w] {
        for v in &y[r - 1..=r + 1] {
            sum += *v;
        }
    }
    sum / 9.0
}

/// Measure per-colour (R, G, B) mosaic noise profile (16 sqrt-brightness bins).
pub fn mosaic_color_profiles(
    mosaic: &[f32],
    w: usize,
    h: usize,
    cfa: &CfaPattern,
) -> [[f32; 16]; 3] {
    let phases: Vec<(usize, isize)> = (0..36)
        .map(|phase| {
            let r = (phase / 6) as isize;
            let c = (phase % 6) as isize;
            let color = cfa.color(r, c);
            let mut nearest = None;
            for dy in -2..=2isize {
                for dx in -2..=2isize {
                    let d = dy * dy + dx * dx;
                    if d != 0 && cfa.color(r + dy, c + dx) == color {
                        let off = dy * w as isize + dx;
                        if nearest.is_none_or(|(best, _)| d < best) {
                            nearest = Some((d, off));
                        }
                    }
                }
            }
            (color, nearest.map_or(0, |(_, o)| o))
        })
        .collect();
    let mut bins: [[Vec<f32>; 16]; 3] = Default::default();
    for r in (2..h.saturating_sub(2)).step_by(5) {
        for c in (2..w.saturating_sub(2)).step_by(5) {
            let (color, nearest) = phases[(r % 6) * 6 + c % 6];
            let i = r * w + c;
            let a = encode(mosaic[i]);
            let b = encode(mosaic[i.wrapping_add_signed(nearest)]);
            bins[color][level_bin(0.5 * (a + b))].push((a - b).abs());
        }
    }
    bins.map(|mut b| {
        let mut raw = [0.0f32; 16];
        for (sigma, vals) in raw.iter_mut().zip(&mut b) {
            if vals.len() >= 96 {
                let est = 1.0484 * median(vals);
                if est.is_finite() && est > 1e-5 {
                    *sigma = est;
                }
            }
        }
        if raw.iter().all(|&s| s == 0.0) {
            return [1.0484 * median(&mut b.concat()); 16];
        }
        std::array::from_fn(|i| {
            (0..16)
                .filter(|&j| raw[j] > 0.0)
                .min_by_key(|&j| i.abs_diff(j))
                .map_or(0.0, |j| raw[j])
        })
    })
}

/// Measure per-36-phase sqrt-luma noise MAD(|y - mean3(y)|) * 1.4826.
pub fn phase_luma_sigmas(y: &[f32], w: usize, h: usize) -> [f32; 36] {
    let mut buckets: [Vec<f32>; 36] = std::array::from_fn(|_| Vec::new());
    for r in (1..h.saturating_sub(1)).step_by(5) {
        let pr = (r % 6) * 6;
        for c in (1..w.saturating_sub(1)).step_by(5) {
            let i = r * w + c;
            buckets[pr + c % 6].push((y[i] - mean3(y, i, w)).abs());
        }
    }
    std::array::from_fn(|p| 1.4826 * median(&mut buckets[p]))
}

fn log_phase_diag(tag: &str, y: &[f32], w: usize, h: usize, cfa: &CfaPattern) {
    let sig = phase_luma_sigmas(y, w, h);
    let mut by_c: [Vec<f32>; 3] = Default::default();
    for p in 0..36 {
        let col = cfa.color((p / 6) as isize, (p % 6) as isize);
        by_c[col].push(sig[p]);
    }
    let avg = |v: &[f32]| v.iter().sum::<f32>() / v.len().max(1) as f32;
    let mn = sig.iter().copied().fold(f32::INFINITY, f32::min);
    let mx = sig.iter().copied().fold(0.0f32, f32::max);
    eprintln!(
        "XTRANS1N_DIAG {tag}: R={:.5} G={:.5} B={:.5} (R/G={:.3} B/G={:.3} max/min={:.3})",
        avg(&by_c[0]),
        avg(&by_c[1]),
        avg(&by_c[2]),
        avg(&by_c[0]) / avg(&by_c[1]).max(1e-6),
        avg(&by_c[2]) / avg(&by_c[1]).max(1e-6),
        mx / mn.max(1e-6),
    );
}

const DIRECTIONS: [(isize, isize); 4] = [(0, 1), (1, 0), (1, 1), (1, -1)];
const CHROMA_A: f32 = 2.0;
const CHROMA_B: f32 = 1.0;
const EDGE_K: f32 = 0.2;
const TILE: usize = 512;

struct OutPtr(*mut [f32; 3]);
unsafe impl Send for OutPtr {}
unsafe impl Sync for OutPtr {}

fn nearest_same_color(
    mosaic: &[f32],
    width: usize,
    height: usize,
    cfa: &CfaPattern,
    ay: isize,
    ax: isize,
    color: usize,
) -> f32 {
    let cy = ay.clamp(0, height as isize - 1);
    let cx = ax.clamp(0, width as isize - 1);
    let mut best = (isize::MAX, 0.0f32);
    for dy in -6..=6isize {
        for dx in -6..=6isize {
            let y = cy + dy;
            let x = cx + dx;
            if y < 0 || x < 0 || y >= height as isize || x >= width as isize {
                continue;
            }
            if cfa.color(y, x) != color {
                continue;
            }
            let d = (y - ay).pow(2) + (x - ax).pow(2);
            if d < best.0 {
                best = (d, mosaic[y as usize * width + x as usize]);
            }
        }
    }
    best.1
}

/// Custom CPU directional X-Trans demosaic with study switches for refine_pass and select_pass.
pub fn directional_study(
    mosaic: &[f32],
    width: usize,
    height: usize,
    cfa: &CfaPattern,
    tables: &DirectionalTables,
    cfg: &Config,
    color_profiles: &[[f32; 16]; 3],
) -> Vec<[f32; 3]> {
    let mut out = vec![[0.0f32; 3]; width * height];
    let tiles_x = width.div_ceil(TILE);
    let tiles_y = height.div_ceil(TILE);
    let ptr = OutPtr(out.as_mut_ptr());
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
        let mut phases = vec![0u8; n];
        for r in 0..h {
            let ay = top + r as isize;
            let pr = ay.rem_euclid(6) as usize;
            for c in 0..w {
                let ax = left + c as isize;
                let pc = ax.rem_euclid(6) as usize;
                let color = cfa.color(ay, ax);
                let i = r * w + c;
                col[i] = color as u8;
                phases[i] = (pr * 6 + pc) as u8;
                data[i] = encode(
                    if ay >= 0 && ax >= 0 && (ay as usize) < height && (ax as usize) < width {
                        mosaic[ay as usize * width + ax as usize]
                    } else {
                        nearest_same_color(mosaic, width, height, cfa, ay, ax, color)
                    },
                );
            }
        }

        // 1. Green along 4 directions + record 3x3 green [lo, hi]
        let mut greens: [Vec<f32>; 4] = std::array::from_fn(|_| data.clone());
        let mut g_lo = vec![0.0f32; n];
        let mut g_hi = vec![0.0f32; n];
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
                    let value = match lines[d] {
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
                    greens[d][i] = value;
                }
            }
        }

        let rb_pass = |greens: &[Vec<f32>; 4], candidates: &mut [Vec<[f32; 3]>; 4]| {
            for (d, out_c) in candidates.iter_mut().enumerate() {
                let gp = &greens[d];
                for r in 2..h - 2 {
                    for c in 2..w - 2 {
                        let i = r * w + c;
                        let own = col[i] as usize;
                        let gi = gp[i];
                        let pt = &taps[phases[i] as usize][d];
                        let mut px = [0.0f32, gi, 0.0f32];
                        for (slot, x) in [0usize, 2].into_iter().enumerate() {
                            if x == own {
                                px[x] = data[i];
                                continue;
                            }
                            let (mut s, mut wt) = (0.0f32, 0.0f32);
                            for &(oy, ox, geom) in &pt[slot] {
                                let k = (i as isize + oy * w as isize + ox) as usize;
                                let gk = gp[k];
                                let scale = EDGE_K * (gk + gi) + 1e-4;
                                let dg = gk - gi;
                                let wgt = geom * scale * scale / (scale * scale + dg * dg);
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

        if !cfg.no_refine {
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
                        let g_old = greens[d][i];
                        let mut g_ref = (data[i] + (b * da + a * db) / (a + b)).max(0.0);
                        if cfg.clamp_refine && g_lo[i] <= g_hi[i] {
                            g_ref = g_ref.clamp(g_lo[i], g_hi[i]);
                        }
                        if let Some(f) = cfg.refine_blend {
                            g_ref = g_old + f * (g_ref - g_old);
                        }
                        if let Some(k) = cfg.refine_ivw {
                            let sig_c = color_profiles[own][level_bin(g_old)];
                            let sig_g = color_profiles[1][level_bin(g_old)];
                            // Variance ratio weight + signal-adaptive lift so edges/stars keep full refine
                            let base_w =
                                (sig_g * sig_g) / (sig_g * sig_g + sig_c * sig_c).max(1e-10);
                            let diff = (g_ref - g_old).abs();
                            let sig_lift = smoothstep(k * sig_c, (k + 2.0) * sig_c.max(1e-5), diff);
                            let w_ref = base_w + (1.0 - base_w) * sig_lift;
                            g_ref = g_old + w_ref * (g_ref - g_old);
                        }
                        greens[d][i] = g_ref;
                    }
                }
            }
            rb_pass(&greens, &mut candidates);
        }

        // 3. Smoothness & direction selection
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

        let ptr = &ptr;
        for r in 0..th {
            let tr = r + BORDER;
            let dst =
                unsafe { std::slice::from_raw_parts_mut(ptr.0.add((y0 + r) * width + x0), tw) };
            for c in 0..tw {
                let tc = c + BORDER;
                let i = tr * w + tc;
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
                let own = col[i] as usize;
                let raw_v = data[i];
                if let Some(ob) = cfg.own_blend {
                    // For R/B sites where candidate already held data[i], re-estimate from neighbours if ob < 1
                    if own != 1 {
                        // Compute neighbour mean of own channel minus green
                        let pt = &taps[phases[i] as usize][0];
                        let slot = if own == 0 { 0 } else { 1 };
                        let (mut s, mut wt) = (0.0f32, 0.0f32);
                        for &(oy, ox, _) in &pt[slot] {
                            let k = (i as isize + oy * w as isize + ox) as usize;
                            let gk = candidates[0][k][1];
                            let dg = gk - px[1];
                            let sc = EDGE_K * (gk + px[1]) + 1e-4;
                            let wgt = sc * sc / (sc * sc + dg * dg);
                            s += wgt * (data[k] - gk);
                            wt += wgt;
                        }
                        let est = if wt > 0.0 {
                            (px[1] + s / wt).max(0.0)
                        } else {
                            px[1]
                        };
                        px[own] = est + ob * (raw_v - est);
                    } else {
                        px[own] = raw_v;
                    }
                } else if let Some(k) = cfg.own_ivw {
                    if own != 1 {
                        let sig_c = color_profiles[own][level_bin(px[1])];
                        let sig_g = color_profiles[1][level_bin(px[1])];
                        // Pull R/B sensel slightly toward interpolated colour-difference when noisy
                        let pt = &taps[phases[i] as usize][0];
                        let slot = if own == 0 { 0 } else { 1 };
                        let (mut s, mut wt) = (0.0f32, 0.0f32);
                        for &(oy, ox, _) in &pt[slot] {
                            let kk = (i as isize + oy * w as isize + ox) as usize;
                            let gk = candidates[0][kk][1];
                            let dg = gk - px[1];
                            let sc = EDGE_K * (gk + px[1]) + 1e-4;
                            let wgt = sc * sc / (sc * sc + dg * dg);
                            s += wgt * (data[kk] - gk);
                            wt += wgt;
                        }
                        let est = if wt > 0.0 {
                            (px[1] + s / wt).max(0.0)
                        } else {
                            px[1]
                        };
                        let base_w = (sig_g * sig_g) / (sig_g * sig_g + sig_c * sig_c).max(1e-10);
                        let diff = (raw_v - est).abs();
                        let lift = smoothstep(k * sig_c, (k + 2.0) * sig_c.max(1e-5), diff);
                        let w_raw = base_w + (1.0 - base_w) * lift;
                        px[own] = est + w_raw * (raw_v - est);
                    } else {
                        px[own] = raw_v;
                    }
                } else {
                    px[own] = raw_v;
                }
                dst[c] = px.map(decode);
            }
        }
    });
    out
}

/// Post-demosaic chroma smoothing in sqrt camera RGB (right after directional_tile).
pub fn apply_demosaic_chroma(rgb: &mut [[f32; 3]], w: usize, h: usize, cfg: &Config) {
    if cfg.chroma_med == 0 && cfg.chroma_bilat.is_none() {
        return;
    }
    let n = w * h;
    let mut sg = vec![0.0f32; n];
    let mut cr = vec![0.0f32; n];
    let mut cb = vec![0.0f32; n];
    let mut sl = vec![0.0f32; n];
    for (i, p) in rgb.iter().enumerate() {
        let r = encode(p[0]);
        let g = encode(p[1]);
        let b = encode(p[2]);
        sg[i] = g;
        cr[i] = r - g;
        cb[i] = b - g;
        sl[i] = luma(p);
    }

    let mut new_cr = cr.clone();
    let mut new_cb = cb.clone();

    if cfg.chroma_med == 1 || cfg.chroma_med == 2 {
        let hybrid = cfg.chroma_med == 2;
        new_cr
            .par_chunks_mut(w)
            .zip(new_cb.par_chunks_mut(w))
            .enumerate()
            .for_each(|(r, (out_r, out_b))| {
                if r < 1 || r + 1 >= h {
                    return;
                }
                for c in 1..w - 1 {
                    let i = r * w + c;
                    let idx = [
                        i - w - 1,
                        i - w,
                        i - w + 1,
                        i - 1,
                        i,
                        i + 1,
                        i + w - 1,
                        i + w,
                        i + w + 1,
                    ];
                    if !hybrid {
                        out_r[c] = median9(idx.map(|j| cr[j]));
                        out_b[c] = median9(idx.map(|j| cb[j]));
                    } else {
                        let hr =
                            median5([cr[idx[1]], cr[idx[3]], cr[idx[4]], cr[idx[5]], cr[idx[7]]]);
                        let dr =
                            median5([cr[idx[0]], cr[idx[2]], cr[idx[4]], cr[idx[6]], cr[idx[8]]]);
                        out_r[c] = median3(cr[idx[4]], hr, dr);
                        let hb =
                            median5([cb[idx[1]], cb[idx[3]], cb[idx[4]], cb[idx[5]], cb[idx[7]]]);
                        let db =
                            median5([cb[idx[0]], cb[idx[2]], cb[idx[4]], cb[idx[6]], cb[idx[8]]]);
                        out_b[c] = median3(cb[idx[4]], hb, db);
                    }
                }
            });
    } else if let Some((ck, gk, rad)) = cfg.chroma_bilat {
        let rad = rad.clamp(1, 3);
        let mut dev_g = Vec::new();
        let mut dev_cr = Vec::new();
        let mut dev_cb = Vec::new();
        for r in (1..h - 1).step_by(7) {
            for c in (1..w - 1).step_by(7) {
                let i = r * w + c;
                dev_g.push((sg[i] - mean3(&sg, i, w)).abs());
                dev_cr.push((cr[i] - mean3(&cr, i, w)).abs());
                dev_cb.push((cb[i] - mean3(&cb, i, w)).abs());
            }
        }
        let sig_g = (1.4826 * median(&mut dev_g)).max(1e-5);
        let sig_cr = (1.4826 * median(&mut dev_cr)).max(1e-5);
        let sig_cb = (1.4826 * median(&mut dev_cb)).max(1e-5);
        let inv_g = -0.5 / ((gk * sig_g) * (gk * sig_g));
        let inv_cr = -0.5 / ((ck * sig_cr) * (ck * sig_cr));
        let inv_cb = -0.5 / ((ck * sig_cb) * (ck * sig_cb));
        let spat_s = rad as f32 * 0.8;
        let inv_s = -0.5 / (spat_s * spat_s);

        let margin = rad as usize;
        new_cr
            .par_chunks_mut(w)
            .zip(new_cb.par_chunks_mut(w))
            .enumerate()
            .for_each(|(r, (out_r, out_b))| {
                if r < margin || r + margin >= h {
                    return;
                }
                for c in margin..w - margin {
                    let i = r * w + c;
                    let g0 = sg[i];
                    let cr0 = cr[i];
                    let cb0 = cb[i];
                    let (mut sr, mut sb, mut sw) = (0.0f32, 0.0f32, 0.0f32);
                    for dy in -rad..=rad {
                        for dx in -rad..=rad {
                            let j = (i as isize + dy as isize * w as isize + dx as isize) as usize;
                            let dg = sg[j] - g0;
                            let dcr = cr[j] - cr0;
                            let dcb = cb[j] - cb0;
                            let d2 = (dx * dx + dy * dy) as f32;
                            let wgt = (d2 * inv_s
                                + dg * dg * inv_g
                                + dcr * dcr * inv_cr
                                + dcb * dcb * inv_cb)
                                .exp();
                            sr += wgt * cr[j];
                            sb += wgt * cb[j];
                            sw += wgt;
                        }
                    }
                    out_r[c] = sr / sw.max(1e-12);
                    out_b[c] = sb / sw.max(1e-12);
                }
            });
    }

    rgb.par_iter_mut().enumerate().for_each(|(i, p)| {
        let g = sg[i];
        let r = (g + new_cr[i]).max(0.0);
        let b = (g + new_cb[i]).max(0.0);
        let mut nr = decode(r);
        let mut ng = decode(g);
        let mut nb = decode(b);
        if cfg.chroma_luma_keep {
            let old_y = decode(sl[i]);
            let new_y = (nr + 2.0 * ng + nb) * 0.25;
            if new_y > 1e-10 {
                let sc = old_y / new_y;
                nr *= sc;
                ng *= sc;
                nb *= sc;
            }
        }
        *p = [nr, ng, nb];
    });
}

/// Per-36-phase smooth_fine_grain (with optional variance-equalizing center weight and custom range).
pub fn smooth_fine_grain_study(rgb: &mut [[f32; 3]], y: &[f32], w: usize, h: usize, cfg: &Config) {
    let range_k = cfg.sfg_range.unwrap_or(2.0);
    let sp_s = 0.8f32;
    let w_edge = (-1.0 / (2.0 * sp_s * sp_s)).exp();
    let w_corner = (-2.0 / (2.0 * sp_s * sp_s)).exp();
    let spatial = [
        w_corner, w_edge, w_corner, w_edge, 1.0, w_edge, w_corner, w_edge, w_corner,
    ];

    let phase_sigmas = if cfg.phase_sfg.is_some() {
        phase_luma_sigmas(y, w, h)
    } else {
        let mut dev = Vec::new();
        for r in (1..h - 1).step_by(7) {
            for c in (1..w - 1).step_by(7) {
                let i = r * w + c;
                dev.push((y[i] - mean3(y, i, w)).abs());
            }
        }
        [1.4826 * median(&mut dev); 36]
    };
    let min_sig = phase_sigmas
        .iter()
        .copied()
        .filter(|&s| s > 1e-5)
        .fold(f32::INFINITY, f32::min);
    if !min_sig.is_finite() || min_sig <= 1e-5 {
        return;
    }
    let center_exp = cfg.phase_sfg.unwrap_or(0.0);

    rgb.par_chunks_mut(w).enumerate().for_each(|(r, row)| {
        if r < 1 || r + 1 >= h {
            return;
        }
        let pr = (r % 6) * 6;
        for c in 1..w - 1 {
            let phase = pr + c % 6;
            let sig = phase_sigmas[phase].max(1e-5);
            let inv_range = -0.5 / ((range_k * sig) * (range_k * sig));
            let w_center = (min_sig / sig).powf(center_exp);
            let center = y[r * w + c];
            let (mut sum, mut wsum) = (0.0f32, 0.0f32);
            for (idx, &ws) in spatial.iter().enumerate() {
                let rr = r + idx / 3 - 1;
                let cc = c + idx % 3 - 1;
                let v = y[rr * w + cc];
                let d = v - center;
                let w_loc = if idx == 4 {
                    w_center
                } else {
                    ws * (d * d * inv_range).exp()
                };
                sum += v * w_loc;
                wsum += w_loc;
            }
            let smoothed = sum / wsum.max(1e-12);
            if center > 1e-4 {
                let ratio = decode(smoothed) / decode(center);
                for ch in row[c].iter_mut() {
                    *ch *= ratio;
                }
            }
        }
    });
}

fn ring(i: usize, w: usize) -> [usize; 16] {
    let t = i - 2 * w;
    let b = i + 2 * w;
    [
        t - 2,
        t - 1,
        t,
        t + 1,
        t + 2,
        i - w - 2,
        i - w + 2,
        i - 2,
        i + 2,
        i + w - 2,
        i + w + 2,
        b - 2,
        b - 1,
        b,
        b + 1,
        b + 2,
    ]
}

fn inner(i: usize, w: usize) -> [usize; 8] {
    [
        i - w - 1,
        i - w,
        i - w + 1,
        i - 1,
        i + 1,
        i + w - 1,
        i + w,
        i + w + 1,
    ]
}

fn local_noise(y: &[f32], i: usize, w: usize) -> f32 {
    let mut min_var = f32::INFINITY;
    for start in [i - 2 * w - 2, i - 2 * w, i - 2, i] {
        let (mut sum, mut sq) = (0.0f32, 0.0f32);
        for r in 0..3 {
            for c in 0..3 {
                let j = start + r * w + c;
                if j != i {
                    let v = y[j];
                    sum += v;
                    sq += v * v;
                }
            }
        }
        let mean = sum / 8.0;
        min_var = min_var.min(sq / 8.0 - mean * mean);
    }
    1.35 * min_var.max(0.0).sqrt()
}

fn clamp_luma_study(
    rgb: &mut [[f32; 3]],
    y: &mut [f32],
    w: usize,
    h: usize,
    blend: f32,
    cfg: &Config,
) {
    let mut bins: [Vec<f32>; 16] = Default::default();
    for r in (1..h - 1).step_by(5) {
        for c in (1..w - 1).step_by(5) {
            let i = r * w + c;
            let m = mean3(y, i, w);
            bins[level_bin(m)].push((y[i] - m).abs());
        }
    }
    let mut raw = [0.0f32; 16];
    for (s, v) in raw.iter_mut().zip(&mut bins) {
        if v.len() >= 128 {
            let e = 1.4826 * median(v);
            if e.is_finite() && e > 1e-5 {
                *s = e;
            }
        }
    }
    let profile: [f32; 16] = std::array::from_fn(|i| {
        (0..16)
            .filter(|&j| raw[j] > 0.0)
            .min_by_key(|&j| i.abs_diff(j))
            .map_or(0.0, |j| raw[j])
    });

    let phase_scale = if cfg.phase_clamp {
        let ps = phase_luma_sigmas(y, w, h);
        let med_p = {
            let mut tmp = ps.to_vec();
            median(&mut tmp).max(1e-5)
        };
        ps.map(|s| (s / med_p).clamp(0.5, 2.0))
    } else {
        [1.0f32; 36]
    };

    let margin_k = cfg.clamp_margin.unwrap_or(1.0);
    let far_hi = cfg.clamp_far.unwrap_or(5.0);
    let far_lo = 0.6 * far_hi;
    let (lone_lo, lone_hi) = cfg.clamp_lone.unwrap_or((1.5, 2.5));

    let updates: Vec<_> = (2..h - 2)
        .into_par_iter()
        .map(|r| {
            let mut changes = Vec::new();
            let pr = (r % 6) * 6;
            for c in 2..w - 2 {
                let i = r * w + c;
                let center = y[i];
                let (mut lo, mut hi, mut sum) = (f32::INFINITY, f32::NEG_INFINITY, 0.0f32);
                for j in ring(i, w) {
                    lo = lo.min(y[j]);
                    hi = hi.max(y[j]);
                    sum += y[j];
                }
                let beyond = (center - hi).max(lo - center);
                if beyond <= 0.0 || center <= 1e-4 {
                    continue;
                }
                let base = sum / 16.0;
                let mut sigma = profile[level_bin(base)] * phase_scale[pr + c % 6];
                if beyond <= margin_k * sigma {
                    continue;
                }
                sigma = sigma.max(local_noise(y, i, w));
                if sigma <= 1e-5 || beyond <= margin_k * sigma || beyond >= far_hi * sigma {
                    continue;
                }
                let sign = if center > hi { 1.0 } else { -1.0 };
                let mut first = f32::NEG_INFINITY;
                let mut second = first;
                for j in inner(i, w) {
                    let x = y[j] * sign;
                    second = second.max(first.min(x));
                    first = first.max(x);
                }
                let rise = sign * (center - base);
                let other = second - sign * base;
                let lone = smoothstep(lone_lo, lone_hi, rise / other.max(1e-6 * rise.max(1e-6)));
                let share = blend * lone * (1.0 - smoothstep(far_lo, far_hi, beyond / sigma));
                let target = center.clamp(lo - margin_k * sigma, hi + margin_k * sigma);
                let new = center + share * (target - center);
                if new != center {
                    changes.push((i, new));
                }
            }
            changes
        })
        .collect();

    for (i, new) in updates.into_iter().flatten() {
        let ratio = decode(new) / decode(y[i]);
        for ch in &mut rgb[i] {
            *ch *= ratio;
        }
        y[i] = new;
    }
}

/// Full X-Trans study entry point (replaces the non-Bayer branch of `demosaic_unless` when env var is set).
#[allow(clippy::too_many_arguments)]
pub fn run_xtrans_study(
    mosaic: &[f32],
    width: usize,
    height: usize,
    cfa: &CfaPattern,
    blend_default: f32,
    cfg: &Config,
    cancelled: Cancel,
    default_clamp_mosaic: impl Fn(
        &[f32],
        usize,
        usize,
        &CfaPattern,
        f32,
        Cancel,
    ) -> Result<Vec<f32>, Cancelled>,
    default_demosaic: impl Fn(
        &[f32],
        usize,
        usize,
        &CfaPattern,
        &DirectionalTables,
        Cancel,
    ) -> Result<Vec<[f32; 3]>, Cancelled>,
    default_clamp_luma: impl Fn(
        &mut [[f32; 3]],
        &mut [f32],
        usize,
        usize,
        f32,
        Cancel,
    ) -> Result<(), Cancelled>,
    default_sfg: impl Fn(&mut [[f32; 3]], &[f32], usize, usize, Cancel) -> Result<(), Cancelled>,
) -> Result<Vec<[f32; 3]>, Cancelled> {
    let blend = if cfg.force_blend { 1.0 } else { blend_default };
    let color_profiles = mosaic_color_profiles(mosaic, width, height, cfa);
    if cfg.diag {
        eprintln!(
            "XTRANS1N_DIAG mosaic: {}x{} blend={:.4} (default {:.4}) R_mid={:.5} G_mid={:.5} B_mid={:.5} (R/G={:.3} B/G={:.3})",
            width,
            height,
            blend,
            blend_default,
            color_profiles[0][5],
            color_profiles[1][5],
            color_profiles[2][5],
            color_profiles[0][5] / color_profiles[1][5].max(1e-6),
            color_profiles[2][5] / color_profiles[1][5].max(1e-6),
        );
    }

    let cleaned;
    let mosaic_in = if !cfg.no_xtdot2 && !cfg.no_clamp_mosaic && blend > 0.0 {
        cleaned = default_clamp_mosaic(mosaic, width, height, cfa, blend, cancelled)?;
        &cleaned[..]
    } else {
        mosaic
    };

    let tables = DirectionalTables::new(cfa);
    let mut out = if cfg.needs_custom_directional() {
        directional_study(mosaic_in, width, height, cfa, &tables, cfg, &color_profiles)
    } else {
        default_demosaic(mosaic_in, width, height, cfa, &tables, cancelled)?
    };

    if cfg.diag && width >= 8 && height >= 8 {
        let y0: Vec<f32> = out.par_iter().map(luma).collect();
        log_phase_diag("after_demosaic", &y0, width, height, cfa);
    }

    apply_demosaic_chroma(&mut out, width, height, cfg);

    if width >= 8 && height >= 8 {
        let mut y: Vec<f32> = out.par_iter().map(luma).collect();
        if !cfg.no_xtdot2 && !cfg.no_clamp_luma && blend > 0.0 {
            if cfg.phase_clamp
                || cfg.clamp_margin.is_some()
                || cfg.clamp_far.is_some()
                || cfg.clamp_lone.is_some()
            {
                clamp_luma_study(&mut out, &mut y, width, height, blend, cfg);
            } else {
                default_clamp_luma(&mut out, &mut y, width, height, blend, cancelled)?;
            }
        }
        if !cfg.no_sfg {
            if cfg.phase_sfg.is_some() || cfg.sfg_range.is_some() {
                smooth_fine_grain_study(&mut out, &y, width, height, cfg);
            } else {
                default_sfg(&mut out, &y, width, height, cancelled)?;
            }
        }
        if cfg.diag {
            let y1: Vec<f32> = out.par_iter().map(luma).collect();
            log_phase_diag("after_sfg", &y1, width, height, cfa);
        }
    }
    Ok(out)
}
