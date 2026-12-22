//! The two per-photo guards of tone version 30's Highlights/Shadows
//! correction (`highlights_shadows`, model H7; the guards of study HLSH5,
//! notes: benchmark-results/hlsh5-2026-12-20, `py/evalm.py` `combined_guard`).
//!
//! Both need no reference. On a proxy of the whole photo (the renderer's
//! 1200 px rendering of the edit with the correction off, with its default
//! L* `Z` and the correction `q` per pixel) [`guard_step`] finds the step
//! (0 … 1, continuous) up to which the correction, taken that many times,
//!
//! - **band guard:** draws no stronger bands beside edges than the edit
//!   itself: Halo90 (the photo gate's edge band measure, p90 over both
//!   sides of the default rendering's strongest edges of |change near −
//!   change far|, on sides that are flat in the default) of the corrected
//!   change from `Z` stays within [`BAND_GUARD`] L* of the edit's own;
//! - **spot guard:** leaves no spot: every connected area of at least
//!   [`SPOT_MIN_PX`] pixels where it moves the image at least
//!   [`SPOT_MOVE`] dE00 from the edit (smoothed σ 1.5 px as the gate) gains
//!   at most [`SPOT_GUARD`] (Lab) of contrast against an 8 px collar over
//!   the edit's own. Every spot the photo gate counts lies inside such an
//!   area, and its excess over both the edit and the reference is at most
//!   the one over the edit.
//!
//! The renderer runs it once per recipe state, never per preview frame,
//! and passes the step to the shader. The study sampled the edge points
//! with NumPy's generator; this samples them evenly in scan order, and
//! interpolates exactly where OpenCV's remap rounds to 1/32 px.

use crate::highlights_shadows::{Channels, apply_linear, lab_of_linear, to_lab};
use rayon::prelude::*;

/// Halo90 growth (L*) the band guard allows over the edit's own.
pub const BAND_GUARD: f32 = 0.3;
/// Extra collar contrast (Lab) the spot guard allows over the edit's own.
pub const SPOT_GUARD: f64 = 4.0;
/// dE00 from the edit from which a pixel counts as moved.
pub const SPOT_MOVE: f32 = 5.0;
/// Moved area (pixels) from which the spot guard counts all of its extra
/// contrast (from half of it a share, [`spot_weight`]).
pub const SPOT_MIN_PX: usize = 80;
/// The gate's spot smoothing σ (pixels).
pub const SPOT_SIGMA: f32 = 1.5;

const HALO_NEAR: [f32; 5] = [4.0, 5.0, 6.0, 7.0, 8.0];
const HALO_FAR: [f32; 5] = [16.0, 18.0, 20.0, 22.0, 24.0];
const HALO_EDGE_PCT: f32 = 95.0;
const HALO_SAMPLES: usize = 3000;
const HALO_FLAT_L: f32 = 6.0;
const HALO_MIN: usize = 50;
const HALO_BORDER: usize = 30;

/// The proxy the guards read: the edit rendered with the correction off
/// (sRGB, 0 … 1, as 16-bit values become), its default L* `z` and the
/// correction `q` (before its limits) per pixel, row by row.
#[derive(Debug, Clone, Default)]
pub struct GuardProxy {
    pub width: usize,
    pub height: usize,
    pub rgb: Vec<[f32; 3]>,
    pub z: Vec<f32>,
    pub q: Vec<f32>,
}

/// A single-channel float image.
struct Plane<'a> {
    w: usize,
    h: usize,
    v: &'a [f32],
}

/// OpenCV's BORDER_REFLECT_101 index.
fn reflect101(i: isize, n: usize) -> usize {
    let n = n as isize;
    if n == 1 {
        return 0;
    }
    let mut i = i;
    while i < 0 || i >= n {
        i = if i < 0 { -i } else { 2 * n - 2 - i };
    }
    i as usize
}

/// OpenCV's BORDER_REFLECT index.
fn reflect(i: isize, n: usize) -> usize {
    let n = n as isize;
    let mut i = i;
    while i < 0 || i >= n {
        i = if i < 0 { -i - 1 } else { 2 * n - 1 - i };
    }
    i as usize
}

