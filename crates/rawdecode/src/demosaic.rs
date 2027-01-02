// SPDX-License-Identifier: AGPL-3.0-or-later
//! Full-resolution demosaicing for Bayer and X-Trans mosaics.
//!
//! Both algorithms are original implementations written for Rawtonic from
//! the published ideas, not ports of GPL code (ADR 0002):
//!
//! * Bayer: green from one-sided colour-difference estimates in four
//!   directions, blended by gradients and by a vertical/horizontal weight
//!   from colour-difference invariant high-pass energies (the direction
//!   logic of Ratio Corrected Demosaicing), then red/blue from colour
//!   differences along the diagonals and axes.
//! * X-Trans (and any other RGB pattern): green estimated along four
//!   directions with a curvature correction from the pixel's own colour,
//!   red/blue from colour differences per direction, and per pixel the
//!   directions whose result is smoothest in a perceptual space (the
//!   homogeneity idea of AHD and Markesteijn's X-Trans demosaic), after
//!   two passes that re-estimate green from colour differences.
//!
//! The input is a linear, white-balanced mosaic with white near 1.0
//! (values above are kept). Interpolation runs on square-root encoded
//! values: colour differences are far smoother there than in linear light
//! (+2…+4 dB on test images, no added shadow bias with sensor noise;
//! notes: reference/demosaicing.md). Work is split into overlapping tiles
//! that run in parallel, so memory beyond the output stays small.

use std::sync::atomic::{AtomicBool, Ordering};

use rayon::prelude::*;

/// A repeating colour filter pattern (0 = red, 1 = green, 2 = blue).
#[derive(Clone, Debug)]
pub struct CfaPattern {
    width: usize,
    height: usize,
    colors: Vec<u8>,
}

impl CfaPattern {
    pub fn new(width: usize, height: usize, colors: Vec<u8>) -> Option<Self> {
        (width > 0
            && height > 0
            && colors.len() == width * height
            && colors.iter().all(|&c| c < 3)
            && (0..3).all(|c| colors.contains(&c)))
        .then_some(Self {
            width,
            height,
            colors,
        })
    }

    /// Colour at an absolute (possibly negative) position.
    #[inline]
    pub fn color(&self, row: isize, col: isize) -> usize {
        let r = row.rem_euclid(self.height as isize) as usize;
        let c = col.rem_euclid(self.width as isize) as usize;
        self.colors[r * self.width + c] as usize
    }

    /// A 2×2 pattern with two greens on a diagonal.
    pub fn is_bayer(&self) -> bool {
        self.width == 2
            && self.height == 2
            && self.colors[0] == self.colors[3]
            && self.colors[0] == 1
            && self.colors[1] != 1
            && self.colors[2] != 1
            && self.colors[1] != self.colors[2]
            || self.width == 2
                && self.height == 2
                && self.colors[1] == 1
                && self.colors[2] == 1
                && self.colors[0] != 1
                && self.colors[3] != 1
                && self.colors[0] != self.colors[3]
    }
}

const TILE: usize = 512;

/// Tile size of the Bayer demosaic. The result does not depend on it (the
/// kernel reads at most 11 pixels away, within `BORDER`). One thread runs
/// a 512 px tile fastest per pixel (less border), but the whole decode on
/// all cores was fastest with 128-192 px tiles (24-50 MP, M5 Pro: 192 px
/// 6 % faster than 512 px; notes: benchmark-results/perf1-2026-12-14).
const BAYER_TILE: usize = 192;

/// Asked between tiles and bands whether the demosaic is still wanted
/// (a prefetch gives way to the user's edits within a tile's time).
pub type Cancel<'a> = &'a (dyn Fn() -> bool + Sync);

/// A demosaic given up because its `Cancel` said so.
#[derive(Debug, PartialEq, Eq)]
pub struct Cancelled;

/// Why [`demosaic_unless`] gave no picture.
#[derive(Debug, PartialEq, Eq)]
pub enum GivenUp {
    Cancelled,
    /// The graphics device was lost and none came after it
    /// (`gpu_demosaic::xtrans`).
    DeviceLost,
}

impl From<Cancelled> for GivenUp {
    fn from(_: Cancelled) -> Self {
        Self::Cancelled
    }
}

impl std::fmt::Display for GivenUp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Cancelled => "Load cancelled",
            Self::DeviceLost => rawtonic_runtime::gpu_memory::GPU_DEVICE_LOST,
        })
    }
}

impl std::error::Error for GivenUp {}

#[inline]
fn encode(v: f32) -> f32 {
    v.max(0.0).sqrt()
}

#[inline]
fn decode(v: f32) -> f32 {
    let v = v.max(0.0);
    v * v
}
/// Context around each tile: the X-Trans kernel reads up to 20 pixels away
/// (green ±6, three colour passes ±2, two green refinements ±3, smoothness
/// ±2), so tiles join without seams and the output does not depend on the
/// tile size (with 12, values within a few pixels of a tile edge differed by
/// up to 5 %).
pub const BORDER: usize = 20;

/// Whether the pattern is X-Trans sized (6 x 6), so 3 x 3 blocks hold all
/// three colours.
pub fn is_xtrans_like(cfa: &CfaPattern) -> bool {
    cfa.width == 6 && cfa.height == 6 && !cfa.is_bayer()
}

/// A draft without demosaicing: each `n` x `n` block of the mosaic becomes
/// one pixel with the mean of each colour's samples in it (X-Trans: 3 x 3
/// blocks hold 5 green, 2 red and 2 blue samples). `width / n` x
/// `height / n` pixels; partial blocks at the right and bottom are dropped.
pub fn bin(
    mosaic: &[f32],
    width: usize,
    height: usize,
    cfa: &CfaPattern,
    n: usize,
) -> Vec<[f32; 3]> {
    assert_eq!(mosaic.len(), width * height);
    let (out_w, out_h) = (width / n, height / n);
    let mut out = vec![[0.0f32; 3]; out_w * out_h];
    out.par_chunks_mut(out_w.max(1))
        .take(out_h)
        .enumerate()
        .for_each(|(by, line)| {
            for (bx, pixel) in line.iter_mut().enumerate() {
                let mut sum = [0.0f32; 3];
                let mut count = [0u32; 3];
                for dy in 0..n {
                    let row = by * n + dy;
                    for dx in 0..n {
                        let col = bx * n + dx;
                        let color = cfa.color(row as isize, col as isize);
                        sum[color] += mosaic[row * width + col];
                        count[color] += 1;
                    }
                }
                *pixel = std::array::from_fn(|k| {
                    if count[k] > 0 {
                        sum[k] / count[k] as f32
                    } else {
                        0.0
                    }
                });
            }
        });
    out
}

/// Demosaics `mosaic` (row-major, `width` × `height`, colours by `cfa` at
/// absolute positions) into RGB.
pub fn demosaic(mosaic: &[f32], width: usize, height: usize, cfa: &CfaPattern) -> Vec<[f32; 3]> {
    demosaic_unless(mosaic, width, height, cfa, &|| false).expect("the demosaic")
}

/// `demosaic`, given up as soon as `cancelled` says so (asked before each
/// tile and band; the result does not depend on it otherwise).
pub fn demosaic_unless(
    mosaic: &[f32],
    width: usize,
    height: usize,
    cfa: &CfaPattern,
    cancelled: Cancel,
) -> Result<Vec<[f32; 3]>, GivenUp> {
    assert_eq!(mosaic.len(), width * height);
    if cfa.is_bayer() {
        Ok(run_bayer(mosaic, width, height, cfa, cancelled)?)
    } else {
        let blend = noise_blend(mosaic, width, height, cfa);
        let cleaned;
        let mosaic = if blend > 0.0 {
            cleaned = clamp_mosaic(mosaic, width, height, cfa, blend, cancelled)?;
            &cleaned[..]
        } else {
            mosaic
        };
        let tables = DirectionalTables::new(cfa);
        let mut out =
            match crate::gpu_demosaic::xtrans(mosaic, width, height, cfa, &tables, cancelled) {
                Some(out) => out?,
                None => run_tiled(mosaic, width, height, cfa, cancelled, |tile| {
                    directional_tile(tile, &tables)
                })?,
            };
        if width >= 8 && height >= 8 {
            let mut y: Vec<f32> = out.par_iter().map(luma).collect();
            if blend > 0.0 {
                clamp_luma(&mut out, &mut y, width, height, blend, cancelled)?;
            }
            smooth_fine_grain(&mut out, &y, width, height, cancelled)?;
        }
        Ok(out)
    }
}

/// The X-Trans kernel on the CPU, before the fine-grain smoothing.
pub fn xtrans_cpu(
    mosaic: &[f32],
    width: usize,
    height: usize,
    cfa: &CfaPattern,
    tables: &DirectionalTables,
) -> Vec<[f32; 3]> {
    run_tiled(mosaic, width, height, cfa, &|| false, |tile| {
        directional_tile(tile, tables)
    })
    .expect("never cancelled")
}

