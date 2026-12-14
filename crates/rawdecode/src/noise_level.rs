//! Luminance noise level of a decoded photograph, for the noise reduction.
//!
//! Camera Raw scales its noise reduction to a noise model of the camera and
//! ISO; a fixed tolerance (as inherited) smooths a clean photo and barely
//! touches a noisy one. Here the noise is measured on the full-resolution
//! decode: luminance in square-root encoding (where shot noise has about
//! the same spread at every brightness) minus the mean of its four
//! neighbours, over the flattest quarter of the samples (texture inflates
//! the rest). The level is the standard deviation of that residual for
//! white noise, kept per file for the renderer.
//!
//! That sample level reads one pixel of each 2 × 2 (one position of the
//! colour filter, whose demosaiced noise differs from the others' by up to
//! 1.9×) and takes texture for noise where less than a quarter of the
//! frame is flat. [`measure_blocks`] measures every pixel in 32 px blocks
//! and keeps the flattest: the level of `lumaNoiseVersion` 3's luminance
//! noise reduction (notes: benchmark-results/nest1-2026-11-29).

use image::DynamicImage;
use rayon::prelude::*;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// Rows and columns between analysed samples.
const STEP: usize = 2;
/// For Gaussian noise the 25th percentile of |residual| is 0.3186 σ.
const P25_TO_SIGMA: f32 = 1.0 / 0.3186;
/// Residual against the four-neighbour mean has 1.25 times the variance.
const RESIDUAL_TO_PIXEL: f32 = 0.894_427_2; // 1 / sqrt(1.25)

/// Side of the blocks [`measure_blocks`] measures.
const BLOCK: usize = 32;
/// Fewest blocks a block level is taken from.
const MIN_BLOCKS: usize = 64;
/// The share of the blocks below the block level: the flattest.
const BLOCK_PERCENTILE: f32 = 0.05;
/// The 5th percentile of the standard deviation of 1024 Gaussian samples
/// lies 1.645 / sqrt(2 · 1024) below σ.
const BLOCK_P5_TO_SIGMA: f32 = 1.0 / (1.0 - 1.645 / 45.254_833);
/// Mean linear luminance (as the square of the mean square-root encoded
/// one) below which blocks are shadows, which the level leaves out while
/// there are enough others: they carry read noise beyond the shot noise the
/// encoding evens out. Brighter blocks all count (a smooth bright sky above
/// foliage may be a frame's only flat area); their unclipped pixels carry
/// no more noise in this encoding than the midtones'.
const SHADOWS_BELOW: f32 = 0.02;

type Cache = Mutex<HashMap<String, f32>>;

fn cache() -> &'static Cache {
    static CACHE: OnceLock<Cache> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

fn block_cache() -> &'static Cache {
    static CACHE: OnceLock<Cache> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

fn cached(cache: &Cache, path: &str) -> Option<f32> {
    cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(path)
        .copied()
}

fn keep(cache: &Cache, path: &str, level: f32) {
    let mut cache = cache.lock().unwrap_or_else(|e| e.into_inner());
    if cache.len() > 8192 {
        cache.clear();
    }
    cache.insert(path.to_string(), level);
}

/// The level measured for `path`'s last full decode, if any.
pub fn for_path(path: &str) -> Option<f32> {
    cached(cache(), path)
}

/// Records `level`, measured on a full decode of `path`, as its last.
pub fn record(path: &str, level: f32) {
    keep(cache(), path, level);
}

/// The block level ([`measure_blocks`]) of `path`'s last full decode, if any.
pub fn blocks_for_path(path: &str) -> Option<f32> {
    cached(block_cache(), path)
}

/// Records the block `level` measured on a full decode of `path`.
pub fn record_blocks(path: &str, level: f32) {
    keep(block_cache(), path, level);
}