/// `cv2.getGaussianKernel` of a float image's `GaussianBlur(…, (0, 0), σ)`.
fn gaussian_kernel(sigma: f32) -> Vec<f32> {
    let size = ((sigma * 4.0 * 2.0 + 1.0).round() as usize) | 1;
    let c = (size / 2) as f32;
    let mut k: Vec<f32> = (0..size)
        .map(|i| (-((i as f32 - c) * (i as f32 - c)) / (2.0 * sigma * sigma)).exp())
        .collect();
    let sum: f32 = k.iter().sum();
    k.iter_mut().for_each(|x| *x /= sum);
    k
}

/// A separable filter (`kx` along rows, `ky` along columns), border
/// reflected as OpenCV's default.
fn separable(p: &Plane, kx: &[f32], ky: &[f32]) -> Vec<f32> {
    let (w, h) = (p.w, p.h);
    let rx = (kx.len() / 2) as isize;
    let ry = (ky.len() / 2) as isize;
    let mut tmp = vec![0.0f32; w * h];
    tmp.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let src = &p.v[y * w..(y + 1) * w];
        for (x, out) in row.iter_mut().enumerate() {
            let mut acc = 0.0;
            for (j, k) in kx.iter().enumerate() {
                acc += k * src[reflect101(x as isize + j as isize - rx, w)];
            }
            *out = acc;
        }
    });
    let mut out = vec![0.0f32; w * h];
    out.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (j, k) in ky.iter().enumerate() {
            let sy = reflect101(y as isize + j as isize - ry, h);
            let src = &tmp[sy * w..(sy + 1) * w];
            for (o, s) in row.iter_mut().zip(src) {
                *o += k * s;
            }
        }
    });
    out
}

fn gaussian_blur(p: &Plane, sigma: f32) -> Vec<f32> {
    let k = gaussian_kernel(sigma);
    separable(p, &k, &k)
}

/// The value at `(x, y)` interpolated bilinearly, border reflected.
fn bilinear(p: &Plane, x: f32, y: f32) -> f32 {
    let x0 = x.floor();
    let y0 = y.floor();
    let fx = x - x0;
    let fy = y - y0;
    let at = |xi: isize, yi: isize| p.v[reflect(yi, p.h) * p.w + reflect(xi, p.w)];
    let (xi, yi) = (x0 as isize, y0 as isize);
    let top = at(xi, yi) * (1.0 - fx) + at(xi + 1, yi) * fx;
    let bottom = at(xi, yi + 1) * (1.0 - fx) + at(xi + 1, yi + 1) * fx;
    top * (1.0 - fy) + bottom * fy
}

/// NumPy's default (linear) percentile of `values`.
fn percentile(values: &mut [f32], pct: f32) -> f32 {
    let rank = pct / 100.0 * (values.len() - 1) as f32;
    let lo = rank.floor() as usize;
    let t = rank - lo as f32;
    // The values at ranks `lo` and `lo + 1` of the sorted values, without
    // sorting them all.
    let (_, &mut at_lo, above) = values.select_nth_unstable_by(lo, f32::total_cmp);
    let at_hi = above
        .iter()
        .copied()
        .min_by(f32::total_cmp)
        .unwrap_or(at_lo);
    at_lo + (at_hi - at_lo) * t
}

/// Edge points of a default L* image with their unit normals (the photo
/// gate's `edge_profiles`): the top 5 % of the gradient of L* blurred 1 px,
/// 30 px from the border, at most [`HALO_SAMPLES`] taken evenly.
struct Profiles {
    points: Vec<(f32, f32, f32, f32)>,
}

