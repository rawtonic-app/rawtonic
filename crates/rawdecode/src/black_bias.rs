// SPDX-License-Identifier: AGPL-3.0-or-later
//! Unbiased blacks in noisy shadows.
//!
//! Two biases lift and tint the shadows of high-ISO photos (notes:
//! benchmark-results/hc-highlight-clip-2026-10-30/):
//! - the mosaic is clipped at black before it is demosaiced (rawler's
//!   `apply_scaling`): read noise around black loses its negative half, so a
//!   dark area's mean rises by up to 0.4 of the noise, by a different amount
//!   per colour after white balance;
//! - the demosaic interpolates in square-root encoding (demosaic.rs), and the
//!   square of an average of noisy roots is below the average of the
//!   samples, so interpolated colours come out low where the noise is large
//!   against the signal.
//!
//! `ShadowMeans` records, before the clip, the signed mean and spread of each
//! CFA colour's samples per block of the mosaic; `restore` then scales each
//! demosaiced channel so its mean over a window of blocks matches the
//! samples' signed mean (never below zero), fully where the window's signal
//! is within `FULL_SNR` of its spread and not at all from `NO_SNR` on. Where
//! the signal stands clear of the noise neither bias is measurable and the
//! pixels keep their values exactly.
//!
//! `masked_black` reads the black level from the sensor's masked (optical
//! black) border where the camera has one: the levels some decoders take
//! from the maker notes are off by up to 15 levels per colour at high ISO
//! (EOS 7D at ISO 12800: 2032-2061 for a border, and Adobe's level, of 2047).

use rayon::prelude::*;

/// How the decode treats the black level (the recipe's `renderVersion`
/// decides it, image_loader.rs `decode_variant`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BlackLevels {
    /// The decoder's black, the mosaic clipped at it (before `renderVersion` 8).
    #[default]
    Clipped,
    /// The masked border's black where it differs, and the shadows' means
    /// restored after the demosaic (`masked_black`, `ShadowMeans`).
    Unbiased,
    /// As `Unbiased`, with the border's black taken already when the
    /// decoder's levels spread over the 2 × 2 positions more than
    /// `BORDER_NOISE` levels beyond the border's own spread (`renderVersion`
    /// 11).
    UnbiasedBorder,
    /// As `UnbiasedBorder`, with the shadows' means restored over
    /// `WIDE_RADIUS` blocks around each block instead of one (`renderVersion`
    /// 26).
    UnbiasedWide,
}

impl BlackLevels {
    /// Whether the shadows' means are restored and the masked border can
    /// replace the decoder's black.
    pub fn unbiased(self) -> bool {
        self != Self::Clipped
    }

    /// How many levels the decoder's spread over the 2 × 2 positions may
    /// exceed the masked border's before the border's levels are used; None
    /// when the decoder's levels are kept.
    pub fn border_margin(self) -> Option<f32> {
        match self {
            Self::Clipped => None,
            Self::Unbiased => Some(8.0),
            Self::UnbiasedBorder | Self::UnbiasedWide => Some(BORDER_NOISE),
        }
    }

    /// How many blocks around a block its shadow means are restored over
    /// (`ShadowMeans::restore`).
    pub fn restore_radius(self) -> usize {
        match self {
            Self::UnbiasedWide => WIDE_RADIUS,
            _ => 1,
        }
    }
}

/// Blocks around a block over which `BlackLevels::UnbiasedWide` restores the
/// shadows' means (13 × 13 blocks, 156 photosites). Near black at very high
/// ISO the signed mean of one colour over 3 × 3 blocks is mostly noise (Sony
/// A7C at ISO 204800: blue's mean 0.05 of its spread, its standard error
/// over 324 samples 0.055): each block's gain swung between 0 and several
/// times the mean, independently per colour, and the restored shadows broke
/// into red, green and blue patches 10-40 pixels across that the colour
/// noise reduction spread further. Over 13 × 13 blocks the error is a
/// quarter as large and its patches lie far beyond the colour noise
/// reduction's reach. Notes: benchmark-results/blkb1-2026-11-29/.
pub const WIDE_RADIUS: usize = 6;
/// A wider window's blocks count when their 3 × 3 window's demosaiced
/// brightness lies within this factor of the block's own (either way): most
/// of a lit subject beside deep shadow stays out (on the test chart, 100
/// times brighter, the rims are smaller than with 3 × 3 windows), the noise
/// of a flat shadow's brightness (a few percent) never does. Blocks at an
/// edge whose smoothed means lie within the factor can still pool across.
const SIMILAR: f64 = 2.0;