fn smoothstep(low: f32, high: f32, x: f32) -> f32 {
    let t = ((x - low) / (high - low)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn median(values: &mut [f32]) -> f32 {
    let mid = values.len() / 2;
    if values.is_empty() {
        return 0.0;
    }
    *values.select_nth_unstable_by(mid, f32::total_cmp).1
}

// Before demosaicing there is no luma yet. Sample adjacent green pairs
// (no colour contrast) on a sparse grid coprime to the CFA period.
// MAD of differences -> sigma of one sensel: 1.4826 / sqrt(2).
fn noise_blend(mosaic: &[f32], w: usize, h: usize, cfa: &CfaPattern) -> f32 {
    if !is_xtrans_like(cfa) || w < 10 || h < 10 {
        return 0.0;
    }
    let mut diffs = Vec::new();
    for r in (2..h - 2).step_by(17) {
        for c in (2..w - 2).step_by(17) {
            let i = r * w + c;
            if cfa.color(r as isize, c as isize) == 1 && cfa.color(r as isize, c as isize + 1) == 1
            {
                diffs.push((encode(mosaic[i]) - encode(mosaic[i + 1])).abs());
            }
        }
    }
    let sigma_global = 1.0484 * median(&mut diffs);
    // Keep the clamp off for the low-ISO point-light control (0.008845).
    // See docs/testing/xtdot2.md for the controls and the pre-1.0 pixel policy.
    smoothstep(0.009, 0.012, sigma_global)
}

type NoiseBins = [Vec<f32>; 16];

fn level_bin(level: f32) -> usize {
    ((level / 1.2).clamp(0.0, 0.9999) * 16.0) as usize
}

// Sparse or clipped bins borrow the nearest reliable estimate, preferring
// the darker neighbour on ties.
fn noise_profile(mut bins: NoiseBins, min_samples: usize, scale: f32) -> [f32; 16] {
    let mut raw = [0.0; 16];
    for (sigma, values) in raw.iter_mut().zip(&mut bins) {
        if values.len() >= min_samples {
            let estimate = scale * median(values);
            if estimate.is_finite() && estimate > 1e-5 {
                *sigma = estimate;
            }
        }
    }
    if raw.iter().all(|&s| s == 0.0) {
        return [scale * median(&mut bins.concat()); 16];
    }
    std::array::from_fn(|i| {
        (0..16)
            .filter(|&j| raw[j] > 0.0)
            .min_by_key(|&j| i.abs_diff(j))
            .map_or(0.0, |j| raw[j])
    })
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

// Test isolation against the second strongest inner neighbour. A single
// supporting neighbour is common even for noise after interpolation.
// Taper back to zero beyond 3..5 sigma outside the envelope so bright
// strong peaks receive progressively less correction. See docs/testing/xtdot2.md.
fn isolated_value(
    center: f32,
    base: f32,
    bounds: [f32; 2],
    sigma: f32,
    blend: f32,
    inner: impl Iterator<Item = f32>,
) -> f32 {
    let [lo, hi] = bounds;
    let sign = if center > hi { 1.0 } else { -1.0 };
    let mut first = f32::NEG_INFINITY;
    let mut second = first;
    for v in inner {
        let x = v * sign;
        second = second.max(first.min(x));
        first = first.max(x);
    }
    let rise = sign * (center - base);
    let other = second - sign * base;
    let lone = smoothstep(1.5, 2.5, rise / other.max(1e-6 * rise.max(1e-6)));
    let beyond = (center - hi).max(lo - center);
    let share = blend * lone * (1.0 - smoothstep(3.0, 5.0, beyond / sigma));
    center + share * (center.clamp(lo - sigma, hi + sigma) - center)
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

// Clamp a sensel only if it is exceptional in its own plane AND
// isolated across colours on the white-balanced mosaic.
fn clamp_mosaic(
    mosaic: &[f32],
    w: usize,
    h: usize,
    cfa: &CfaPattern,
    blend: f32,
    cancelled: Cancel,
) -> Result<Vec<f32>, Cancelled> {
    let phases: Vec<_> = (0..36)
        .map(|phase| {
            let r = phase / 6;
            let c = phase % 6;
            let color = cfa.color(r, c);
            let mut same = Vec::new();
            let mut nearest = None;
            for dy in -2..=2 {
                for dx in -2..=2 {
                    let d = dy * dy + dx * dx;
                    if d != 0 && cfa.color(r + dy, c + dx) == color {
                        let offset = dy * w as isize + dx;
                        same.push(offset);
                        if nearest.is_none_or(|(best, _)| d < best) {
                            nearest = Some((d, offset));
                        }
                    }
                }
            }
            (color, same, nearest.map_or(0, |(_, offset)| offset))
        })
        .collect();
    let mut bins: [NoiseBins; 3] = Default::default();
    for r in (2..h - 2).step_by(5) {
        if cancelled() {
            return Err(Cancelled);
        }
        for c in (2..w - 2).step_by(5) {
            let (color, _, nearest) = phases[(r % 6) * 6 + c % 6];
            let i = r * w + c;
            let a = encode(mosaic[i]);
            let b = encode(mosaic[i.wrapping_add_signed(nearest)]);
            bins[color][level_bin(0.5 * (a + b))].push((a - b).abs());
        }
    }
    let profiles = bins.map(|b| noise_profile(b, 96, 1.0484));
    let mut out = mosaic.to_vec();
    out.par_chunks_mut(w).enumerate().try_for_each(|(r, row)| {
        if cancelled() {
            return Err(Cancelled);
        }
        if r < 2 || r + 2 >= h {
            return Ok(());
        }
        for (c, p) in row.iter_mut().enumerate().take(w - 2).skip(2) {
            if *p >= 0.95 {
                continue;
            }
            let (color, ref same, _) = phases[(r % 6) * 6 + c % 6];
            let i = r * w + c;
            let mut lo = f32::INFINITY;
            let mut hi = f32::NEG_INFINITY;
            for &offset in same {
                let v = mosaic[i.wrapping_add_signed(offset)];
                lo = lo.min(v);
                hi = hi.max(v);
            }
            if lo > hi || (*p >= lo && *p <= hi) {
                continue;
            }
            let (lo, hi, center) = (encode(lo), encode(hi), encode(*p));
            let sigma = profiles[color][level_bin((lo + hi) * 0.5)];
            let beyond = (center - hi).max(lo - center);
            if sigma <= 1e-5 || beyond <= sigma || beyond >= 5.0 * sigma {
                continue;
            }
            let base = ring(i, w)
                .into_iter()
                .map(|j| encode(mosaic[j]))
                .sum::<f32>()
                / 16.0;
            let new = isolated_value(
                center,
                base,
                [lo, hi],
                sigma,
                blend,
                inner(i, w).into_iter().map(|j| encode(mosaic[j])),
            );
            if new != center {
                *p = decode(new);
            }
        }
        Ok(())
    })?;
    Ok(out)
}

// Raise the noise floor on textured edges using the quietest of four
// overlapping 3x3 quadrants, each without the centre. Scale up the minimum
// to compensate for the downward bias of choosing the quietest quadrant.
fn local_noise(y: &[f32], i: usize, w: usize) -> f32 {
    let mut min_var = f32::INFINITY;
    for start in [i - 2 * w - 2, i - 2 * w, i - 2, i] {
        let mut sum = 0.0;
        let mut sq = 0.0;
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

// Work on the same sqrt-luma buffer as fine-grain smoothing. Record
// only changes so all windows see the original samples without a second
// full-resolution luma plane.
fn clamp_luma(
    rgb: &mut [[f32; 3]],
    y: &mut [f32],
    w: usize,
    h: usize,
    blend: f32,
    cancelled: Cancel,
) -> Result<(), Cancelled> {
    let mut bins: NoiseBins = Default::default();
    for r in (1..h - 1).step_by(5) {
        if cancelled() {
            return Err(Cancelled);
        }
        for c in (1..w - 1).step_by(5) {
            let i = r * w + c;
            let mean = mean3(y, i, w);
            bins[level_bin(mean)].push((y[i] - mean).abs());
        }
    }
    let profile = noise_profile(bins, 128, 1.4826);
    let updates: Vec<_> = (2..h - 2)
        .into_par_iter()
        .map(|r| {
            if cancelled() {
                return Err(Cancelled);
            }
            let mut changes = Vec::new();
            for i in r * w + 2..(r + 1) * w - 2 {
                let center = y[i];
                let mut lo = f32::INFINITY;
                let mut hi = f32::NEG_INFINITY;
                let mut sum = 0.0;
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
                let mut sigma = profile[level_bin(base)];
                if beyond <= sigma {
                    continue;
                }
                sigma = sigma.max(local_noise(y, i, w));
                if sigma <= 1e-5 || beyond <= sigma || beyond >= 5.0 * sigma {
                    continue;
                }
                let new = isolated_value(
                    center,
                    base,
                    [lo, hi],
                    sigma,
                    blend,
                    inner(i, w).into_iter().map(|j| y[j]),
                );
                if new != center {
                    changes.push((i, new));
                }
            }
            Ok(changes)
        })
        .collect::<Result<_, _>>()?;
    for (i, new) in updates.into_iter().flatten() {
        let ratio = decode(new) / decode(y[i]);
        for channel in &mut rgb[i] {
            *channel *= ratio;
        }
        y[i] = new;
    }
    Ok(())
}

fn mean3(y: &[f32], i: usize, w: usize) -> f32 {
    let mut sum = 0.0;
    for r in [i - w, i, i + w] {
        for v in &y[r - 1..=r + 1] {
            sum += *v;
        }
    }
    sum / 9.
}

fn luma(p: &[f32; 3]) -> f32 {
    encode((p[0] + 2.0 * p[1] + p[2]) * 0.25)
}

/// Edge-aware smoothing of the finest luminance grain after X-Trans
/// demosaicing. Its noise sits at the pixel scale (finest band 2-2.7x
/// Camera Raw's at ISO 640-6400 while coarser bands were below it); a 3 x 3
/// bilateral filter on square-root luminance with a range of twice the
/// image's own pixel-scale noise brings that band to Camera Raw's level at
/// ISO 640-4000 for 1-2 % of texture detail (notes: benchmark-results/
/// xtrans-fine-grain.json). Colour ratios are kept.
fn smooth_fine_grain(
    rgb: &mut [[f32; 3]],
    y: &[f32],
    width: usize,
    height: usize,
    cancelled: Cancel,
) -> Result<(), Cancelled> {
    const SPATIAL_SIGMA: f32 = 0.8;
    const RANGE_NOISE: f32 = 2.0;
    if width < 8 || height < 8 {
        return Ok(());
    }
    // Robust pixel-scale noise: median absolute deviation from the 3 x 3
    // mean on a sparse grid (texture is a minority of samples).
    let mut deviations: Vec<f32> = (1..height - 1)
        .step_by(7)
        .flat_map(|r| (1..width - 1).step_by(7).map(move |c| (r, c)))
        .map(|(r, c)| {
            let i = r * width + c;
            (y[i] - mean3(y, i, width)).abs()
        })
        .collect();
    let sigma = 1.4826 * median(&mut deviations);
    if !sigma.is_finite() || sigma <= 1e-5 {
        return Ok(());
    }
    let range = RANGE_NOISE * sigma;
    let inv_range = -0.5 / (range * range);
    let w_edge = (-1.0 / (2.0 * SPATIAL_SIGMA * SPATIAL_SIGMA)).exp();
    let w_corner = (-2.0 / (2.0 * SPATIAL_SIGMA * SPATIAL_SIGMA)).exp();
    let spatial = [
        w_corner, w_edge, w_corner, w_edge, 1.0, w_edge, w_corner, w_edge, w_corner,
    ];
    // The range weight between two neighbours depends on their squared
    // difference only, the same from either side, so each pair's
    // exponential is evaluated once per band (instead of once per pixel and
    // direction); every pixel still sums the same values in the same order.
    let ex = |a: f32, b: f32| {
        let d = a - b;
        (d * d * inv_range).exp()
    };
    const BAND: usize = 64;
    let given_up = AtomicBool::new(false);
    rgb.par_chunks_mut(width * BAND)
        .enumerate()
        .for_each(|(band, rows)| {
            if given_up.load(Ordering::Relaxed) || cancelled() {
                given_up.store(true, Ordering::Relaxed);
                return;
            }
            let r0 = band * BAND;
            let r1 = r0 + rows.len() / width;
            // Interior rows of this band.
            let (first, last) = (r0.max(1), r1.min(height - 1));
            if first >= last {
                return;
            }
            // Pairs between row k and k + 1 for k in first - 1 .. last.
            let k0 = first - 1;
            let pair_rows = last - k0;
            let mut vertical = vec![0.0f32; pair_rows * width];
            let mut diag_right = vec![0.0f32; pair_rows * width];
            let mut diag_left = vec![0.0f32; pair_rows * width];
            for k in k0..last {
                let up = &y[k * width..(k + 1) * width];
                let down = &y[(k + 1) * width..(k + 2) * width];
                let o = (k - k0) * width;
                for c in 0..width {
                    vertical[o + c] = ex(down[c], up[c]);
                }
                for c in 0..width - 1 {
                    diag_right[o + c] = ex(down[c + 1], up[c]);
                }
                for c in 1..width {
                    diag_left[o + c] = ex(down[c - 1], up[c]);
                }
            }
            // Pairs between column c and c + 1 of the interior rows.
            let mut horizontal = vec![0.0f32; (last - first) * width];
            for r in first..last {
                let row = &y[r * width..(r + 1) * width];
                let o = (r - first) * width;
                for c in 0..width - 1 {
                    horizontal[o + c] = ex(row[c + 1], row[c]);
                }
            }
            for r in first..last {
                let up = (r - 1 - k0) * width;
                let here = (r - k0) * width;
                let h = (r - first) * width;
                let row = &mut rows[(r - r0) * width..(r - r0 + 1) * width];
                for (c, pixel) in row.iter_mut().enumerate().take(width - 1).skip(1) {
                    let center = y[r * width + c];
                    let range = [
                        diag_right[up + c - 1],
                        vertical[up + c],
                        diag_left[up + c + 1],
                        horizontal[h + c - 1],
                        1.0,
                        horizontal[h + c],
                        diag_left[here + c],
                        vertical[here + c],
                        diag_right[here + c],
                    ];
                    let (mut sum, mut weights) = (0.0, 0.0);
                    for (i, w_s) in spatial.iter().enumerate() {
                        let v = y[(r + i / 3 - 1) * width + c + i % 3 - 1];
                        let w = w_s * range[i];
                        sum += v * w;
                        weights += w;
                    }
                    let smoothed = sum / weights;
                    if center > 1e-4 {
                        let ratio = decode(smoothed) / decode(center);
                        for channel in pixel.iter_mut() {
                            *channel *= ratio;
                        }
                    }
                }
            }
        });
    if given_up.into_inner() {
        Err(Cancelled)
    } else {
        Ok(())
    }
}

/// One tile with its border, in buffer coordinates. Buffer pixel (0, 0) is
/// at absolute position (`top`, `left`), which may be negative.
#[derive(Default)]
struct Tile {
    data: Vec<f32>,
    colors: Vec<u8>,
    w: usize,
    h: usize,
    top: isize,
    left: isize,
}

struct OutPtr(*mut [f32; 3]);
unsafe impl Send for OutPtr {}
unsafe impl Sync for OutPtr {}

fn run_tiled<F>(
    mosaic: &[f32],
    width: usize,
    height: usize,
    cfa: &CfaPattern,
    cancelled: Cancel,
    kernel: F,
) -> Result<Vec<[f32; 3]>, Cancelled>
where
    F: Fn(&Tile) -> Vec<[f32; 3]> + Sync,
{
    let mut out = vec![[0.0f32; 3]; width * height];
    if width == 0 || height == 0 {
        return Ok(out);
    }
    let tiles_x = width.div_ceil(TILE);
    let tiles_y = height.div_ceil(TILE);
    let ptr = OutPtr(out.as_mut_ptr());
    let given_up = AtomicBool::new(false);
    (0..tiles_x * tiles_y).into_par_iter().for_each(|index| {
        if given_up.load(Ordering::Relaxed) || cancelled() {
            given_up.store(true, Ordering::Relaxed);
            return;
        }
        let ty = index / tiles_x;
        let tx = index % tiles_x;
        let y0 = ty * TILE;
        let x0 = tx * TILE;
        let th = TILE.min(height - y0);
        let tw = TILE.min(width - x0);
        let tile = extract_tile(mosaic, width, height, cfa, y0, x0, th, tw);
        let rgb = kernel(&tile);
        let ptr = &ptr;
        for r in 0..th {
            let src = &rgb[(r + BORDER) * tile.w + BORDER..][..tw];
            // Tiles cover disjoint output rectangles.
            let dst =
                unsafe { std::slice::from_raw_parts_mut(ptr.0.add((y0 + r) * width + x0), tw) };
            for (d, s) in dst.iter_mut().zip(src) {
                *d = s.map(decode);
            }
        }
    });
    if given_up.into_inner() {
        Err(Cancelled)
    } else {
        Ok(out)
    }
}

#[allow(clippy::too_many_arguments)]
fn extract_tile(
    mosaic: &[f32],
    width: usize,
    height: usize,
    cfa: &CfaPattern,
    y0: usize,
    x0: usize,
    th: usize,
    tw: usize,
) -> Tile {
    let mut tile = Tile::default();
    extract_tile_into(&mut tile, mosaic, width, height, cfa, y0, x0, th, tw);
    tile
}

/// `extract_tile` into `tile`'s buffers, which are reused (every value is
/// written).
#[allow(clippy::too_many_arguments)]
fn extract_tile_into(
    tile: &mut Tile,
    mosaic: &[f32],
    width: usize,
    height: usize,
    cfa: &CfaPattern,
    y0: usize,
    x0: usize,
    th: usize,
    tw: usize,
) {
    let w = tw + 2 * BORDER;
    let h = th + 2 * BORDER;
    let top = y0 as isize - BORDER as isize;
    let left = x0 as isize - BORDER as isize;
    tile.data.clear();
    tile.data.resize(w * h, 0.0);
    tile.colors.clear();
    tile.colors.resize(w * h, 0);
    tile.w = w;
    tile.h = h;
    tile.top = top;
    tile.left = left;
    // Columns of the buffer inside the image.
    let inside_from = (-left).clamp(0, w as isize) as usize;
    let inside_to = (width as isize - left).clamp(inside_from as isize, w as isize) as usize;
    let first_phase = left.rem_euclid(cfa.width as isize) as usize;
    for r in 0..h {
        let ay = top + r as isize;
        let pattern_row = ay.rem_euclid(cfa.height as isize) as usize * cfa.width;
        let pattern_row = &cfa.colors[pattern_row..][..cfa.width];
        let colors = &mut tile.colors[r * w..][..w];
        let mut phase = first_phase;
        for color in colors.iter_mut() {
            *color = pattern_row[phase];
            phase += 1;
            if phase == cfa.width {
                phase = 0;
            }
        }
        let data = &mut tile.data[r * w..][..w];
        let row_inside = ay >= 0 && (ay as usize) < height;
        let (from, to) = if row_inside {
            (inside_from, inside_to)
        } else {
            (w, w)
        };
        if from < to {
            let src = &mosaic[ay as usize * width + (left + from as isize) as usize..][..to - from];
            for (d, &s) in data[from..to].iter_mut().zip(src) {
                *d = encode(s);
            }
        }
        for c in (0..from).chain(to..w) {
            let ax = left + c as isize;
            data[c] = encode(nearest_same_color(
                mosaic,
                width,
                height,
                cfa,
                ay,
                ax,
                colors[c] as usize,
            ));
        }
    }
}

/// Value of the nearest in-image sample of `color` to an outside position.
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
    let span_y = cfa.height as isize;
    let span_x = cfa.width as isize;
    let mut best = (isize::MAX, 0.0f32);
    for dy in -span_y..=span_y {
        for dx in -span_x..=span_x {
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

// ---------------------------------------------------------------------------
// Bayer
// ---------------------------------------------------------------------------

const EPS: f32 = 1e-5;
const EPS_SQ: f32 = 1e-10;

/// `len` values of `s` from `base + off`: a tap of a row run, as a slice of
/// the run's length so the loops over it need no bounds checks.
#[inline(always)]
fn run(s: &[f32], base: usize, off: isize, len: usize) -> &[f32] {
    &s[base.wrapping_add_signed(off)..][..len]
}

/// The disc rule: the surrounding direction when it is the more decided.
#[inline(always)]
fn decided(central: f32, around: f32) -> f32 {
    if (0.5 - central).abs() < (0.5 - around).abs() {
        around
    } else {
        central
    }
}

/// Scratch shared by successive Bayer tiles within a Rayon job. A larger
/// tile can grow these buffers.
#[derive(Default)]
struct BayerBuffers {
    planes: [Vec<f32>; 3],
    hp_v: Vec<f32>,
    hp_h: Vec<f32>,
    vh: Vec<f32>,
    hp_p: Vec<f32>,
    hp_q: Vec<f32>,
    pq: Vec<f32>,
    fill: Vec<f32>,
}

/// `buffer` as `n` copies of `value`, reusing its allocation.
fn reset(buffer: &mut Vec<f32>, n: usize, value: f32) {
    buffer.clear();
    buffer.resize(n, value);
}

/// The Bayer kernel on one tile, into fresh buffers (tests).
#[cfg(test)]
fn bayer_tile(tile: &Tile) -> Vec<[f32; 3]> {
    let mut buffers = BayerBuffers::default();
    bayer_planes(tile, &mut buffers);
    let [red, green, blue] = &buffers.planes;
    (0..tile.w * tile.h)
        .map(|i| [red[i], green[i], blue[i]])
        .collect()
}

/// Demosaic Bayer tiles in parallel, reusing scratch within each Rayon job.
fn run_bayer(
    mosaic: &[f32],
    width: usize,
    height: usize,
    cfa: &CfaPattern,
    cancelled: Cancel,
) -> Result<Vec<[f32; 3]>, Cancelled> {
    run_bayer_tiles(mosaic, width, height, cfa, cancelled, BAYER_TILE)
}

fn run_bayer_tiles(
    mosaic: &[f32],
    width: usize,
    height: usize,
    cfa: &CfaPattern,
    cancelled: Cancel,
    tile_size: usize,
) -> Result<Vec<[f32; 3]>, Cancelled> {
    let mut out = vec![[0.0f32; 3]; width * height];
    if width == 0 || height == 0 {
        return Ok(out);
    }
    let tiles_x = width.div_ceil(tile_size);
    let tiles_y = height.div_ceil(tile_size);
    let ptr = OutPtr(out.as_mut_ptr());
    let given_up = AtomicBool::new(false);
    (0..tiles_x * tiles_y).into_par_iter().for_each_init(
        || (Tile::default(), BayerBuffers::default()),
        |(tile, buffers), index| {
            if given_up.load(Ordering::Relaxed) || cancelled() {
                given_up.store(true, Ordering::Relaxed);
                return;
            }
            let y0 = (index / tiles_x) * tile_size;
            let x0 = (index % tiles_x) * tile_size;
            let th = tile_size.min(height - y0);
            let tw = tile_size.min(width - x0);
            extract_tile_into(tile, mosaic, width, height, cfa, y0, x0, th, tw);
            bayer_planes(tile, buffers);
            let [red, green, blue] = &buffers.planes;
            let ptr = &ptr;
            for r in 0..th {
                let start = (r + BORDER) * tile.w + BORDER;
                let (red, green, blue) = (
                    &red[start..][..tw],
                    &green[start..][..tw],
                    &blue[start..][..tw],
                );
                // Tiles cover disjoint output rectangles.
                let dst =
                    unsafe { std::slice::from_raw_parts_mut(ptr.0.add((y0 + r) * width + x0), tw) };
                for (k, d) in dst.iter_mut().enumerate() {
                    *d = [decode(red[k]), decode(green[k]), decode(blue[k])];
                }
            }
        },
    );
    if given_up.into_inner() {
        Err(Cancelled)
    } else {
        Ok(out)
    }
}

/// The Bayer kernel. Every pixel's arithmetic is the reference's
/// (`demosaic_reference::bayer_tile`) in the same order, bit for bit; it
/// runs on colour planes along row runs, computing every position of a run
/// and keeping the result only where the reference writes one, so the
/// loops vectorise. In a Bayer pattern no pass reads a value it writes
/// itself, so the order of positions does not matter. The result is
/// `buffers.planes` (red, green, blue per buffer pixel).
fn bayer_planes(tile: &Tile, buffers: &mut BayerBuffers) {
    let w = tile.w;
    let h = tile.h;
    let cfa = &tile.data[..];
    let col = &tile.colors[..];
    let n = w * h;
    let (w1, w2, w3, w4) = (w as isize, 2 * w as isize, 3 * w as isize, 4 * w as isize);
    let BayerBuffers {
        planes,
        hp_v,
        hp_h,
        vh,
        hp_p,
        hp_q,
        pq,
        fill,
    } = buffers;

    for plane in planes.iter_mut() {
        reset(plane, n, 0.0);
    }
    for i in 0..n {
        planes[col[i] as usize][i] = cfa[i];
    }

    // Direction: squared high-pass along each axis. The kernel
    // [1, -3, -1, 6, -1, -3, 1] sums to zero on both colours of a Bayer
    // line, so flat colour areas give zero whatever their hue.
    reset(hp_v, n, 0.0);
    reset(hp_h, n, 0.0);
    for r in 3..h - 3 {
        let (base, len) = (r * w + 3, w - 6);
        let t = |off| run(cfa, base, off, len);
        let (vm3, vm2, vm1, c0, vp1, vp2, vp3) =
            (t(-w3), t(-w2), t(-w1), t(0), t(w1), t(w2), t(w3));
        let (hm3, hm2, hm1, hp1, hp2, hp3) = (t(-3), t(-2), t(-1), t(1), t(2), t(3));
        let out_v = &mut hp_v[base..][..len];
        let out_h = &mut hp_h[base..][..len];
        for k in 0..len {
            let v = vm3[k] - vm1[k] - vp1[k] + vp3[k] - 3.0 * (vm2[k] + vp2[k]) + 6.0 * c0[k];
            let hz = hm3[k] - hm1[k] - hp1[k] + hp3[k] - 3.0 * (hm2[k] + hp2[k]) + 6.0 * c0[k];
            out_v[k] = v * v;
            out_h[k] = hz * hz;
        }
    }
    reset(vh, n, 0.5);
    for r in 4..h - 4 {
        let (base, len) = (r * w + 4, w - 8);
        let (vu, vc, vd) = (
            run(hp_v, base, -w1, len),
            run(hp_v, base, 0, len),
            run(hp_v, base, w1, len),
        );
        let (hl, hc, hr) = (
            run(hp_h, base, -1, len),
            run(hp_h, base, 0, len),
            run(hp_h, base, 1, len),
        );
        let out = &mut vh[base..][..len];
        for k in 0..len {
            let v = EPS_SQ + vu[k] + vc[k] + vd[k];
            let hz = EPS_SQ + hl[k] + hc[k] + hr[k];
            out[k] = v / (v + hz);
        }
    }

    // Green at red and blue sites.
    {
        let green = &mut planes[1];
        for r in 5..h - 5 {
            let (base, len) = (r * w + 5, w - 10);
            let t = |off| run(cfa, base, off, len);
            let (n4, n3, n2, n1, c0, s1, s2, s3, s4) = (
                t(-w4),
                t(-w3),
                t(-w2),
                t(-w1),
                t(0),
                t(w1),
                t(w2),
                t(w3),
                t(w4),
            );
            let (l4, l3, l2, l1, r1, r2, r3, r4) =
                (t(-4), t(-3), t(-2), t(-1), t(1), t(2), t(3), t(4));
            let d = |off| run(vh, base, off, len);
            let (dc, dnw, dne, dsw, dse) = (d(0), d(-w1 - 1), d(-w1 + 1), d(w1 - 1), d(w1 + 1));
            let colors = &col[base..][..len];
            let out = &mut green[base..][..len];
            for k in 0..len {
                let ci = c0[k];
                let n_grad = EPS
                    + (n1[k] - s1[k]).abs()
                    + (ci - n2[k]).abs()
                    + (n1[k] - n3[k]).abs()
                    + (n2[k] - n4[k]).abs();
                let s_grad = EPS
                    + (s1[k] - n1[k]).abs()
                    + (ci - s2[k]).abs()
                    + (s1[k] - s3[k]).abs()
                    + (s2[k] - s4[k]).abs();
                let w_grad = EPS
                    + (l1[k] - r1[k]).abs()
                    + (ci - l2[k]).abs()
                    + (l1[k] - l3[k]).abs()
                    + (l2[k] - l4[k]).abs();
                let e_grad = EPS
                    + (r1[k] - l1[k]).abs()
                    + (ci - r2[k]).abs()
                    + (r1[k] - r3[k]).abs()
                    + (r2[k] - r4[k]).abs();
                let n_est = n1[k] + 0.5 * (ci - n2[k]);
                let s_est = s1[k] + 0.5 * (ci - s2[k]);
                let w_est = l1[k] + 0.5 * (ci - l2[k]);
                let e_est = r1[k] + 0.5 * (ci - r2[k]);
                let v_est = (s_grad * n_est + n_grad * s_est) / (n_grad + s_grad);
                let h_est = (w_grad * e_est + e_grad * w_est) / (e_grad + w_grad);
                let around = 0.25 * (dnw[k] + dne[k] + dsw[k] + dse[k]);
                let disc = decided(dc[k], around);
                let value = (h_est * disc + v_est * (1.0 - disc)).max(0.0);
                out[k] = if colors[k] == 1 { out[k] } else { value };
            }
        }
    }

    // Diagonal direction at red/blue sites.
    reset(hp_p, n, 0.0);
    reset(hp_q, n, 0.0);
    for r in 3..h - 3 {
        let (base, len) = (r * w + 3, w - 6);
        let t = |off| run(cfa, base, off, len);
        let (p3, p1, q1_, p3_, p2, p2_, c0) = (
            t(-w3 - 3),
            t(-w1 - 1),
            t(w1 + 1),
            t(w3 + 3),
            t(-w2 - 2),
            t(w2 + 2),
            t(0),
        );
        let (q3, q1, qq1, q3_, q2, q2_) = (
            t(-w3 + 3),
            t(-w1 + 1),
            t(w1 - 1),
            t(w3 - 3),
            t(-w2 + 2),
            t(w2 - 2),
        );
        let out_p = &mut hp_p[base..][..len];
        let out_q = &mut hp_q[base..][..len];
        for k in 0..len {
            let p = p3[k] - p1[k] - q1_[k] + p3_[k] - 3.0 * (p2[k] + p2_[k]) + 6.0 * c0[k];
            let q = q3[k] - q1[k] - qq1[k] + q3_[k] - 3.0 * (q2[k] + q2_[k]) + 6.0 * c0[k];
            out_p[k] = p * p;
            out_q[k] = q * q;
        }
    }
    reset(pq, n, 0.5);
    for r in 4..h - 4 {
        let (base, len) = (r * w + 4, w - 8);
        let (pa, pc, pb) = (
            run(hp_p, base, -w1 - 1, len),
            run(hp_p, base, 0, len),
            run(hp_p, base, w1 + 1, len),
        );
        let (qa, qc, qb) = (
            run(hp_q, base, -w1 + 1, len),
            run(hp_q, base, 0, len),
            run(hp_q, base, w1 - 1, len),
        );
        let out = &mut pq[base..][..len];
        for k in 0..len {
            let p = EPS_SQ + pa[k] + pc[k] + pb[k];
            let q = EPS_SQ + qa[k] + qc[k] + qb[k];
            out[k] = p / (p + q);
        }
    }

    // Red at blue sites and blue at red sites, along the diagonals. A row's
    // non-green sites are all of one colour, whose other colour it fills.
    reset(fill, w, 0.0);
    for r in 7..h - 7 {
        let (base, len) = (r * w + 7, w - 14);
        let colors = &col[base..][..len];
        let Some(&own) = col[r * w..(r + 1) * w].iter().find(|&&c| c != 1) else {
            continue;
        };
        let x = 2 - own as usize;
        {
            let (gp, vp) = (&planes[1], &planes[x]);
            let g = |off| run(gp, base, off, len);
            let v = |off| run(vp, base, off, len);
            let (g0, gnw2, gne2, gsw2, gse2) = (g(0), g(-w2 - 2), g(-w2 + 2), g(w2 - 2), g(w2 + 2));
            let (gnw, gne, gsw, gse) = (g(-w1 - 1), g(-w1 + 1), g(w1 - 1), g(w1 + 1));
            let (vnw, vne, vsw, vse) = (v(-w1 - 1), v(-w1 + 1), v(w1 - 1), v(w1 + 1));
            let (vnw3, vne3, vsw3, vse3) = (v(-w3 - 3), v(-w3 + 3), v(w3 - 3), v(w3 + 3));
            let d = |off| run(pq, base, off, len);
            let (dc, dnw, dne, dsw, dse) = (d(0), d(-w1 - 1), d(-w1 + 1), d(w1 - 1), d(w1 + 1));
            let out = &mut fill[..len];
            for k in 0..len {
                let nw_grad = EPS
                    + (vnw[k] - vse[k]).abs()
                    + (vnw[k] - vnw3[k]).abs()
                    + (g0[k] - gnw2[k]).abs();
                let ne_grad = EPS
                    + (vne[k] - vsw[k]).abs()
                    + (vne[k] - vne3[k]).abs()
                    + (g0[k] - gne2[k]).abs();
                let sw_grad = EPS
                    + (vsw[k] - vne[k]).abs()
                    + (vsw[k] - vsw3[k]).abs()
                    + (g0[k] - gsw2[k]).abs();
                let se_grad = EPS
                    + (vse[k] - vnw[k]).abs()
                    + (vse[k] - vse3[k]).abs()
                    + (g0[k] - gse2[k]).abs();
                let p_est = (nw_grad * (vse[k] - gse[k]) + se_grad * (vnw[k] - gnw[k]))
                    / (nw_grad + se_grad);
                let q_est = (ne_grad * (vsw[k] - gsw[k]) + sw_grad * (vne[k] - gne[k]))
                    / (ne_grad + sw_grad);
                let around = 0.25 * (dnw[k] + dne[k] + dsw[k] + dse[k]);
                let disc = decided(dc[k], around);
                out[k] = (g0[k] + (1.0 - disc) * p_est + disc * q_est).max(0.0);
            }
        }
        let dst = &mut planes[x][base..][..len];
        for k in 0..len {
            if colors[k] != 1 {
                dst[k] = fill[k];
            }
        }
    }

    // Red and blue at green sites, along the axes.
    for r in 10..h - 10 {
        let (base, len) = (r * w + 10, w - 20);
        let colors = &col[base..][..len];
        for x in [0usize, 2] {
            {
                let (gp, vp) = (&planes[1], &planes[x]);
                let g = |off| run(gp, base, off, len);
                let v = |off| run(vp, base, off, len);
                let (g0, gn2, gs2, gw2, ge2) = (g(0), g(-w2), g(w2), g(-2), g(2));
                let (gn1, gs1, gw1, ge1) = (g(-w1), g(w1), g(-1), g(1));
                let (vn1, vs1, vn3, vs3) = (v(-w1), v(w1), v(-w3), v(w3));
                let (vw1, ve1, vw3, ve3) = (v(-1), v(1), v(-3), v(3));
                let d = |off| run(vh, base, off, len);
                let (dc, dnw, dne, dsw, dse) = (d(0), d(-w1 - 1), d(-w1 + 1), d(w1 - 1), d(w1 + 1));
                let out = &mut fill[..len];
                for k in 0..len {
                    let around = 0.25 * (dnw[k] + dne[k] + dsw[k] + dse[k]);
                    let disc = decided(dc[k], around);
                    let gi = g0[k];
                    let n_grad = EPS
                        + (gi - gn2[k]).abs()
                        + (vn1[k] - vs1[k]).abs()
                        + (vn1[k] - vn3[k]).abs();
                    let s_grad = EPS
                        + (gi - gs2[k]).abs()
                        + (vs1[k] - vn1[k]).abs()
                        + (vs1[k] - vs3[k]).abs();
                    let w_grad = EPS
                        + (gi - gw2[k]).abs()
                        + (vw1[k] - ve1[k]).abs()
                        + (vw1[k] - vw3[k]).abs();
                    let e_grad = EPS
                        + (gi - ge2[k]).abs()
                        + (ve1[k] - vw1[k]).abs()
                        + (ve1[k] - ve3[k]).abs();
                    let n_est = vn1[k] - gn1[k];
                    let s_est = vs1[k] - gs1[k];
                    let w_est = vw1[k] - gw1[k];
                    let e_est = ve1[k] - ge1[k];
                    let v_est = (n_grad * s_est + s_grad * n_est) / (n_grad + s_grad);
                    let h_est = (e_grad * w_est + w_grad * e_est) / (e_grad + w_grad);
                    out[k] = (gi + (1.0 - disc) * v_est + disc * h_est).max(0.0);
                }
            }
            let dst = &mut planes[x][base..][..len];
            for k in 0..len {
                if colors[k] == 1 {
                    dst[k] = fill[k];
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// X-Trans and other RGB patterns
// ---------------------------------------------------------------------------

/// Per direction, for red and blue: (row offset, column offset, geometric
/// weight).
pub type PhaseTaps = [[Vec<(isize, isize, f32)>; 2]; 4];

// One refinement of green and colour (two measured 80 ms more on 40 MP for
// 3-9 % less false colour, which stays about half of Capture One's and
// Camera Raw's; notes: PROGRESS.md 2026-10-07).
const REFINE_PASSES: usize = 1;
const CHROMA_A: f32 = 2.0;
const EDGE_K: f32 = 0.2;
const CHROMA_B: f32 = 1.0;
const DIRECTIONS: [(isize, isize); 4] = [(0, 1), (1, 0), (1, 1), (1, -1)];

/// Per pattern phase and direction: where the nearest greens and the
/// nearest samples of the pixel's own colour lie along the line, and which
/// samples of each colour surround the pixel.
pub struct DirectionalTables {
    pub period_w: usize,
    pub period_h: usize,
    /// [phase][direction]
    pub green: Vec<[Option<GreenLine>; 4]>,
    /// [phase][colour]: offsets (dy, dx) of that colour within ±2.
    neighbours: Vec<[Vec<(isize, isize)>; 3]>,
}

#[derive(Clone, Copy)]
pub struct GreenLine {
    /// Distances (in steps) to the nearest green before and after.
    pub a: isize,
    pub b: isize,
    /// Distances to the nearest own-colour sample before and after.
    pub own: Option<(isize, isize)>,
}

impl DirectionalTables {
    pub fn new(cfa: &CfaPattern) -> Self {
        // A period that is a multiple of both pattern sizes keeps lookups
        // simple for odd layouts too.
        let period_w = cfa.width;
        let period_h = cfa.height;
        let mut green = Vec::with_capacity(period_w * period_h);
        let mut neighbours = Vec::with_capacity(period_w * period_h);
        for r in 0..period_h as isize {
            for c in 0..period_w as isize {
                let own = cfa.color(r, c);
                let mut lines = [None; 4];
                if own != 1 {
                    for (d, &(dy, dx)) in DIRECTIONS.iter().enumerate() {
                        let find = |sign: isize, color: usize, max: isize| {
                            (1..=max)
                                .find(|&k| cfa.color(r + sign * k * dy, c + sign * k * dx) == color)
                        };
                        if let (Some(a), Some(b)) = (find(-1, 1, 3), find(1, 1, 3)) {
                            let own_line = match (find(-1, own, 6), find(1, own, 6)) {
                                (Some(s1), Some(s2)) => Some((s1, s2)),
                                _ => None,
                            };
                            lines[d] = Some(GreenLine {
                                a,
                                b,
                                own: own_line,
                            });
                        }
                    }
                }
                green.push(lines);
                let mut by_color: [Vec<(isize, isize)>; 3] = Default::default();
                for dy in -2..=2isize {
                    for dx in -2..=2isize {
                        if dy == 0 && dx == 0 {
                            continue;
                        }
                        by_color[cfa.color(r + dy, c + dx)].push((dy, dx));
                    }
                }
                neighbours.push(by_color);
            }
        }
        Self {
            period_w,
            period_h,
            green,
            neighbours,
        }
    }

    #[inline]
    fn phase(&self, row: isize, col: isize) -> usize {
        row.rem_euclid(self.period_h as isize) as usize * self.period_w
            + col.rem_euclid(self.period_w as isize) as usize
    }
}

/// Per phase, direction and colour slot (red, blue): the buffer offsets of
/// that colour within ±2 and their weights, higher along the direction than
/// across it.
pub fn phase_taps(tables: &DirectionalTables) -> Vec<PhaseTaps> {
    tables
        .neighbours
        .iter()
        .map(|by_color| {
            std::array::from_fn(|d| {
                let (dy, dx) = DIRECTIONS[d];
                let norm = ((dy * dy + dx * dx) as f32).sqrt();
                let (uy, ux) = (dy as f32 / norm, dx as f32 / norm);
                std::array::from_fn(|slot| {
                    by_color[if slot == 0 { 0 } else { 2 }]
                        .iter()
                        .map(|&(oy, ox)| {
                            let along = oy as f32 * uy + ox as f32 * ux;
                            let across = oy as f32 * ux - ox as f32 * uy;
                            (oy, ox, 1.0 / (0.5 + along * along + 4.0 * across * across))
                        })
                        .collect()
                })
            })
        })
        .collect()
}

fn directional_tile(tile: &Tile, tables: &DirectionalTables) -> Vec<[f32; 3]> {
    let w = tile.w;
    let h = tile.h;
    let n = w * h;
    let data = &tile.data;
    let col = &tile.colors;
    let phase = |r: usize, c: usize| tables.phase(tile.top + r as isize, tile.left + c as isize);

    // 1. Green along each direction.
    let mut greens: [Vec<f32>; 4] = std::array::from_fn(|_| data.clone());
    for r in 3..h - 3 {
        for c in 3..w - 3 {
            let i = r * w + c;
            if col[i] == 1 {
                continue;
            }
            // Clamp to the greens around the pixel.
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
            let lines = &tables.green[phase(r, c)];
            let mut fallback = None;
            for (d, &(dy, dx)) in DIRECTIONS.iter().enumerate() {
                let step = dy * w as isize + dx;
                let at = |k: isize| data[(i as isize + k * step) as usize];
                let value = match lines[d] {
                    Some(line)
                        if r as isize >= 6
                            && (r as isize) < h as isize - 6
                            && c as isize >= 6
                            && (c as isize) < w as isize - 6 =>
                    {
                        let (a, b) = (line.a as f32, line.b as f32);
                        let ga = at(-line.a);
                        let gb = at(line.b);
                        let mut g = (b * ga + a * gb) / (a + b);
                        if let Some((s1, s2)) = line.own {
                            let (f1, f2) = (s1 as f32, s2 as f32);
                            let own_interp = (f2 * at(-s1) + f1 * at(s2)) / (f1 + f2);
                            g += a * b / (f1 * f2) * (data[i] - own_interp);
                        }
                        Some(g)
                    }
                    _ => None,
                };
                match value {
                    Some(g) => {
                        greens[d][i] = if lo <= hi {
                            g.clamp(lo, hi)
                        } else {
                            g.max(0.0)
                        }
                    }
                    None => {
                        let g =
                            *fallback.get_or_insert(if lo <= hi { 0.5 * (lo + hi) } else { 0.0 });
                        greens[d][i] = g;
                    }
                }
            }
        }
    }

    // 2. Red and blue per direction from colour differences. Per pattern
    // phase, direction and colour: the buffer offsets of that colour within
    // ±2 and their weights, higher along the direction than across it.
    // Per phase, direction and slot: (row offset, column offset, weight).
    let taps = phase_taps(tables);
    let phases: Vec<u8> = (0..n).map(|i| phase(i / w, i % w) as u8).collect();
    // Pixels one pattern period apart share their taps. Rows are split by
    // column phase (`deinterleave`) so that those pixels, and each of their
    // taps, lie next to each other and the loops below run as vector
    // instructions; every pixel still performs exactly the scalar
    // operations in the same order (bit-identical output).
    let period = tables.period_w;
    let w_planar = w.div_ceil(period);
    let deinterleave = |src: &[f32], out: &mut Vec<f32>| {
        out.clear();
        out.resize(h * period * w_planar, 0.0);
        for r in 0..h {
            let row = &src[r * w..(r + 1) * w];
            for q in 0..period.min(w) {
                let dst = &mut out[(r * period + q) * w_planar..][..w_planar];
                for (d, &v) in dst.iter_mut().zip(row[q..].iter().step_by(period)) {
                    *d = v;
                }
            }
        }
    };
    let mut data_planar = Vec::new();
    deinterleave(data, &mut data_planar);
    let mut green_planar = Vec::new();
    let mut sum = vec![0.0f32; w_planar];
    let mut weight = vec![0.0f32; w_planar];
    // One output row, split by column phase like the inputs.
    let mut row_out = vec![[0.0f32; 3]; period * w_planar];
    let mut rb_pass = |greens: &[Vec<f32>; 4], candidates: &mut [Vec<[f32; 3]>; 4]| {
        for (d, out) in candidates.iter_mut().enumerate() {
            deinterleave(&greens[d], &mut green_planar);
            let gp = &green_planar;
            let dp = &data_planar;
            for r in 2..h - 2 {
                for q in 0..period.min(w) {
                    let row_out = &mut row_out[q * w_planar..(q + 1) * w_planar];
                    // Columns c = cc · period + q with 2 <= c < w - 2.
                    let start = if q >= 2 { 0 } else { (2 - q).div_ceil(period) };
                    let end = if w - 2 > q {
                        (w - 2 - q).div_ceil(period)
                    } else {
                        0
                    };
                    if start >= end {
                        continue;
                    }
                    let m = end - start;
                    let own = col[r * w + q] as usize;
                    let phase_taps = &taps[phases[r * w + q] as usize][d];
                    let row = (r * period + q) * w_planar + start;
                    let gi = &gp[row..row + m];
                    for (slot, x) in [0usize, 2].into_iter().enumerate() {
                        if x == own {
                            let own_values = &dp[row..row + m];
                            for (o, &v) in row_out[start..end].iter_mut().zip(own_values) {
                                o[x] = v;
                            }
                            continue;
                        }
                        let (sum, weight) = (&mut sum[..m], &mut weight[..m]);
                        sum.fill(0.0);
                        weight.fill(0.0);
                        for &(oy, ox, geometric) in &phase_taps[slot] {
                            let shifted = q as isize + ox;
                            let tap_q = shifted.rem_euclid(period as isize) as usize;
                            let tap_cc = start as isize + shifted.div_euclid(period as isize);
                            let at = ((r as isize + oy) as usize * period + tap_q) * w_planar
                                + tap_cc as usize;
                            let gk = &gp[at..at + m];
                            let dk = &dp[at..at + m];
                            for ((((s, wt), &gk), &dk), &gi) in sum
                                .iter_mut()
                                .zip(weight.iter_mut())
                                .zip(gk)
                                .zip(dk)
                                .zip(gi)
                            {
                                // Samples whose green differs from the pixel's
                                // count less, so colour does not bleed across
                                // edges: weight / (1 + (Δg / (0.2 (g + gᵢ)))²).
                                let scale = EDGE_K * (gk + gi) + 1e-4;
                                let dg = gk - gi;
                                let wgt = geometric * scale * scale / (scale * scale + dg * dg);
                                *s += wgt * (dk - gk);
                                *wt += wgt;
                            }
                        }
                        for (((o, &s), &wt), &g) in row_out[start..end]
                            .iter_mut()
                            .zip(sum.iter())
                            .zip(weight.iter())
                            .zip(gi)
                        {
                            o[x] = if wt > 0.0 { (g + s / wt).max(0.0) } else { g };
                        }
                    }
                    for (o, &g) in row_out[start..end].iter_mut().zip(gi) {
                        o[1] = g;
                    }
                }
                // Back to pixel order: columns 2 .. w - 2 of this row.
                let dst = &mut out[r * w..(r + 1) * w];
                for q in 0..period.min(w) {
                    let src = &row_out[q * w_planar..(q + 1) * w_planar];
                    for (c, v) in (q..w).step_by(period).zip(src) {
                        if c >= 2 && c < w - 2 {
                            dst[c] = *v;
                        }
                    }
                }
            }
        }
    };
    let mut candidates: [Vec<[f32; 3]>; 4] = std::array::from_fn(|_| vec![[0.0f32; 3]; n]);
    rb_pass(&greens, &mut candidates);
    // Green again from colour differences at the nearest greens along each
    // direction, now that those carry red and blue; then red and blue again.
    for _ in 0..REFINE_PASSES {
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
                    greens[d][i] = (data[i] + (b * da + a * db) / (a + b)).max(0.0);
                }
            }
        }
        rb_pass(&greens, &mut candidates);
    }

    // 3. Smoothness of each candidate along its direction, in a
    // perceptual space; per pixel keep the smoothest directions.
    let mut lab = vec![[0.0f32; 3]; n];
    let mut roughness: [Vec<f32>; 4] = std::array::from_fn(|_| vec![0.0f32; n]);
    for (d, &(dy, dx)) in DIRECTIONS.iter().enumerate() {
        let cand = &candidates[d];
        for r in 2..h - 2 {
            for c in 2..w - 2 {
                let i = r * w + c;
                let [pr, pg, pb] = cand[i];
                // The values are square-root encoded, close enough to
                // perceptual lightness; chroma weighted as in CIELab.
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
    // Horizontal triples, summed left to right as the 3×3 window below
    // used to (same rounding, a third of the loads).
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

    let mut rgb = vec![[0.0f32; 3]; n];
    for r in 0..h {
        for c in 0..w {
            let i = r * w + c;
            if r < 6 || c < 6 || r >= h - 6 || c >= w - 6 {
                rgb[i] = candidates[0][i];
                continue;
            }
            let mut sums = [0.0f32; 4];
            for (d, triple) in triples.iter().enumerate() {
                let mut s = 0.0;
                for dy in -1..=1isize {
                    s += triple[(i as isize + dy * w as isize) as usize];
                }
                sums[d] = s;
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
            rgb[i] = [acc[0] / count, acc[1] / count, acc[2] / count];
            // Keep measured samples exact.
            let own = col[i] as usize;
            rgb[i][own] = data[i];
        }
    }
    rgb
}

#[cfg(test)]
#[path = "demosaic_reference.rs"]
mod demosaic_reference;

#[cfg(test)]
mod tests {
    #[test]
    fn fine_grain_smoothing_keeps_edges_and_lowers_noise() {
        let (w, h) = (64, 64);
        let mut state = 12345u32;
        let mut noise = || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 8) as f32 / (1u32 << 24) as f32 - 0.5
        };
        // Left half 0.1, right half 0.4, with 2 % pixel noise.
        let mut rgb: Vec<[f32; 3]> = (0..w * h)
            .map(|i| {
                let base = if i % w < w / 2 { 0.1 } else { 0.4 };
                let v = base * (1.0 + 0.04 * noise());
                [v, v, v]
            })
            .collect();
        let spread = |rgb: &[[f32; 3]]| {
            let vals: Vec<f32> = (8..56)
                .flat_map(|r| (4..24).map(move |c| r * w + c))
                .map(|i| rgb[i][1])
                .collect();
            let mean = vals.iter().sum::<f32>() / vals.len() as f32;
            (vals.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / vals.len() as f32).sqrt()
        };
        let before = spread(&rgb);
        let y: Vec<_> = rgb.iter().map(luma).collect();
        smooth_fine_grain(&mut rgb, &y, w, h, &|| false).unwrap();
        assert!(spread(&rgb) < 0.8 * before, "{} vs {before}", spread(&rgb));
        // The edge between the halves stays sharp.
        let left = rgb[32 * w + w / 2 - 1][1];
        let right = rgb[32 * w + w / 2][1];
        assert!(left < 0.12 && right > 0.38, "{left} {right}");
    }

    use super::*;

    #[test]
    fn bayer_points_reach_the_bayer_kernel_unchanged() {
        let (w, h) = (149, 157);
        for pattern in [bayer(), CfaPattern::new(2, 2, vec![1, 2, 0, 1]).unwrap()] {
            let mosaic: Vec<_> = (0..w * h)
                .map(|i| {
                    if i % 541 == 0 {
                        0.35
                    } else {
                        0.15 + (i * 7919 % 103) as f32 * 0.001
                    }
                })
                .collect();
            let reference = run_tiled(&mosaic, w, h, &pattern, &|| false, bayer_tile).unwrap();
            let actual = demosaic(&mosaic, w, h, &pattern);
            assert!(
                actual
                    .iter()
                    .zip(reference)
                    .all(|(a, b)| a.map(f32::to_bits) == b.map(f32::to_bits))
            );
        }
    }

    #[test]
    fn isolated_points_fade_in_with_noise_and_keep_strong_peaks() {
        let (w, h) = (384, 384);
        let cfa = xtrans();
        let mut state = 31415u32;
        let noisy: Vec<_> = (0..w * h)
            .map(|_| {
                state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                decode(0.4 + ((state >> 8) as f32 / 16777216.0 - 0.5) * 0.12)
            })
            .collect();
        let quiet: Vec<_> = noisy.iter().map(|v| 0.16 + (*v - 0.16) * 0.01).collect();
        assert_eq!(noise_blend(&quiet, w, h, &cfa), 0.0);
        assert_eq!(noise_blend(&noisy, w, h, &cfa), 1.0);
        let mut mosaic = noisy;
        let i = 190 * w + 190;
        for r in 188..=192 {
            mosaic[r * w + 188..=r * w + 192].fill(0.16);
        }
        mosaic[i] = decode(0.48);
        let full = clamp_mosaic(&mosaic, w, h, &cfa, 1.0, &|| false).unwrap();
        let half = clamp_mosaic(&mosaic, w, h, &cfa, 0.5, &|| false).unwrap();
        assert!(full[i] < half[i] && half[i] < mosaic[i]);
        for v in [0.8, 1.0] {
            mosaic[i] = v;
            assert_eq!(
                clamp_mosaic(&mosaic, w, h, &cfa, 1.0, &|| false).unwrap()[i],
                v
            );
        }
        let mut y: Vec<_> = mosaic.iter().copied().map(encode).collect();
        y[i] = 0.48;
        let mut rgb: Vec<_> = y.iter().map(|&v| [decode(v); 3]).collect();
        clamp_luma(&mut rgb, &mut y, w, h, 1.0, &|| false).unwrap();
        assert!(y[i] < 0.48 && y[i] > 0.4);
        assert!((luma(&rgb[i]) - y[i]).abs() < 1e-6);
        assert_eq!(rgb[i][0], rgb[i][2]);
    }

    #[test]
    fn xtrans_point_clamp_preserves_star_peaks_and_trail_contrast() {
        let (w, h) = (180, 144);
        let cfa = xtrans();
        let widths = [1.0_f32, 1.3, 1.8, 2.5, 3.5];
        let snrs = [6.0, 9.0, 14.0, 24.0, 45.0];
        let star_columns = 0..3 * snrs.len();
        let star_x = |col: usize| 12 + 11 * col;
        let star_y = |row| 12 + 16 * row;
        let trail_y = |x: usize| 90.0 + x as f32 / 12.0;
        let gaussian = |distance_sq: f32, fwhm: f32| {
            (-4.0 * std::f32::consts::LN_2 * distance_sq / (fwhm * fwhm)).exp()
        };

        // Sample neutral light at each sensel. Vary both CFA phase and
        // subpixel position so a single pixel alignment cannot determine the median.
        // Use the study's sky level, shot/read noise and peak SNR range.
        let sky_level = 0.015;
        let noise_sigma = |signal: f32| (0.0045 * signal + 0.0022_f32.powi(2)).sqrt();
        let sky_sigma = noise_sigma(sky_level);
        let mut mosaic = vec![sky_level; w * h];
        for (row, fwhm) in widths.into_iter().enumerate() {
            let cy = star_y(row);
            for col in star_columns.clone() {
                let cx = star_x(col);
                for y in cy - 6..=cy + 6 {
                    for x in cx - 6..=cx + 6 {
                        let dx = x as f32 - cx as f32 - (col % 3) as f32 / 3.0;
                        let dy = y as f32 - cy as f32 - (col % 4) as f32 / 4.0;
                        let peak = snrs[col % snrs.len()] * sky_sigma;
                        mosaic[y * w + x] += peak * gaussian(dx * dx + dy * dy, fwhm);
                    }
                }
            }
        }
        for x in 10..w - 10 {
            let cy = trail_y(x);
            for y in cy as usize - 6..=cy as usize + 6 {
                mosaic[y * w + x] += 20.0 * sky_sigma * gaussian((y as f32 - cy).powi(2), 2.5);
            }
        }
        let mut seed = 31415u32;
        let mut uniform = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            ((seed >> 8) + 1) as f32 / 16777216.0
        };
        for sample in &mut mosaic {
            let normal = (-2.0 * uniform().ln()).sqrt() * (std::f32::consts::TAU * uniform()).cos();
            *sample = (*sample + normal * noise_sigma(*sample)).max(0.0);
        }

        let blend = noise_blend(&mosaic, w, h, &cfa);
        assert_eq!(blend, 1.0);
        let tables = DirectionalTables::new(&cfa);
        let cleaned = clamp_mosaic(&mosaic, w, h, &cfa, blend, &|| false).unwrap();
        let mut on = xtrans_cpu(&cleaned, w, h, &cfa, &tables);
        let mut y: Vec<_> = on.iter().map(luma).collect();
        clamp_luma(&mut on, &mut y, w, h, blend, &|| false).unwrap();
        smooth_fine_grain(&mut on, &y, w, h, &|| false).unwrap();

        // Exercise the production stage order on the same fixture. On CPU the
        // expected difference is zero; the 1e-6 bound allows GPU rounding
        // differences if a device is registered.
        let entry = demosaic(&mosaic, w, h, &cfa);
        assert_eq!(entry.len(), on.len());
        let mean_difference = entry
            .iter()
            .flatten()
            .zip(on.iter().flatten())
            .map(|(actual, expected)| f64::from((actual - expected).abs()))
            .sum::<f64>()
            / (on.len() * 3) as f64;
        assert!(
            mean_difference < 1e-6,
            "normal demosaic entry differs from the CPU stages by {mean_difference:e} on average"
        );

        let mut off = xtrans_cpu(&mosaic, w, h, &cfa, &tables);
        let y: Vec<_> = off.iter().map(luma).collect();
        smooth_fine_grain(&mut off, &y, w, h, &|| false).unwrap();

        // Measure contrast in square-root luminance against the same sky region in each render.
        // The sloping trail and its six-row footprint reach row 110. Start
        // the sky window at row 126 to keep trail pixels out of the median.
        let sky = |image: &[[f32; 3]]| {
            median(&mut image[126 * w..134 * w].iter().map(luma).collect::<Vec<_>>())
        };
        let (sky_on, sky_off) = (sky(&on), sky(&off));
        for (row, fwhm) in widths.into_iter().enumerate() {
            let cy = star_y(row);
            let typical_peak = |image: &[[f32; 3]], sky: f32| {
                let mut peaks: Vec<_> = star_columns
                    .clone()
                    .map(|col| {
                        let cx = star_x(col);
                        (cy - 2..=cy + 2)
                            .flat_map(|y| &image[y * w + cx - 2..=y * w + cx + 2])
                            .map(luma)
                            .fold(f32::NEG_INFINITY, f32::max)
                            - sky
                    })
                    .collect();
                median(&mut peaks)
            };
            let peak_off = typical_peak(&off, sky_off);
            assert!(peak_off > 0.0);
            let retention = typical_peak(&on, sky_on) / peak_off;
            // XTDOT2 measured at least 99.28% for wider stars. Allow rounding
            // to 99% for this sensor-space proxy for rendered L*.
            // Known gap: narrow stars can fall to about 60% (notes:
            // benchmark-results/xtdot2-2026-12-14). The 50% floor leaves
            // headroom below the measured 58% worst case and allows improvements.
            let minimum = if row < 2 { 0.50 } else { 0.99 };
            assert!(
                retention >= minimum,
                "FWHM {fwhm} px retained {retention:.4}"
            );
        }

        let trail_contrast = |image: &[[f32; 3]], sky: f32| {
            (16..w - 16)
                .map(|x| luma(&image[trail_y(x).round() as usize * w + x]) - sky)
                .sum::<f32>()
                / (w - 32) as f32
        };
        let off_contrast = trail_contrast(&off, sky_off);
        assert!(off_contrast > 0.0);
        let retention = trail_contrast(&on, sky_on) / off_contrast;
        // Trail contrast rose slightly in both XTDOT2 edits. Allow 1% loss
        // for sampling the trail on the sensor grid.
        assert!(
            retention >= 0.99,
            "trail retained {retention:.4} of contrast"
        );
    }

    fn bayer() -> CfaPattern {
        CfaPattern::new(2, 2, vec![0, 1, 1, 2]).unwrap()
    }

    fn xtrans() -> CfaPattern {
        let rows = ["GGRGGB", "GGBGGR", "BRGRBG", "GGBGGR", "GGRGGB", "RBGBRG"];
        let colors = rows
            .iter()
            .flat_map(|row| {
                row.chars().map(|ch| match ch {
                    'R' => 0u8,
                    'G' => 1,
                    _ => 2,
                })
            })
            .collect();
        CfaPattern::new(6, 6, colors).unwrap()
    }

    fn mosaic_of(
        width: usize,
        height: usize,
        cfa: &CfaPattern,
        f: impl Fn(usize, usize) -> [f32; 3],
    ) -> Vec<f32> {
        let mut out = vec![0.0; width * height];
        for y in 0..height {
            for x in 0..width {
                out[y * width + x] = f(y, x)[cfa.color(y as isize, x as isize)];
            }
        }
        out
    }

    /// Timing on a 40 MP X-Trans and a 45 MP Bayer mosaic (run with
    /// `cargo test --release -p rawtonic-app --lib demosaic_speed -- --ignored --nocapture`),
    /// plus a checksum to confirm optimisations leave the output unchanged.
    #[test]
    #[ignore]
    fn demosaic_speed() {
        for (name, cfa, w, h) in [
            ("x-trans", xtrans(), 7752, 5178),
            ("bayer", bayer(), 8280, 5520),
        ] {
            let mosaic = mosaic_of(w, h, &cfa, |y, x| {
                let t = ((x * 7 + y * 13) % 97) as f32 / 97.0;
                [
                    0.1 + 0.6 * t,
                    0.2 + 0.3 * ((y % 31) as f32 / 31.0),
                    0.05 + 0.4 * ((x % 17) as f32 / 17.0),
                ]
            });
            let _ = demosaic(&mosaic[..w * 64], w, 64, &cfa);
            let started = std::time::Instant::now();
            let rgb = demosaic(&mosaic, w, h, &cfa);
            let ms = started.elapsed().as_secs_f64() * 1000.0;
            let sum = rgb.iter().flatten().fold(0xcbf29ce484222325u64, |h, v| {
                (h ^ v.to_bits() as u64).wrapping_mul(0x100000001b3)
            });
            println!("{name}: {ms:.0} ms, checksum {sum:016x}");
            if cfa.is_bayer() {
                let started = std::time::Instant::now();
                let reference = run_tiled(
                    &mosaic,
                    w,
                    h,
                    &cfa,
                    &|| false,
                    super::demosaic_reference::bayer_tile,
                )
                .unwrap();
                let ms = started.elapsed().as_secs_f64() * 1000.0;
                println!("{name} reference kernel: {ms:.0} ms");
                assert!(reference == rgb, "the reference kernel differs");
            }
        }
    }

    /// The planar Bayer kernel gives the reference's every value bit for
    /// bit: all four Bayer phases, tiles of several sizes (image edges with
    /// their padding included), noise, steps, zeros and huge values.
    #[test]
    fn bayer_kernel_matches_the_reference_bit_for_bit() {
        let mut state = 0x9e37_79b9u32;
        let mut noise = move || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 8) as f32 / (1u32 << 24) as f32
        };
        for colors in [[0u8, 1, 1, 2], [1, 0, 2, 1], [1, 2, 0, 1], [2, 1, 1, 0]] {
            let cfa = CfaPattern::new(2, 2, colors.to_vec()).unwrap();
            assert!(cfa.is_bayer());
            for (w, h) in [(41usize, 43usize), (97, 64), (600, 530), (1100, 90)] {
                let mosaic: Vec<f32> = (0..w * h)
                    .map(|i| {
                        let (y, x) = (i / w, i % w);
                        let v = noise();
                        match (x * 3 + y * 7) % 23 {
                            0 => 0.0,
                            1 => 1e30,
                            2 => -0.5,
                            3 => f32::MIN_POSITIVE,
                            4 | 5 => v * 40.0,
                            _ if x > w / 2 => 0.2 + 0.05 * v,
                            _ => v * v,
                        }
                    })
                    .collect();
                let tiles_x = w.div_ceil(TILE);
                for index in 0..tiles_x * h.div_ceil(TILE) {
                    let (y0, x0) = ((index / tiles_x) * TILE, (index % tiles_x) * TILE);
                    let tile = extract_tile(
                        &mosaic,
                        w,
                        h,
                        &cfa,
                        y0,
                        x0,
                        TILE.min(h - y0),
                        TILE.min(w - x0),
                    );
                    let new = bayer_tile(&tile);
                    let old = super::demosaic_reference::bayer_tile(&tile);
                    assert_eq!(new.len(), old.len());
                    for (i, (a, b)) in new.iter().zip(&old).enumerate() {
                        assert_eq!(
                            a.map(f32::to_bits),
                            b.map(f32::to_bits),
                            "{colors:?} {w}x{h} tile {index} pixel {i}: {a:?} vs {b:?}"
                        );
                    }
                }
            }
        }
    }

    /// One thread, one tile, best of 15: the Bayer kernel against its
    /// reference (`-- --ignored --nocapture bayer_kernel_speed`).
    #[test]
    #[ignore]
    fn bayer_kernel_speed() {
        let cfa = bayer();
        let (w, h) = (1200, 1200);
        let mosaic = mosaic_of(w, h, &cfa, |y, x| {
            let t = ((x * 7 + y * 13) % 97) as f32 / 97.0;
            [
                0.1 + 0.6 * t,
                0.2 + 0.3 * ((y % 31) as f32 / 31.0),
                0.05 + 0.4 * ((x % 17) as f32 / 17.0),
            ]
        });
        let tile = extract_tile(&mosaic, w, h, &cfa, TILE, TILE, TILE, TILE);
        let best = |kernel: &dyn Fn(&Tile) -> Vec<[f32; 3]>| {
            (0..15)
                .map(|_| {
                    let started = std::time::Instant::now();
                    std::hint::black_box(kernel(std::hint::black_box(&tile)));
                    started.elapsed().as_secs_f64() * 1000.0
                })
                .fold(f64::MAX, f64::min)
        };
        let timed = |f: &dyn Fn()| {
            (0..15)
                .map(|_| {
                    let started = std::time::Instant::now();
                    f();
                    started.elapsed().as_secs_f64() * 1000.0
                })
                .fold(f64::MAX, f64::min)
        };
        let extract = timed(&|| {
            std::hint::black_box(extract_tile(&mosaic, w, h, &cfa, TILE, TILE, TILE, TILE));
        });
        println!("extract {extract:.2} ms");
        let n = tile.w * tile.h;
        let alloc = (0..15)
            .map(|_| {
                let started = std::time::Instant::now();
                let buffers: Vec<Vec<f32>> = (0..11).map(|k| vec![k as f32; n]).collect();
                std::hint::black_box(&buffers);
                started.elapsed().as_secs_f64() * 1000.0
            })
            .fold(f64::MAX, f64::min);
        println!("11 fresh tile buffers: {alloc:.2} ms");
        println!(
            "tile {}x{}: kernel {:.2} ms, reference {:.2} ms",
            tile.w,
            tile.h,
            best(&bayer_tile),
            best(&super::demosaic_reference::bayer_tile)
        );
        // Per output pixel by tile size, buffers reused as in `run_bayer`.
        for size in [128usize, 192, 256, 384, 512, 768] {
            let tile = extract_tile(&mosaic, w, h, &cfa, 64, 64, size, size);
            let mut buffers = BayerBuffers::default();
            let dense = (0..25)
                .map(|_| {
                    let started = std::time::Instant::now();
                    bayer_planes(&tile, &mut buffers);
                    std::hint::black_box(&buffers.planes);
                    started.elapsed().as_secs_f64() * 1e9 / (size * size) as f64
                })
                .fold(f64::MAX, f64::min);
            println!("tile {size}: {dense:.2} ns per output pixel (reused buffers)");
        }
    }

    /// The Bayer result does not depend on the tile size: tiles of 192 px
    /// (and others) give the 512 px tiles' every value, with image edges.
    #[test]
    fn bayer_tiles_of_any_size_give_the_same_result() {
        let mut state = 0x2545_f491u32;
        let mut noise = move || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 8) as f32 / (1u32 << 24) as f32
        };
        for colors in [[0u8, 1, 1, 2], [1, 2, 0, 1]] {
            let cfa = CfaPattern::new(2, 2, colors.to_vec()).unwrap();
            let (w, h) = (1031usize, 577usize);
            let mosaic: Vec<f32> = (0..w * h)
                .map(|i| match i % 37 {
                    0 => 1e3,
                    1 => 0.0,
                    _ => noise() * noise(),
                })
                .collect();
            let at = |size| run_bayer_tiles(&mosaic, w, h, &cfa, &|| false, size).unwrap();
            let reference = at(512);
            for size in [BAYER_TILE, 64, 100, 128] {
                let other = at(size);
                assert!(
                    reference
                        .iter()
                        .zip(&other)
                        .all(|(a, b)| a.map(f32::to_bits) == b.map(f32::to_bits)),
                    "{colors:?} tile {size}"
                );
            }
        }
    }

    #[test]
    fn flat_colour_is_reproduced_exactly_enough() {
        for cfa in [bayer(), xtrans()] {
            let (w, h) = (437, 301);
            let colour = [0.31, 0.52, 0.17];
            let mosaic = mosaic_of(w, h, &cfa, |_, _| colour);
            let rgb = demosaic(&mosaic, w, h, &cfa);
            for px in &rgb {
                for k in 0..3 {
                    assert!((px[k] - colour[k]).abs() < 1e-3, "{px:?}");
                }
            }
        }
    }

    /// A cancel raised during the demosaic stops it within the tiles and
    /// bands already started (a prefetch gives way to a slider drag).
    #[test]
    fn a_cancel_stops_the_demosaic_between_tiles() {
        use std::sync::atomic::AtomicUsize;
        for cfa in [bayer(), xtrans()] {
            // 32 tiles, more than the threads that may be in flight.
            let (w, h) = (8 * TILE, 4 * TILE);
            let mosaic = mosaic_of(w, h, &cfa, |y, x| {
                [
                    0.1 + (x % 13) as f32 * 0.03,
                    0.4,
                    0.2 + (y % 7) as f32 * 0.05,
                ]
            });
            let asked = AtomicUsize::new(0);
            // Wanted for the first two tiles only.
            let cancelled = || asked.fetch_add(1, Ordering::SeqCst) >= 2;
            assert_eq!(
                demosaic_unless(&mosaic, w, h, &cfa, &cancelled),
                Err(GivenUp::Cancelled)
            );
            // Tiles skip without asking once one was told to stop; those
            // asking meanwhile on other threads stop too.
            let asked = asked.load(Ordering::SeqCst);
            assert!(
                asked <= 2 + rayon::current_num_threads(),
                "asked {asked} times"
            );
        }
        let (w, h) = (64, 3 * 64);
        // Grain, so the smoothing has work to do.
        let mut rgb: Vec<[f32; 3]> = (0..w * h)
            .map(|i| [0.2, 0.3 + (i * 7919 % 101) as f32 * 1e-3, 0.4])
            .collect();
        let y: Vec<_> = rgb.iter().map(luma).collect();
        assert_eq!(
            smooth_fine_grain(&mut rgb, &y, w, h, &|| true),
            Err(Cancelled)
        );
    }

    #[test]
    fn smooth_gradient_has_small_error() {
        for cfa in [bayer(), xtrans()] {
            let (w, h) = (400, 260);
            let f = |y: usize, x: usize| {
                let t = x as f32 / w as f32;
                let s = y as f32 / h as f32;
                [0.2 + 0.5 * t, 0.3 + 0.3 * s, 0.6 - 0.4 * t * s]
            };
            let mosaic = mosaic_of(w, h, &cfa, f);
            let rgb = demosaic(&mosaic, w, h, &cfa);
            let mut worst = 0.0f32;
            for y in 0..h {
                for x in 0..w {
                    let want = f(y, x);
                    for k in 0..3 {
                        worst = worst.max((rgb[y * w + x][k] - want[k]).abs());
                    }
                }
            }
            assert!(worst < 0.01, "worst {worst}");
        }
    }
}