fn edge_profiles(z: &Plane, k: f32) -> Option<Profiles> {
    let (w, h) = (z.w, z.h);
    let border = (HALO_BORDER as f32 * k).round() as usize;
    if w <= 2 * border || h <= 2 * border {
        return None;
    }
    let blurred = gaussian_blur(z, k.max(0.5));
    let b = Plane { w, h, v: &blurred };
    let gx = separable(&b, &[-1.0, 0.0, 1.0], &[1.0, 2.0, 1.0]);
    let gy = separable(&b, &[1.0, 2.0, 1.0], &[-1.0, 0.0, 1.0]);
    let grad = |i: usize| (gx[i] / 8.0, gy[i] / 8.0);
    let mut inner = Vec::with_capacity((w - 2 * border) * (h - 2 * border));
    for y in border..h - border {
        for x in border..w - border {
            let (dx, dy) = grad(y * w + x);
            inner.push(dx.hypot(dy));
        }
    }
    if inner.len() < 100 {
        return None;
    }
    let mags = inner.clone();
    let threshold = percentile(&mut inner, HALO_EDGE_PCT);
    let iw = w - 2 * border;
    let edges: Vec<usize> = mags
        .iter()
        .enumerate()
        .filter(|&(_, &m)| m >= threshold && m > 0.0)
        .map(|(i, _)| i)
        .collect();
    let picks: Vec<usize> = if edges.len() > HALO_SAMPLES {
        (0..HALO_SAMPLES)
            .map(|k| edges[(2 * k + 1) * edges.len() / (2 * HALO_SAMPLES)])
            .collect()
    } else {
        edges
    };
    let points = picks
        .into_iter()
        .map(|i| {
            let (x, y) = (i % iw + border, i / iw + border);
            let (dx, dy) = grad(y * w + x);
            let m = mags[i];
            (x as f32, y as f32, dx / m, dy / m)
        })
        .collect();
    Some(Profiles { points })
}

fn along(p: &Plane, pt: (f32, f32, f32, f32), ds: &[f32; 5], sign: f32) -> f32 {
    let (x, y, nx, ny) = pt;
    ds.iter()
        .map(|d| bilinear(p, x + sign * d * nx, y + sign * d * ny))
        .sum::<f32>()
        / ds.len() as f32
}

/// Halo90 of the change `dl` from the default `z` (the photo gate's
/// `halo90`): p90 over both sides of every edge of |change near (4–8 px) −
/// change far (16–24 px)|, only on sides flat in the default. `None` with
/// fewer than [`HALO_MIN`] flat sides.
fn halo90(prof: &Profiles, z: &Plane, dl: &Plane, k: f32) -> Option<f32> {
    let near = HALO_NEAR.map(|d| d * k);
    let far = HALO_FAR.map(|d| d * k);
    let mut vals = Vec::with_capacity(prof.points.len() * 2);
    for sign in [1.0, -1.0] {
        for &pt in &prof.points {
            let flat = (along(z, pt, &near, sign) - along(z, pt, &far, sign)).abs()
                < HALO_FLAT_L;
            if flat {
                vals.push((along(dl, pt, &near, sign) - along(dl, pt, &far, sign)).abs());
            }
        }
    }
    (vals.len() >= HALO_MIN).then(|| percentile(&mut vals, 90.0))
}

/// CIEDE2000 (the photo gate's `de2000`).
pub fn de2000(l1: [f32; 3], l2: [f32; 3]) -> f32 {
    let [lum1, a1, b1] = l1;
    let [lum2, a2, b2] = l2;
    let c1 = a1.hypot(b1);
    let c2 = a2.hypot(b2);
    let cb = (c1 + c2) / 2.0;
    let cb7 = cb.powi(7);
    let g = 0.5 * (1.0 - (cb7 / (cb7 + 25f32.powi(7))).sqrt());
    let a1p = (1.0 + g) * a1;
    let a2p = (1.0 + g) * a2;
    let c1p = a1p.hypot(b1);
    let c2p = a2p.hypot(b2);
    let hue = |b: f32, a: f32| b.atan2(a).to_degrees().rem_euclid(360.0);
    let h1p = hue(b1, a1p);
    let h2p = hue(b2, a2p);
    let dlp = lum2 - lum1;
    let dcp = c2p - c1p;
    let mut dh = h2p - h1p;
    if dh > 180.0 {
        dh -= 360.0;
    } else if dh < -180.0 {
        dh += 360.0;
    }
    if c1p * c2p == 0.0 {
        dh = 0.0;
    }
    let dhp = 2.0 * (c1p * c2p).sqrt() * (dh / 2.0).to_radians().sin();
    let lbp = (lum1 + lum2) / 2.0;
    let cbp = (c1p + c2p) / 2.0;
    let hs = h1p + h2p;
    let hbp = if c1p * c2p == 0.0 {
        hs
    } else if (h1p - h2p).abs() > 180.0 {
        if hs < 360.0 {
            (hs + 360.0) / 2.0
        } else {
            (hs - 360.0) / 2.0
        }
    } else {
        hs / 2.0
    };
    let t = 1.0 - 0.17 * (hbp - 30.0).to_radians().cos()
        + 0.24 * (2.0 * hbp).to_radians().cos()
        + 0.32 * (3.0 * hbp + 6.0).to_radians().cos()
        - 0.20 * (4.0 * hbp - 63.0).to_radians().cos();
    let dth = 30.0 * (-((hbp - 275.0) / 25.0).powi(2)).exp();
    let cbp7 = cbp.powi(7);
    let rc = 2.0 * (cbp7 / (cbp7 + 25f32.powi(7))).sqrt();
    let sl = 1.0 + 0.015 * (lbp - 50.0).powi(2) / (20.0 + (lbp - 50.0).powi(2)).sqrt();
    let sc = 1.0 + 0.045 * cbp;
    let sh = 1.0 + 0.015 * cbp * t;
    let rt = -(2.0 * dth).to_radians().sin() * rc;
    ((dlp / sl).powi(2) + (dcp / sc).powi(2) + (dhp / sh).powi(2) + rt * (dcp / sc) * (dhp / sh))
        .sqrt()
}