/// The masked border's level per 2 × 2 position is a few levels uncertain
/// (column banding). A decoder whose levels spread more than this beyond
/// the border's records per-position offsets the photosites do not have:
/// the two greens of a quad see the same light, and on the EOS 500D at
/// ISO 3200 (maker notes 1020/1027 for its greens, border 1024.5/1023.7)
/// they are 7.5 levels apart at zero signal with the maker notes' levels
/// and 0.4 with the border's. Every measured Canon CR2 with a border (127
/// raw.pixls.us and RawNIND files) whose spreads differ by more than 3 levels (EOS 500D and 7D at ISO 3200, EOS M
/// and 550D at ISO 1600: 3.7-5.9 levels) gets closer greens from the
/// border; below that the two cannot be told apart (EOS 7D at ISO 1250,
/// 2.4 levels, keeps the decoder's). Notes:
/// benchmark-results/cb-channel-black-2026-11-01/.
pub const BORDER_NOISE: f32 = 3.0;

/// The gains above and below a pixel, interpolated along its row (None:
/// all 1, the pixel stays).
type GainSpan = Option<([f32; 3], [f32; 3])>;

/// Block side in photosites: a whole number of 2 × 2 and 6 × 6 periods.
pub const BLOCK: usize = 12;
/// Signal-to-noise ratios (per sample, from the photo's noise model) between
/// which the correction fades out.
const FULL_SNR: f64 = 4.0;
const NO_SNR: f64 = 8.0;
/// Largest gain applied to a channel.
const MAX_GAIN: f64 = 4.0;

/// Per block of the mosaic (`BLOCK` × `BLOCK`, from the origin of the area
/// measured) and CFA colour: count and sum of the signed samples, and count
/// and sum of the squared differences of same-colour samples at most
/// `NEIGHBOUR` columns apart (their noise, plus texture and edges where the
/// block has them), in the units `measure` was given.
#[derive(Clone, Debug)]
pub struct ShadowMeans {
    blocks_x: usize,
    blocks_y: usize,
    stats: Vec<[[f64; 4]; 3]>,
}

/// Same-colour samples up to this many columns apart count as neighbours
/// (2 on Bayer, 1 to 3 on X-Trans).
const NEIGHBOUR: usize = 3;
/// The noise of a brightness is the `NOISE_QUANTILE` of the blocks' noise
/// estimates at it: texture and edges only raise a block's estimate.
const NOISE_QUANTILE: f64 = 0.25;

impl ShadowMeans {
    /// `sample(row, col)` (rows and columns of the area, signed, black at 0)
    /// and `color(row, col)` (0, 1, 2) over an area of `width` × `height`.
    pub fn measure(
        width: usize,
        height: usize,
        sample: impl Fn(usize, usize) -> f32 + Sync,
        color: impl Fn(usize, usize) -> usize + Sync,
    ) -> Self {
        let blocks_x = width.div_ceil(BLOCK);
        let blocks_y = height.div_ceil(BLOCK);
        let stats = (0..blocks_y)
            .into_par_iter()
            .flat_map_iter(|by| {
                let mut row = vec![[[0.0f64; 4]; 3]; blocks_x];
                for r in by * BLOCK..((by + 1) * BLOCK).min(height) {
                    let mut last: [Option<(usize, f64)>; 3] = [None; 3];
                    for c in 0..width {
                        let v = sample(r, c) as f64;
                        let k = color(r, c);
                        let s = &mut row[c / BLOCK][k];
                        s[0] += 1.0;
                        s[1] += v;
                        if let Some((at, prev)) = last[k]
                            && c - at <= NEIGHBOUR
                        {
                            s[2] += 1.0;
                            s[3] += (v - prev) * (v - prev);
                        }
                        last[k] = Some((c, v));
                    }
                }
                row
            })
            .collect();
        Self {
            blocks_x,
            blocks_y,
            stats,
        }
    }