/// Noise level (σ of single-pixel luminance in square-root encoding).
pub fn measure(image: &DynamicImage) -> Option<f32> {
    let rgb = match image {
        DynamicImage::ImageRgb32F(buffer) => std::borrow::Cow::Borrowed(buffer),
        other => std::borrow::Cow::Owned(other.to_rgb32f()),
    };
    let (width, height) = (rgb.width() as usize, rgb.height() as usize);
    if width < 16 || height < 16 {
        return None;
    }
    // Bands of rows in parallel.
    let bands: Vec<usize> = (0..height).step_by(32).collect();
    let parts: Vec<Vec<f32>> = bands
        .par_iter()
        .map(|&y| residuals(rgb.as_raw(), width, height, y..(y + 32).min(height)))
        .collect();
    level(&parts)
}

/// The residuals of the sample rows among image `rows` of an RGB frame of
/// `width` × `height` (at least 16 × 16), in row order.
pub(crate) fn residuals(
    data: &[f32],
    width: usize,
    height: usize,
    rows: std::ops::Range<usize>,
) -> Vec<f32> {
    let encoded = |x: usize, y: usize| {
        let i = (y * width + x) * 3;
        let luma = 0.2126 * data[i] + 0.7152 * data[i + 1] + 0.0722 * data[i + 2];
        (luma.max(0.0), luma.max(0.0).sqrt())
    };
    // Sample rows 1, 1 + STEP, … below the last row.
    let start = rows.start.max(1);
    let first = start + (STEP + 1 - start % STEP) % STEP;
    let mut residuals = Vec::new();
    for y in (first..rows.end.min(height - 1)).step_by(STEP) {
        for x in (1..width - 1).step_by(STEP) {
            let (luma, centre) = encoded(x, y);
            // Skip crushed blacks and clipped highlights: no noise there.
            if !(0.0005..=0.8).contains(&luma) {
                continue;
            }
            let neighbours = encoded(x - 1, y).1
                + encoded(x + 1, y).1
                + encoded(x, y - 1).1
                + encoded(x, y + 1).1;
            residuals.push((centre - 0.25 * neighbours).abs());
        }
    }
    residuals
}

/// The level from the residuals of every sample row, in parts of any split
/// and order: the 25th percentile does not depend on it (order_statistic).
pub(crate) fn level(parts: &[Vec<f32>]) -> Option<f32> {
    let count: usize = parts.iter().map(Vec::len).sum();
    if count < 1024 {
        return None;
    }
    let p25 = crate::order_statistic::nth(parts, count / 4);
    let out = p25 * P25_TO_SIGMA * RESIDUAL_TO_PIXEL;
    if std::env::var_os("RAWTONIC_XTRANS1N_DIAG").is_some() {
        eprintln!("XTRANS1N_DIAG noise_level::measure={out:.6} (samples={count})");
    }
    Some(out)
}

/// Noise level (σ of single-pixel luminance in square-root encoding, as
/// [`measure`]'s) from the flattest blocks: per [`BLOCK`] px block whose
/// pixels are all between crushed black and clipping, the standard
/// deviation of every pixel's residual against its four neighbours; the
/// level is the 5th percentile of the blocks' above the shadows (of all
/// blocks when fewer than [`MIN_BLOCKS`] are), corrected for the spread of a
/// block's estimate. `None` below [`MIN_BLOCKS`] measurable blocks.
pub fn measure_blocks(image: &DynamicImage) -> Option<f32> {
    let rgb = match image {
        DynamicImage::ImageRgb32F(buffer) => std::borrow::Cow::Borrowed(buffer),
        other => std::borrow::Cow::Owned(other.to_rgb32f()),
    };
    let (width, height) = (rgb.width() as usize, rgb.height() as usize);
    if width < BLOCK + 2 || height < BLOCK + 2 {
        return None;
    }
    let data = rgb.as_raw();
    let rows: Vec<Vec<(bool, f32)>> = (0..(height - 2) / BLOCK)
        .into_par_iter()
        .map(|by| block_row(data, width, by))
        .collect();
    let sigmas = |without_shadows: bool| -> Vec<f32> {
        rows.iter()
            .flatten()
            .filter(|(lit, _)| *lit || !without_shadows)
            .map(|(_, sigma)| *sigma)
            .collect()
    };
    let mut chosen = sigmas(true);
    if chosen.len() < MIN_BLOCKS {
        chosen = sigmas(false);
    }
    if chosen.len() < MIN_BLOCKS {
        return None;
    }
    let index = (chosen.len() as f32 * BLOCK_PERCENTILE) as usize;
    let p5 = crate::order_statistic::nth(&[&chosen], index);
    let out = p5 * BLOCK_P5_TO_SIGMA * RESIDUAL_TO_PIXEL;
    if std::env::var_os("RAWTONIC_XTRANS1N_DIAG").is_some() {
        let p50 = crate::order_statistic::nth(&[&chosen], chosen.len() / 2);
        eprintln!(
            "XTRANS1N_DIAG noise_level::measure_blocks={out:.6} (blocks={}, p50_sigma={:.6})",
            chosen.len(),
            p50 * RESIDUAL_TO_PIXEL
        );
    }
    Some(out)
}