/// The share of a moved area's extra contrast the spot guard counts: all
/// from [`SPOT_MIN_PX`] pixels, rising evenly from half of it (HLSH7), so
/// an area that grows past the size by a pixel does not make the guard
/// step jump.
fn spot_weight(n: usize, k: f32) -> f64 {
    let half = SPOT_MIN_PX as f64 / 2.0 * f64::from(k * k);
    ((n as f64 - half) / half).clamp(0.0, 1.0)
}

/// The pixels within 8 px (a 17 × 17 square) of any set pixel of the
/// `cw` × `ch` mask, inside it: a separable dilation as running counts.
fn dilate8(inside: &[bool], cw: usize, ch: usize) -> Vec<bool> {
    dilate(inside, cw, ch, 8)
}

fn dilate(inside: &[bool], cw: usize, ch: usize, r: usize) -> Vec<bool> {
    let mut rows = vec![false; cw * ch];
    for y in 0..ch {
        let line = &inside[y * cw..(y + 1) * cw];
        let mut count = line[..r.min(cw)].iter().filter(|&&v| v).count();
        for x in 0..cw {
            if x + r < cw && line[x + r] {
                count += 1;
            }
            if x > r && line[x - r - 1] {
                count -= 1;
            }
            rows[y * cw + x] = count > 0;
        }
    }
    let mut near = vec![false; cw * ch];
    let mut counts = vec![0u32; cw];
    for yy in 0..r.min(ch) {
        for (c, &r) in counts.iter_mut().zip(&rows[yy * cw..(yy + 1) * cw]) {
            *c += u32::from(r);
        }
    }
    for y in 0..ch {
        if y + r < ch {
            for (c, &r) in counts.iter_mut().zip(&rows[(y + r) * cw..(y + r + 1) * cw]) {
                *c += u32::from(r);
            }
        }
        if y > r {
            for (c, &r) in counts.iter_mut().zip(&rows[(y - r - 1) * cw..(y - r) * cw]) {
                *c -= u32::from(r);
            }
        }
        for (n, &c) in near[y * cw..(y + 1) * cw].iter_mut().zip(&counts) {
            *n = c > 0;
        }
    }
    near
}