    /// Scales the channels of `rgb` (the demosaiced area, `width` × `height`,
    /// the measured units times `scale` per channel) so that their means
    /// over the `radius` blocks around each block (1: 3 × 3 blocks) match
    /// the samples' (see the module notes). Returns the number of pixels
    /// changed.
    pub fn restore(
        &self,
        rgb: &mut [[f32; 3]],
        width: usize,
        scale: [f32; 3],
        radius: usize,
    ) -> usize {
        let height = rgb.len() / width;
        if self.blocks_x != width.div_ceil(BLOCK) || self.blocks_y != height.div_ceil(BLOCK) {
            return 0;
        }
        let (bx_n, by_n) = (self.blocks_x, self.blocks_y);
        // Sums of the demosaiced channels per block.
        let out: Vec<[f64; 3]> = (0..by_n)
            .into_par_iter()
            .flat_map_iter(|by| {
                let mut row = vec![[0.0f64; 3]; bx_n];
                for r in by * BLOCK..((by + 1) * BLOCK).min(height) {
                    for (c, p) in rgb[r * width..(r + 1) * width].iter().enumerate() {
                        let s = &mut row[c / BLOCK];
                        for k in 0..3 {
                            s[k] += p[k] as f64;
                        }
                    }
                }
                row
            })
            .collect();
        let pixels = |bx: usize, by: usize| {
            let w = (BLOCK).min(width - bx * BLOCK);
            let h = (BLOCK).min(height - by * BLOCK);
            (w * h) as f64
        };
        let noise = [0, 1, 2].map(|k| self.noise_model(k));
        // A wider window pools only blocks of about the brightness of the
        // block's own 3 × 3 window (`SIMILAR`), which keeps most of a lit
        // subject beside deep shadow out of a dark block's window.
        let level: Vec<f64> = if radius > 1 {
            (0..by_n * bx_n)
                .into_par_iter()
                .map(|i| {
                    let (bx, by) = (i % bx_n, i / bx_n);
                    let (mut o, mut np) = (0.0, 0.0);
                    for y in by.saturating_sub(1)..(by + 2).min(by_n) {
                        for x in bx.saturating_sub(1)..(bx + 2).min(bx_n) {
                            o += out[y * bx_n + x].iter().sum::<f64>();
                            np += pixels(x, y);
                        }
                    }
                    o / np.max(1.0)
                })
                .collect()
        } else {
            Vec::new()
        };
        let pooled = |centre: usize, other: usize| {
            radius == 1 || {
                let (a, b) = (level[centre], level[other]);
                b >= a / SIMILAR && b <= a * SIMILAR
            }
        };
        // Gain per block and channel over its window of blocks.
        let gains: Vec<[f32; 3]> = (0..by_n * bx_n)
            .into_par_iter()
            .map(|i| {
                let (bx, by) = (i % bx_n, i / bx_n);
                let mut g = [1.0f32; 3];
                for (k, gain) in g.iter_mut().enumerate() {
                    let Some((slope, floor)) = noise[k] else {
                        continue;
                    };
                    let (mut n, mut sum, mut o, mut np) = (0.0, 0.0, 0.0, 0.0);
                    for y in by.saturating_sub(radius)..(by + radius + 1).min(by_n) {
                        for x in bx.saturating_sub(radius)..(bx + radius + 1).min(bx_n) {
                            if !pooled(i, y * bx_n + x) {
                                continue;
                            }
                            let s = self.stats[y * bx_n + x][k];
                            n += s[0];
                            sum += s[1];
                            o += out[y * bx_n + x][k];
                            np += pixels(x, y);
                        }
                    }
                    if n < 2.0 || np == 0.0 {
                        continue;
                    }
                    let mean = sum / n;
                    let sigma = (slope * mean.max(0.0) + floor).sqrt();
                    let snr = if sigma > 0.0 {
                        mean / sigma
                    } else {
                        f64::INFINITY
                    };
                    let weight = 1.0 - smoothstep(FULL_SNR, NO_SNR, snr);
                    if weight <= 0.0 {
                        continue;
                    }
                    let target = mean.max(0.0) * scale[k] as f64;
                    let current = o / np;
                    let full = if current > 0.0 {
                        (target / current).min(MAX_GAIN)
                    } else {
                        1.0
                    };
                    *gain = (1.0 + weight * (full - 1.0)) as f32;
                }
                g
            })
            .collect();
        // Bilinear between block centres.
        let gain_at = |bx: usize, by: usize| gains[by.min(by_n - 1) * bx_n + bx.min(bx_n - 1)];
        let axis = |p: usize| {
            let f = (p as f32 + 0.5) / BLOCK as f32 - 0.5;
            if f <= 0.0 {
                (0usize, 0.0f32)
            } else {
                (f.floor() as usize, f.fract())
            }
        };
        // The gains of a row's pixels interpolated along it depend on its
        // block row alone: each band of rows with the same block row (about
        // `BLOCK` of them) takes them from one table, None where all four
        // gains around the pixel are 1 (the pixel stays).
        let columns: Vec<(usize, f32)> = (0..width).map(axis).collect();
        let along = |by: usize| -> Vec<GainSpan> {
            columns
                .iter()
                .map(|&(bx, tx)| {
                    let g00 = gain_at(bx, by);
                    let g10 = gain_at(bx + 1, by);
                    let g01 = gain_at(bx, by + 1);
                    let g11 = gain_at(bx + 1, by + 1);
                    if [g00, g10, g01, g11].iter().all(|g| *g == [1.0; 3]) {
                        return None;
                    }
                    let top = [0, 1, 2].map(|k| g00[k] + (g10[k] - g00[k]) * tx);
                    let bottom = [0, 1, 2].map(|k| g01[k] + (g11[k] - g01[k]) * tx);
                    Some((top, bottom))
                })
                .collect()
        };
        rgb.par_chunks_mut(width * BLOCK)
            .enumerate()
            .map(|(chunk, lines)| {
                let mut table: Option<(usize, Vec<GainSpan>)> = None;
                let mut changed = 0;
                for (j, line) in lines.chunks_mut(width).enumerate() {
                    let (by, ty) = axis(chunk * BLOCK + j);
                    if table.as_ref().is_none_or(|(at, _)| *at != by) {
                        table = Some((by, along(by)));
                    }
                    let Some((_, row)) = &table else { continue };
                    for (p, gains) in line.iter_mut().zip(row) {
                        if let Some((top, bottom)) = gains {
                            for k in 0..3 {
                                p[k] *= top[k] + (bottom[k] - top[k]) * ty;
                            }
                            changed += 1;
                        }
                    }
                }
                changed
            })
            .sum()
    }
}

