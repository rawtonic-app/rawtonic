// Measurement probes only. All estimates in square-root camera units.
use super::{CfaPattern, decode, encode};
use rayon::prelude::*;

pub(super) fn probe() -> String {
    std::env::var("XTDOT").unwrap_or_default()
}

// Green measurements are the high-resolution luminance anchors. Compare
// only with actual green sites before interpolation. Precompute phase offsets.
pub(super) fn green(src: &[f32], w: usize, h: usize, cfa: &CfaPattern) -> Vec<f32> {
    let mut taps = vec![Vec::new(); 36];
    for (phase, offsets) in taps.iter_mut().enumerate() {
        let (y, x) = (phase as isize / 6, phase as isize % 6);
        if cfa.color(y, x) != 1 {
            continue;
        }
        for dy in -2..=2 {
            for dx in -2..=2 {
                if (dx != 0 || dy != 0) && cfa.color(y + dy, x + dx) == 1 {
                    offsets.push(dy * w as isize + dx);
                }
            }
        }
    }
    let mut out = src.to_vec();
    out.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        if y < 2 || y + 2 >= h {
            return;
        }
        for (x, p) in row.iter_mut().enumerate().take(w - 2).skip(2) {
            let offsets = &taps[y % 6 * 6 + x % 6];
            if offsets.is_empty() {
                continue;
            }
            let i = (y * w + x) as isize;
            let (mut sum, mut sq, mut hi) = (0., 0., 0f32);
            for d in offsets {
                let a = encode(src[(i + d) as usize]);
                sum += a;
                sq += a * a;
                hi = hi.max(a);
            }
            let n = offsets.len() as f32;
            let mean = sum / n;
            let sd = (sq / n - mean * mean).max(0.).sqrt();
            let v = encode(*p);
            let bound = hi.max(mean + 2.25 * sd);
            if v > bound && v < mean + 7. * sd {
                *p = decode(bound);
            }
        }
    });
    out
}

// Recenter only unsupported positive peaks. In b the guide is the mean
// of the eight neighbours, so an outlier cannot vote for itself.
pub(super) fn filter(
    mode: &str,
    y: &[f32],
    w: usize,
    i: usize,
    sigma: f32,
    normal: f32,
    spatial: &[f32; 9],
) -> f32 {
    let center = y[i];
    if center <= normal || i < 3 * w + 3 || i + 3 * w + 3 >= y.len() || i % w < 3 || i % w + 3 >= w
    {
        return normal;
    }
    let mut sum = 0.;
    let mut sq = 0.;
    let mut hi = 0f32;
    for j in 0..9 {
        if j == 4 {
            continue;
        }
        let v = y[i - w - 1 + j / 3 * w + j % 3];
        sum += v;
        sq += v * v;
        hi = hi.max(v);
    }
    let mean = sum / 8.;
    let excess = center - mean;
    if center <= hi || excess < 1.5 * sigma || excess > 8. * sigma {
        return normal;
    }
    if mode == "b" {
        let sd = (sq / 8. - mean * mean).max(0.).sqrt();
        if excess <= 2.25 * sd {
            return normal;
        }
        let mut acc = 0.;
        let mut total = 0.;
        for (j, s) in spatial.iter().enumerate() {
            let v = y[i - w - 1 + j / 3 * w + j % 3];
            let t = (v - mean) / (2. * sigma);
            let weight = s * (-0.5 * t * t).exp();
            total += weight;
            acc += weight * v;
        }
        return normal.min(acc / total);
    }
    // d: estimate the allowance without the central 3x3. A coherent
    // ridge has support inside it, a single sample does not.
    let mut outer = 0.;
    let mut power = 0.;
    for r in 0usize..7 {
        for c in 0usize..7 {
            if r.abs_diff(3).max(c.abs_diff(3)) < 2 {
                continue;
            }
            let v = y[i - 3 * w - 3 + r * w + c];
            outer += v;
            power += v * v;
        }
    }
    let base = outer / 40.;
    let sd = (power / 40. - base * base).max(0.).sqrt();
    let allowance = (1.35 * (hi - base)).max(2.1 * sd);
    normal.min(base + allowance)
}

// Deterministic artificial sky in the white-balanced mosaic. Half the field
// contains Gaussian stars; the other half contains short horizontal trails.
// Use an odd pitch coprime with six to sample all X-Trans phases.
pub(super) fn sky(w: usize, h: usize) -> Vec<f32> {
    let mut state = 17u32;
    let mut uniform = || {
        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        (state >> 8) as f32 / 16777216.
    };
    (0..w * h)
        .map(|i| {
            let x = i % w;
            let y = i / w;
            let dx = (x % 47) as f32 - 23.25;
            let dy = (y % 47) as f32 - 23.25;
            let dx = if y < h / 2 {
                dx
            } else {
                (dx.abs() - 9.).max(0.)
            };
            let spread = if x < w / 2 { 0.65 } else { 1.0 };
            let amplitude = [0.006, 0.012, 0.024, 0.048][(y / 47) % 4];
            let signal = 0.012 + amplitude * (-0.5 * (dx * dx + dy * dy) / (spread * spread)).exp();
            let noise = (0..12).map(|_| uniform()).sum::<f32>() - 6.;
            (signal + 0.018 * signal.sqrt() * noise).max(0.)
        })
        .collect()
}