/// The largest extra collar contrast (Lab) over the edit of any area the
/// correction moved (the study's `free_spots`, each weighted by
/// [`spot_weight`]; `de` the dE00 of `new` from `base` per pixel); 0 when
/// there is none.
fn worst_spot(
    w: usize,
    h: usize,
    base: &[[f32; 3]],
    new: &[[f32; 3]],
    de: &[f32],
    k: f32,
) -> f64 {
    let r = ((8.0 * k).round() as usize).max(1);
    let d = gaussian_blur(&Plane { w, h, v: de }, SPOT_SIGMA * k);
    let moved: Vec<bool> = d.iter().map(|&v| v >= SPOT_MOVE).collect();
    if !moved.iter().any(|&m| m) {
        return 0.0;
    }
    // 8-connected areas.
    let mut label = vec![0u32; w * h];
    let mut areas: Vec<(usize, usize, usize, usize, usize)> = Vec::new();
    let mut stack = Vec::new();
    for start in 0..w * h {
        if !moved[start] || label[start] != 0 {
            continue;
        }
        let id = areas.len() as u32 + 1;
        let (mut x0, mut y0, mut x1, mut y1, mut n) = (w, h, 0, 0, 0usize);
        label[start] = id;
        stack.push(start);
        while let Some(i) = stack.pop() {
            let (x, y) = (i % w, i / w);
            n += 1;
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
            for dy in -1isize..=1 {
                for dx in -1isize..=1 {
                    let (nx, ny) = (x as isize + dx, y as isize + dy);
                    if nx < 0 || ny < 0 || nx >= w as isize || ny >= h as isize {
                        continue;
                    }
                    let j = ny as usize * w + nx as usize;
                    if moved[j] && label[j] == 0 {
                        label[j] = id;
                        stack.push(j);
                    }
                }
            }
        }
        areas.push((x0, y0, x1, y1, n));
    }
    areas
        .par_iter()
        .enumerate()
        .filter(|(_, a)| a.4 as f32 > SPOT_MIN_PX as f32 * k * k / 2.0)
        .map(|(idx, &(ax0, ay0, ax1, ay1, n))| {
            let id = idx as u32 + 1;
            let (cx0, cy0) = (ax0.saturating_sub(r + 1), ay0.saturating_sub(r + 1));
            let (cx1, cy1) = ((ax1 + r + 2).min(w), (ay1 + r + 2).min(h));
            let (cw, ch) = (cx1 - cx0, cy1 - cy0);
            let inside: Vec<bool> = (0..cw * ch)
                .map(|i| label[(cy0 + i / cw) * w + cx0 + i % cw] == id)
                .collect();
            // The collar: within 8 px (a 17 × 17 square) of the area.
            let near = dilate(&inside, cw, ch, r);
            let mut sums = [[0.0f64; 3]; 4];
            let (mut n_in, mut n_collar) = (0usize, 0usize);
            for y in 0..ch {
                for x in 0..cw {
                    let i = (cy0 + y) * w + cx0 + x;
                    let (idx, count) = if inside[y * cw + x] {
                        (0, &mut n_in)
                    } else if near[y * cw + x] {
                        (2, &mut n_collar)
                    } else {
                        continue;
                    };
                    *count += 1;
                    for c in 0..3 {
                        sums[idx][c] += f64::from(new[i][c]);
                        sums[idx + 1][c] += f64::from(base[i][c]);
                    }
                }
            }
            if n_collar == 0 {
                return 0.0;
            }
            let contrast = |area: &[f64; 3], collar: &[f64; 3]| {
                (0..3)
                    .map(|c| (area[c] / n_in as f64 - collar[c] / n_collar as f64).powi(2))
                    .sum::<f64>()
                    .sqrt()
            };
            (contrast(&sums[0], &sums[2]) - contrast(&sums[1], &sums[3])) * spot_weight(n, k)
        })
        .reduce(|| 0.0, f64::max)
        .max(0.0)
}

/// Steps of the search for the margin's zero (regula falsi, Illinois
/// variant) before the guard step is interpolated.
pub const GUARD_SEARCH_STEPS: usize = 2;

/// The guard step of `proxy` (1 when the correction does nothing or keeps
/// both guards at full strength): where the correction, taken that many
/// times, just keeps both guards. Each guard's excess over its limit, as a
/// share of the limit, gives a margin (≤ 0: kept); from the interval
/// between step 0 (margin −1) and 1, [`GUARD_SEARCH_STEPS`] steps of regula
/// falsi narrow it around the margin's zero, and the step is taken where the
/// margin, linear between the last steps that keep and break the guards,
/// reaches it (if it keeps them there; else once more from the narrower
/// interval, then the last step that kept them): a guard step takes five
/// margins at most (the guard's cost per edit). The study took the largest
/// of eight fixed steps (1, 0.85 … 0.1, 0): a small change of the photo's
/// measures could move that a whole step, and the photo gate's series rule
/// saw renders of one photo jump by up to 3 L* (HLSH7). This search follows
/// the margins more closely, but the step is not continuous: an area counts
/// as a spot only from a move of 5 dE00, so the margin jumps where one first
/// counts, and there the search can fall back to an earlier step. Nearby
/// Exposure values can then get steps apart (study emulation of the series
/// rule, 82 photos: 12 jumps over 0.10 L*, the largest 1.95 → 3.24 L*; the
/// photo gate's series column passes; notes:
/// benchmark-results/hlsh9-2026-12-21).
pub fn guard_step(proxy: &GuardProxy) -> f32 {
    guard_search(proxy, 1.0).step
}