impl ShadowMeans {
    /// The noise variance of colour `k` as `slope · level + floor` (shot and
    /// read noise), fitted to the lower quantile of the blocks' noise
    /// estimates per brightness band (half-octave bands, the darkest band
    /// holding every block at or below 2^-16 of white). None without two
    /// bands of 16 blocks, or one band at black.
    fn noise_model(&self, k: usize) -> Option<(f64, f64)> {
        const BANDS: usize = 33;
        let mut bands: Vec<Vec<(f64, f64)>> = vec![Vec::new(); BANDS];
        for s in &self.stats {
            let s = s[k];
            if s[0] < 4.0 || s[2] < 4.0 {
                continue;
            }
            let mean = s[1] / s[0];
            let var = s[3] / (2.0 * s[2]);
            let band = if mean <= 2f64.powi(-16) {
                0
            } else {
                ((mean.log2() + 16.0) * 2.0)
                    .ceil()
                    .clamp(1.0, (BANDS - 1) as f64) as usize
            };
            bands[band].push((mean, var));
        }
        let points: Vec<(f64, f64)> = bands
            .iter_mut()
            .filter(|b| b.len() >= 16)
            .map(|b| {
                b.sort_by(|x, y| x.1.total_cmp(&y.1));
                let var = b[((b.len() - 1) as f64 * NOISE_QUANTILE) as usize].1;
                let mut means: Vec<f64> = b.iter().map(|p| p.0.max(0.0)).collect();
                means.sort_by(f64::total_cmp);
                (means[means.len() / 2], var)
            })
            .collect();
        match points.len() {
            0 => None,
            1 if points[0].0 <= 2f64.powi(-16) => Some((0.0, points[0].1)),
            1 => None,
            _ => {
                // Least squares in relative error (weights 1 / var²).
                let (mut sw, mut sx, mut sy, mut sxx, mut sxy) = (0.0, 0.0, 0.0, 0.0, 0.0);
                for &(x, y) in &points {
                    let w = 1.0 / (y * y).max(1e-30);
                    sw += w;
                    sx += w * x;
                    sy += w * y;
                    sxx += w * x * x;
                    sxy += w * x * y;
                }
                let det = sw * sxx - sx * sx;
                let (slope, floor) = if det.abs() > 0.0 {
                    ((sw * sxy - sx * sy) / det, (sxx * sy - sx * sxy) / det)
                } else {
                    (0.0, sy / sw)
                };
                let floor = floor.max(points.iter().map(|p| p.1).fold(f64::MAX, f64::min) * 0.5);
                Some((slope.max(0.0), floor.max(0.0)))
            }
        }
    }
}