/// The measurable blocks of block row `by` (image rows from
/// 1 + `by` · [`BLOCK`]): whether each lies above the shadows, and its
/// residual σ.
fn block_row(data: &[f32], width: usize, by: usize) -> Vec<(bool, f32)> {
    // Linear and square-root luminance of the block rows and the rows
    // above and below them.
    let top = by * BLOCK;
    let lines = BLOCK + 2;
    let linear: Vec<f32> = data[top * width * 3..(top + lines) * width * 3]
        .as_chunks::<3>()
        .0
        .iter()
        .map(|[r, g, b]| (0.2126 * r + 0.7152 * g + 0.0722 * b).max(0.0))
        .collect();
    let encoded: Vec<f32> = linear.iter().map(|l| l.sqrt()).collect();
    let mut blocks = Vec::with_capacity((width - 2) / BLOCK);
    'block: for bx in 0..(width - 2) / BLOCK {
        let (mut sum, mut squares, mut level) = (0f64, 0f64, 0f64);
        for y in 1..=BLOCK {
            let row = y * width;
            for x in 1 + bx * BLOCK..1 + (bx + 1) * BLOCK {
                let i = row + x;
                if !(0.0005..=0.8).contains(&linear[i]) {
                    continue 'block;
                }
                let neighbours =
                    encoded[i - 1] + encoded[i + 1] + encoded[i - width] + encoded[i + width];
                let residual = f64::from(encoded[i] - 0.25 * neighbours);
                sum += residual;
                squares += residual * residual;
                level += f64::from(encoded[i]);
            }
        }
        let n = (BLOCK * BLOCK) as f64;
        let mean = (level / n) as f32;
        let sigma = (squares / n - (sum / n).powi(2)).max(0.0).sqrt() as f32;
        blocks.push((mean * mean >= SHADOWS_BELOW, sigma));
    }
    blocks
}

#[cfg(test)]
mod tests {
    use super::{measure, measure_blocks};
    use image::{DynamicImage, Rgb32FImage};

    /// Gaussian-like noise (sum of twelve uniforms) from a fixed seed.
    fn gaussians(seed: u32) -> impl FnMut() -> f32 {
        let mut state = seed;
        move || {
            (0..12)
                .map(|_| {
                    state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    (state >> 8) as f32 / (1u32 << 24) as f32
                })
                .sum::<f32>()
                - 6.0
        }
    }

    /// Grey 0.25 (0.5 encoded) plus `signal(x, y)` and noise of σ
    /// `sigma(x, y)` in square-root encoding.
    fn frame(
        size: u32,
        signal: impl Fn(u32, u32) -> f32,
        sigma: impl Fn(u32, u32) -> f32,
    ) -> DynamicImage {
        let mut noise = gaussians(11);
        DynamicImage::ImageRgb32F(Rgb32FImage::from_fn(size, size, |x, y| {
            let v = (0.5 + signal(x, y) + sigma(x, y) * noise()).powi(2);
            image::Rgb([v, v, v])
        }))
    }