/// TONEROOT1 study: the search with every pixel measure times `k` and
/// what it saw.
#[derive(Debug, Clone, Copy, Default)]
pub struct GuardSearch {
    pub step: f32,
    /// Spot contrast (Lab) and Halo90 growth (L*) at full strength.
    pub full_spot: f64,
    pub full_halo: f64,
    pub margins: usize,
}

pub fn guard_search(proxy: &GuardProxy, k: f32) -> GuardSearch {
    let seen = std::cell::Cell::new(GuardSearch::default());
    let step = guard_step_seen(proxy, k, &seen);
    GuardSearch { step, ..seen.get() }
}

fn guard_step_seen(proxy: &GuardProxy, k: f32, seen: &std::cell::Cell<GuardSearch>) -> f32 {
    let (w, h) = (proxy.width, proxy.height);
    let n = w * h;
    if n == 0 || proxy.rgb.len() != n || proxy.z.len() != n || proxy.q.len() != n {
        return 1.0;
    }
    let lab: Vec<[f32; 3]> = proxy.rgb.par_iter().map(|&c| to_lab(c)).collect();
    let channels: Vec<Channels> = proxy.rgb.par_iter().map(|&c| Channels::of(c)).collect();
    let z = Plane { w, h, v: &proxy.z };
    let prof = edge_profiles(&z, k);
    let change = |l: &[[f32; 3]]| -> Vec<f32> {
        l.par_iter()
            .zip(proxy.z.par_iter())
            .map(|(c, z)| c[0] - z)
            .collect()
    };
    let h0 = prof.as_ref().and_then(|p| {
        let dl = change(&lab);
        halo90(p, &z, &Plane { w, h, v: &dl }, k)
    });
    // The margin of the correction taken `step` times, or `None` when it
    // changes nothing.
    let margin = |step: f32| -> Option<f64> {
        // One pass per pixel: the corrected colour's Lab and its dE00 from
        // the edit (0 where it stays).
        let moved: Vec<([f32; 3], f32, bool)> = channels
            .par_iter()
            .zip(lab.par_iter())
            .zip(proxy.q.par_iter())
            .map(|((px, &l), &q)| match apply_linear(px, l, step * q) {
                None => (l, 0.0, false),
                Some(out) => {
                    let o = lab_of_linear(out);
                    (o, de2000(o, l), true)
                }
            })
            .collect();
        if !moved.par_iter().any(|m| m.2) {
            return None;
        }
        let (out_lab, de): (Vec<[f32; 3]>, Vec<f32>) =
            moved.into_par_iter().map(|(o, d, _)| (o, d)).unzip();
        let spot = worst_spot(w, h, &lab, &out_lab, &de, k);
        let mut growth = 0.0;
        let mut m = (spot - SPOT_GUARD) / SPOT_GUARD;
        if let (Some(p), Some(h0)) = (&prof, h0) {
            let dl = change(&out_lab);
            if let Some(halo) = halo90(p, &z, &Plane { w, h, v: &dl }, k) {
                growth = f64::from(halo - h0);
                m = m.max(f64::from((halo - h0 - BAND_GUARD) / BAND_GUARD));
            }
        }
        let mut now = seen.get();
        if now.margins == 0 {
            (now.full_spot, now.full_halo) = (spot, growth);
        }
        now.margins += 1;
        seen.set(now);
        Some(m)
    };
    let full = match margin(1.0) {
        None => return 1.0,
        Some(m) if m <= 0.0 => return 1.0,
        Some(m) => m,
    };
    // At step 0 the correction is off: no spot, the edit's own bands.
    let (mut lo, mut m_lo) = (0.0f32, -1.0f64);
    let (mut hi, mut m_hi) = (1.0f32, full);
    let estimate = |lo: f32, m_lo: f64, hi: f32, m_hi: f64| -> f32 {
        lo + (hi - lo) * (-m_lo / (m_hi - m_lo)).clamp(0.0, 1.0) as f32
    };
    // The side the last step replaced (Illinois: an end kept twice counts
    // half its margin, so the interval shrinks from both sides).
    let mut last = 0i8;
    for round in 0.. {
        let s = estimate(lo, m_lo, hi, m_hi);
        if s <= lo || s >= hi {
            return lo;
        }
        let m = margin(s).unwrap_or(-1.0);
        if m <= 0.0 {
            // After the search an estimate that keeps the guards stands.
            if round >= GUARD_SEARCH_STEPS {
                return s;
            }
            (lo, m_lo) = (s, m);
            if last < 0 {
                m_hi *= 0.5;
            }
            last = -1;
        } else {
            // One that breaks them narrows the interval once more; where
            // an area first counts as moved the margin jumps (its contrast
            // starts near its move, above the limit), and there the last
            // step that kept the guards stands.
            if round > GUARD_SEARCH_STEPS {
                return lo;
            }
            (hi, m_hi) = (s, m);
            if last > 0 {
                m_lo *= 0.5;
            }
            last = 1;
        }
    }
    lo
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::highlights_shadows::apply;

    #[test]
    fn the_kernels_match_opencv() {
        // getGaussianKernel(13, 1.5) and (9, 1.0) as GaussianBlur's σ picks them.
        assert_eq!(gaussian_kernel(1.5).len(), 13);
        assert_eq!(gaussian_kernel(1.0).len(), 9);
        let k = gaussian_kernel(1.0);
        assert!((k.iter().sum::<f32>() - 1.0).abs() < 1e-6);
        assert!((k[4] - 0.398_942_3 / 0.999_93).abs() < 2e-3);
        assert_eq!(reflect101(-1, 5), 1);
        assert_eq!(reflect101(5, 5), 3);
        assert_eq!(reflect(-1, 5), 0);
        assert_eq!(reflect(5, 5), 4);
    }

    #[test]
    fn percentile_interpolates_as_numpy() {
        let mut v = vec![4.0, 1.0, 3.0, 2.0];
        assert!((percentile(&mut v, 90.0) - 3.7).abs() < 1e-6);
        // As the sorted values give it, without sorting them all.
        let values: Vec<f32> = (0..1001u32)
            .map(|i| ((i * 7919) % 1009) as f32 * 0.25)
            .collect();
        let mut sorted = values.clone();
        sorted.sort_unstable_by(f32::total_cmp);
        for pct in [0.0, 37.5, 90.0, 95.0, 100.0] {
            let rank = pct / 100.0 * (sorted.len() - 1) as f32;
            let lo = rank.floor() as usize;
            let hi = (lo + 1).min(sorted.len() - 1);
            let want = sorted[lo] + (sorted[hi] - sorted[lo]) * (rank - lo as f32);
            assert_eq!(percentile(&mut values.clone(), pct), want, "{pct}");
        }
    }

    #[test]
    fn de2000_matches_the_reference_pairs() {
        // Sharma, Wu, Dalal (2005), pairs 1 and 17.
        let d = de2000([50.0, 2.6772, -79.7751], [50.0, 0.0, -82.7485]);
        assert!((d - 2.0425).abs() < 1e-3, "{d}");
        let d = de2000([50.0, 2.5, 0.0], [73.0, 25.0, -18.0]);
        assert!((d - 27.1492).abs() < 1e-3, "{d}");
    }

    fn proxy(w: usize, h: usize, rgb: impl Fn(usize, usize) -> [f32; 3], q: f32) -> GuardProxy {
        let mut p = GuardProxy {
            width: w,
            height: h,
            ..Default::default()
        };
        for y in 0..h {
            for x in 0..w {
                let c = rgb(x, y);
                p.z.push(to_lab(c)[0]);
                p.rgb.push(c);
                p.q.push(q);
            }
        }
        p
    }

    #[test]
    fn the_collar_dilation_is_the_17_px_square() {
        let (cw, ch) = (61usize, 37usize);
        let mut seed = 3u32;
        for density in [0.002f32, 0.02, 0.2] {
            let inside: Vec<bool> = (0..cw * ch)
                .map(|_| {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    ((seed >> 8) as f32 / (1u32 << 24) as f32) < density
                })
                .collect();
            let near = dilate8(&inside, cw, ch);
            for y in 0..ch {
                for x in 0..cw {
                    let want = (y.saturating_sub(8)..(y + 9).min(ch)).any(|yy| {
                        (x.saturating_sub(8)..(x + 9).min(cw)).any(|xx| inside[yy * cw + xx])
                    });
                    assert_eq!(near[y * cw + x], want, "{x} {y} {density}");
                }
            }
        }
    }

    #[test]
    fn a_smooth_correction_keeps_full_strength() {
        // A gentle ramp darkened by 3 L*: no spot (moves < 5 dE00), no band.
        let p = proxy(200, 160, |x, _| [0.2 + 0.003 * x as f32; 3], -3.0);
        assert_eq!(guard_step(&p), 1.0);
        // No correction: nothing to guard.
        let p = proxy(200, 160, |x, _| [0.2 + 0.003 * x as f32; 3], 0.0);
        assert_eq!(guard_step(&p), 1.0);
    }

    #[test]
    fn a_correction_that_makes_a_spot_is_scaled_down() {
        // A flat grey field (no edges for the band guard): the correction
        // brightens a 20 × 20 patch of it by 20 L*, which adds about that
        // much collar contrast; the guard takes the step that keeps it
        // within 4 Lab (or moves it less than 5 dE00).
        let mut p = proxy(160, 160, |_, _| [0.3; 3], 0.0);
        for y in 70..90 {
            for x in 70..90 {
                p.q[y * 160 + x] = 20.0;
            }
        }
        let step = guard_step(&p);
        assert!(step < 1.0 && step > 0.0, "{step}");
        // The patch's move stays below a spot (5 dE00), within 1/32 step.
        let grey = [0.3f32; 3];
        let base = to_lab(grey);
        let moved = |s: f32| de2000(base, to_lab(apply(grey, base, s * 20.0)));
        assert!(moved(step) < SPOT_MOVE, "{step}");
        assert!(moved(step + 1.0 / 32.0) >= SPOT_MOVE - 0.5, "{step}");
    }

    #[test]
    fn the_guard_step_follows_the_correction_without_jumps() {
        // A band beside an edge that grows with the correction: the step
        // keeps Halo90's growth at the limit, so a slightly stronger
        // correction gets a slightly smaller step, never a whole step less.
        let w = 200;
        let make = |q: f32| {
            let mut p = proxy(
                w,
                160,
                |x, _| if x < 100 { [0.2; 3] } else { [0.7; 3] },
                0.0,
            );
            for y in 0..160 {
                for x in 103..110 {
                    p.q[y * w + x] = q;
                }
            }
            p
        };
        let steps: Vec<f32> = [-4.0f32, -4.1, -4.2, -4.3]
            .iter()
            .map(|&q| guard_step(&make(q)))
            .collect();
        assert!(steps.iter().all(|&s| s > 0.0 && s < 1.0), "{steps:?}");
        for pair in steps.windows(2) {
            assert!(
                pair[1] <= pair[0] + 1e-3 && pair[0] - pair[1] < 0.05,
                "{steps:?}"
            );
        }
    }

    #[test]
    fn a_correction_that_draws_bands_beside_edges_is_scaled_down() {
        // A vertical edge; the correction darkens a 6 px band right beside
        // it on its flat bright side (an edge halo), too thin and too weak
        // per pixel for the spot guard but plain to Halo90.
        let w = 200;
        let mut p = proxy(
            w,
            160,
            |x, _| if x < 100 { [0.2; 3] } else { [0.7; 3] },
            0.0,
        );
        for y in 0..160 {
            for x in 103..110 {
                p.q[y * w + x] = -4.5;
            }
        }
        let step = guard_step(&p);
        assert!(step < 1.0, "{step}");
    }
}