fn smoothstep(edge0: f64, edge1: f64, x: f64) -> f64 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Whether the masked border's levels per position (`masked`) replace the
/// decoder's (`decoder`): when the decoder's spread over the positions
/// exceeds the border's own by more than `margin` levels
/// (`BlackLevels::border_margin`).
pub fn border_replaces(decoder: &[f32], masked: &[f32], margin: f32) -> bool {
    let spread = |v: &[f32]| {
        v.iter().copied().fold(f32::MIN, f32::max) - v.iter().copied().fold(f32::MAX, f32::min)
    };
    spread(decoder) > spread(masked) + margin
}

/// The black level per position of a `period_w` × `period_h` repeat, read
/// from the masked `areas` of a mosaic (`width` wide, `sample(index)`), the
/// part of each area outside `active` only. None without enough masked
/// photosites (64 per position).
pub fn masked_black(
    areas: &[(usize, usize, usize, usize)],
    active: (usize, usize, usize, usize),
    width: usize,
    height: usize,
    period_w: usize,
    period_h: usize,
    sample: impl Fn(usize) -> f32,
) -> Option<Vec<f32>> {
    let (ax, ay, aw, ah) = active;
    let mut values = vec![Vec::new(); period_w * period_h];
    for &(x, y, w, h) in areas {
        for r in y..(y + h).min(height) {
            for c in x..(x + w).min(width) {
                if (ax..ax + aw).contains(&c) && (ay..ay + ah).contains(&r) {
                    continue;
                }
                values[(r % period_h) * period_w + c % period_w].push(sample(r * width + c));
            }
        }
    }
    values
        .into_iter()
        .map(|mut v| {
            if v.len() < 64 {
                return None;
            }
            // Mean within 4 spreads of the median (hot or lit photosites in
            // the border stay out).
            v.sort_by(f32::total_cmp);
            let median = v[v.len() / 2] as f64;
            let n = v.len() as f64;
            let mean = v.iter().map(|&x| x as f64).sum::<f64>() / n;
            let spread = (v.iter().map(|&x| (x as f64 - mean).powi(2)).sum::<f64>() / n).sqrt();
            let kept: Vec<f64> = v
                .iter()
                .map(|&x| x as f64)
                .filter(|x| (x - median).abs() <= 4.0 * spread.max(0.5))
                .collect();
            (!kept.is_empty()).then(|| (kept.iter().sum::<f64>() / kept.len() as f64) as f32)
        })
        .collect()
}

#[cfg(test)]
#[path = "black_bias_reference.rs"]
mod black_bias_reference;