    #[test]
    fn the_block_level_measures_white_noise_as_the_sample_level() {
        let image = frame(512, |_, _| 0.0, |_, _| 0.01);
        let blocks = measure_blocks(&image).unwrap();
        assert!((blocks - 0.01).abs() < 0.0006, "block level {blocks}");
        let samples = measure(&image).unwrap();
        assert!(
            (blocks / samples - 1.0).abs() < 0.06,
            "{blocks} vs {samples}"
        );
    }

    #[test]
    fn the_block_level_reads_every_position_of_the_colour_filter() {
        // Twice the noise on three of each 2 x 2 pixels, as a demosaic can
        // leave it: the samples (odd rows and columns) see the quiet one.
        let image = frame(
            512,
            |_, _| 0.0,
            |x, y| {
                if x % 2 == 1 && y % 2 == 1 {
                    0.005
                } else {
                    0.01
                }
            },
        );
        let blocks = measure_blocks(&image).unwrap();
        let samples = measure(&image).unwrap();
        // Residual variance averaged over the four positions, in the
        // level's units (σ of a pixel), is 0.0090 here; the quiet
        // position's alone 0.0063.
        assert!((blocks - 0.0090).abs() < 0.0006, "block level {blocks}");
        assert!(blocks > 1.3 * samples, "{blocks} vs {samples}");
    }

    #[test]
    fn the_block_level_does_not_take_texture_for_noise() {
        // Fine texture (3 px period, 4x the noise) over all but a flat
        // eighth of the frame: the quarter of the samples lands in it.
        let image = frame(
            512,
            |x, y| {
                if y < 64 {
                    0.0
                } else {
                    0.04 * (x as f32 * 2.1).sin() * (y as f32 * 2.1).cos()
                }
            },
            |_, _| 0.01,
        );
        let blocks = measure_blocks(&image).unwrap();
        let samples = measure(&image).unwrap();
        assert!((blocks - 0.01).abs() < 0.0008, "block level {blocks}");
        assert!(samples > 1.5 * blocks, "{samples} vs {blocks}");
    }

    #[test]
    fn a_smooth_bright_sky_above_texture_sets_the_block_level() {
        // A bright unclipped sky (0.6 linear) over the top fifth, fine
        // foliage-like texture in the midtones below: the sky is the only
        // flat area.
        let mut noise = gaussians(5);
        let image = DynamicImage::ImageRgb32F(Rgb32FImage::from_fn(512, 512, |x, y| {
            let encoded = if y < 100 {
                0.6f32.sqrt() + 0.002 * noise()
            } else {
                0.45 + 0.05 * (x as f32 * 2.1).sin() * (y as f32 * 1.7).cos() + 0.002 * noise()
            };
            let v = encoded.powi(2);
            image::Rgb([v, v, v])
        }));
        let blocks = measure_blocks(&image).unwrap();
        assert!((blocks - 0.002).abs() < 0.0003, "block level {blocks}");
    }

    #[test]
    fn too_few_measurable_blocks_give_no_block_level() {
        // Clipped everywhere but a corner of four blocks.
        let image = frame(
            256,
            |x, y| if x < 66 && y < 66 { 0.0 } else { 0.5 },
            |_, _| 0.01,
        );
        assert_eq!(measure_blocks(&image), None);
        assert_eq!(measure_blocks(&frame(32, |_, _| 0.0, |_, _| 0.01)), None);
    }

    #[test]
    fn measures_white_noise_in_square_root_encoding() {
        // Flat grey 0.25 (0.5 encoded) with Gaussian-like noise of σ 0.01
        // in square-root encoding.
        let mut state = 7u32;
        let mut uniform = || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 8) as f32 / (1u32 << 24) as f32
        };
        let image = Rgb32FImage::from_fn(256, 256, |_, _| {
            let gaussian = (0..12).map(|_| uniform()).sum::<f32>() - 6.0;
            let v = (0.5 + 0.01 * gaussian).powi(2);
            image::Rgb([v, v, v])
        });
        let level = measure(&DynamicImage::ImageRgb32F(image)).unwrap();
        assert!((level - 0.01).abs() < 0.0015, "level {level}");
    }
}