#[cfg(test)]
mod tests {
    use super::*;

    /// The per-band gain rows restore every pixel as the per-pixel
    /// interpolation did, bit for bit: dark ramps (partly restored), odd
    /// sizes (partial blocks), bright areas (left alone) and scales.
    #[test]
    fn restore_matches_the_reference_bit_for_bit() {
        let color = |r: usize, c: usize| (r % 2) + (c % 2);
        let mut seed = 11u64;
        for (low, high, scale) in [
            (0.0, 0.004, [1.0; 3]),
            (-0.001, 0.02, [2.1, 1.0, 1.7]),
            (0.2, 0.6, [1.0; 3]),
        ] {
            let (w, mosaic) = ramp(low, high, &mut seed);
            for cut in [0usize, 7, 13] {
                let w2 = w - cut;
                let rows = mosaic.len() / w - cut;
                let at = |r: usize, c: usize| mosaic[r * w + c];
                let means = ShadowMeans::measure(w2, rows, at, color);
                let rgb: Vec<[f32; 3]> = (0..rows * w2)
                    .map(|i| {
                        [
                            at(i / w2, i % w2).max(0.0) * 1.3,
                            at(i / w2, i % w2).max(0.0),
                            at(i / w2, i % w2).abs(),
                        ]
                    })
                    .collect();
                let (mut new, mut old) = (rgb.clone(), rgb);
                let a = means.restore(&mut new, w2, scale, 1);
                let b = super::black_bias_reference::restore(&means, &mut old, w2, scale);
                assert_eq!(a, b);
                assert!(
                    new.iter()
                        .zip(&old)
                        .all(|(x, y)| x.map(f32::to_bits) == y.map(f32::to_bits))
                );
            }
        }
    }

    fn noise(seed: &mut u64) -> f32 {
        // Sum of four uniforms: roughly normal, unit spread.
        (0..4)
            .map(|_| {
                *seed = seed
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                ((*seed >> 33) as f32 / (1u64 << 31) as f32) - 0.5
            })
            .sum::<f32>()
            * 1.732
    }

    /// A mosaic whose rows run from `low` to `high` (white 1), with shot
    /// and read noise.
    fn ramp(low: f32, high: f32, seed: &mut u64) -> (usize, Vec<f32>) {
        let (w, h) = (240, 480);
        let v = (0..w * h)
            .map(|i| {
                let x = low + (high - low) * (i / w) as f32 / (h - 1) as f32;
                x + (1e-6 + 1e-4 * x.max(0.0)).sqrt() * noise(seed)
            })
            .collect();
        (w, v)
    }

    #[test]
    fn clear_signal_keeps_its_pixels_and_noisy_black_regains_its_mean() {
        let color = |r: usize, c: usize| (r % 2) + (c % 2);
        let mut seed = 7u64;
        let (w, bright) = ramp(0.2, 0.6, &mut seed);
        let means = ShadowMeans::measure(w, bright.len() / w, |r, c| bright[r * w + c], color);
        let mut rgb: Vec<[f32; 3]> = bright.iter().map(|v| [v.max(0.0); 3]).collect();
        let before = rgb.clone();
        assert_eq!(means.restore(&mut rgb, w, [1.0; 3], 1), 0);
        assert_eq!(rgb, before);

        // From black to 0.004: a "demosaic" that clips at zero lifts the
        // darkest rows; the restored rows keep the samples' means.
        let (w, dark) = ramp(0.0, 0.004, &mut seed);
        let means = ShadowMeans::measure(w, dark.len() / w, |r, c| dark[r * w + c], color);
        let mut rgb: Vec<[f32; 3]> = dark.iter().map(|v| [v.max(0.0); 3]).collect();
        let before = rgb.clone();
        assert!(means.restore(&mut rgb, w, [1.0; 3], 1) > 0);
        let rows = 0..48 * w;
        let mean = |img: &[[f32; 3]]| {
            img[rows.clone()].iter().map(|p| p[1] as f64).sum::<f64>() / rows.len() as f64
        };
        let truth = dark[rows.clone()].iter().map(|v| *v as f64).sum::<f64>() / rows.len() as f64;
        assert!(mean(&before) > truth + 2e-4, "{} {truth}", mean(&before));
        assert!((mean(&rgb) - truth).abs() < 5e-5, "{} {truth}", mean(&rgb));
    }

    #[test]
    fn the_noise_model_separates_shot_and_read_noise_in_sensor_units() {
        // Sensor white at 1: read noise variance 1e-6, shot noise 1e-4 per
        // unit of signal, over black to a third of white.
        let mut seed = 3u64;
        let (w, h) = (240, 960);
        let v: Vec<f32> = (0..w * h)
            .map(|i| {
                let x = 0.3 * ((i / w) as f32 / (h - 1) as f32).powi(3);
                x + (1e-6 + 1e-4 * x).sqrt() * noise(&mut seed)
            })
            .collect();
        let color = |r: usize, c: usize| (r % 2) + (c % 2);
        let means = ShadowMeans::measure(w, h, |r, c| v[r * w + c], color);
        let (slope, floor) = means.noise_model(1).unwrap();
        // The lower quartile of the blocks' estimates sits below the mean.
        assert!((0.6e-4..1.2e-4).contains(&slope), "slope {slope}");
        assert!((0.4e-6..1.5e-6).contains(&floor), "floor {floor}");
    }

    #[test]
    fn the_border_replaces_a_decoder_spread_beyond_its_margin_only() {
        let border = [1024.5, 1024.5, 1023.7, 1024.8];
        // The EOS 500D at ISO 3200: maker notes 7 levels apart, the border's
        // own spread 1.1 (5.9 beyond).
        let maker = [1021.0, 1020.0, 1027.0, 1026.0];
        let margin = |black: BlackLevels| black.border_margin();
        assert_eq!(margin(BlackLevels::Clipped), None);
        assert!(!border_replaces(
            &maker,
            &border,
            margin(BlackLevels::Unbiased).unwrap()
        ));
        assert!(border_replaces(
            &maker,
            &border,
            margin(BlackLevels::UnbiasedBorder).unwrap()
        ));
        // Exactly the margin beyond keeps the decoder's levels.
        let at_margin = [1020.0, 1020.0, 1020.0 + 1.1 + BORDER_NOISE, 1021.0];
        assert!(!border_replaces(&at_margin, &border, BORDER_NOISE));
        // Beyond 8 levels both margins take the border (EOS 7D at ISO 12800).
        let seven_d = [2036.0, 2032.0, 2061.0, 2057.0];
        let seven_d_border = [2047.2, 2047.7, 2043.9, 2044.1];
        for black in [
            BlackLevels::Unbiased,
            BlackLevels::UnbiasedBorder,
            BlackLevels::UnbiasedWide,
        ] {
            assert!(border_replaces(
                &seven_d,
                &seven_d_border,
                margin(black).unwrap()
            ));
        }
        // A border that spreads more than the decoder never replaces it
        // (EOS 50D at ISO 100).
        let fifty_d = [1023.0, 1023.0, 1024.0, 1024.0];
        let fifty_d_border = [1024.1, 1030.6, 1018.0, 1020.9];
        assert!(!border_replaces(&fifty_d, &fifty_d_border, BORDER_NOISE));
    }

    #[test]
    fn masked_black_reads_the_border_outside_the_active_area() {
        let (w, h) = (40, 40);
        // Columns 0..10 masked at 2048 (+1 on odd rows), image from column 8.
        let data: Vec<f32> = (0..w * h)
            .map(|i| {
                if i % w < 8 {
                    2048.0 + ((i / w) % 2) as f32
                } else {
                    3000.0
                }
            })
            .collect();
        let black =
            masked_black(&[(0, 0, 10, h)], (8, 0, w - 8, h), w, h, 2, 2, |i| data[i]).unwrap();
        assert_eq!(black, vec![2048.0, 2048.0, 2049.0, 2049.0]);
        assert!(masked_black(&[(0, 0, 1, 4)], (8, 0, w - 8, h), w, h, 2, 2, |i| data[i]).is_none());
    }
}
