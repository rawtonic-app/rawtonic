//! Brightest area of a decoded photograph, for the white point of raised
//! Exposure.
//!
//! Camera Raw rolls the highlights of a raised Exposure off into a white
//! point W* that follows the frame's brightest area, not its brightest
//! pixel: on our own test DNGs (notes: benchmark-results/tonep1-2026-12-11,
//! probe b, WEDGE2) W* = max(1, min(2^(BaselineExposure + Exposure) /
//! min(AsShotNeutral), 2 x M)), where M is the largest mean of ProPhoto luminance over cells of
//! a grid about 64 cells across the long edge. A 48 px square in a 3000 px
//! frame moved it fully, a 24 px square or 1 % of the frame scattered in
//! 4 px squares not at all, and a saturated blue at white (ProPhoto Y ≈ 0)
//! hardly: it is luminance on a coarse grid, not a channel maximum or a
//! percentile.
//!
//! Measured once on the full-resolution decode (scene-linear, before
//! exposure and the baseline, like `image_key`), from the same grid of
//! about 1024 samples across the long edge, so the editor's preview and
//! every export use the same value.

use image::DynamicImage;
use rayon::prelude::*;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// Samples across the long edge (as `image_key`).
const SAMPLES_LONG_EDGE: usize = 1024;
/// Cells across the long edge.
const CELLS_LONG_EDGE: usize = 64;
/// ProPhoto luminance of linear sRGB (the shader's `srgb_to_prophoto`
/// followed by ProPhoto's Y row).
const PROPHOTO_Y: [f32; 3] = [0.222_504_5, 0.716_878_6, 0.060_616_9];

fn cache() -> &'static Mutex<HashMap<String, f32>> {
    static CACHE: OnceLock<Mutex<HashMap<String, f32>>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// The peak measured for `path`'s last full decode, if any.
pub fn for_path(path: &str) -> Option<f32> {
    cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(path)
        .copied()
}

/// Records `peak`, measured on a full decode of `path`, as its last.
pub fn record(path: &str, peak: f32) {
    let mut cache = cache().lock().unwrap_or_else(|e| e.into_inner());
    if cache.len() > 8192 {
        cache.clear();
    }
    cache.insert(path.to_string(), peak);
}

/// The largest mean ProPhoto luminance over a grid of cells about 64
/// across the long edge (linear, as the decode); None for tiny or black
/// frames.
pub fn measure(image: &DynamicImage) -> Option<f32> {
    let rgb = match image {
        DynamicImage::ImageRgb32F(buffer) => std::borrow::Cow::Borrowed(buffer),
        other => std::borrow::Cow::Owned(other.to_rgb32f()),
    };
    let (width, height) = (rgb.width() as usize, rgb.height() as usize);
    if width < 16 || height < 16 {
        return None;
    }
    let long = width.max(height);
    let step = (long / SAMPLES_LONG_EDGE).max(1);
    let cells = |side: usize| ((side * CELLS_LONG_EDGE + long / 2) / long).max(1);
    let (columns, rows) = (cells(width), cells(height));
    let data = rgb.as_raw();
    // One cell row per task; each keeps its own sums, so the result does
    // not depend on the order the rows finish in.
    let peak = (0..rows)
        .into_par_iter()
        .map(|row| {
            let mut sums = vec![(0.0f64, 0u32); columns];
            let first = (row * height).div_ceil(rows);
            let end = ((row + 1) * height).div_ceil(rows);
            // The sample rows of the shared grid inside this cell row.
            let start = if first <= step / 2 {
                step / 2
            } else {
                step / 2 + (first - step / 2).div_ceil(step) * step
            };
            for y in (start..end).step_by(step) {
                for x in (step / 2..width).step_by(step) {
                    let i = (y * width + x) * 3;
                    let luma = PROPHOTO_Y[0] * data[i]
                        + PROPHOTO_Y[1] * data[i + 1]
                        + PROPHOTO_Y[2] * data[i + 2];
                    if luma.is_finite() {
                        let cell = &mut sums[(x * columns / width).min(columns - 1)];
                        cell.0 += f64::from(luma.max(0.0));
                        cell.1 += 1;
                    }
                }
            }
            sums.iter()
                .filter(|(_, n)| *n > 0)
                .map(|(sum, n)| sum / f64::from(*n))
                .fold(0.0f64, f64::max)
        })
        .reduce(|| 0.0, f64::max);
    (peak > 0.0).then_some(peak as f32)
}

/// W* of raised Exposure over 2^(BaselineExposure + Exposure): the
/// sensor's white after the As Shot balance (largest over smallest
/// multiplier, Camera Raw's 1/min(AsShotNeutral), WEDGE2), capped at twice
/// the brightest area `peak`. Unknown multipliers count as 1, an unknown
/// peak caps nothing.
pub fn white_scale(peak: Option<f32>, wb: Option<[f32; 4]>) -> f32 {
    let usable = |m: &f32| m.is_finite() && *m > 0.0;
    let range = wb
        .and_then(|wb| {
            let (lo, hi) = wb[..3]
                .iter()
                .filter(|m| usable(m))
                .fold((f32::MAX, 0.0f32), |(lo, hi), &m| (lo.min(m), hi.max(m)));
            (hi > 0.0).then(|| hi / lo)
        })
        .filter(|range| range.is_finite())
        .unwrap_or(1.0)
        .max(1.0);
    match peak.filter(usable) {
        Some(peak) => range.min(2.0 * peak),
        None => range,
    }
}

#[cfg(test)]
mod tests {
    use super::{measure, white_scale};

    /// The sensor's white after the balance, capped at twice the peak.
    #[test]
    fn white_scale_is_the_balanced_white_capped_by_the_peak() {
        let wb = Some([2.0, 1.0, 1.5, f32::NAN]);
        assert_eq!(white_scale(Some(3.0), wb), 2.0);
        assert_eq!(white_scale(Some(0.4), wb), 0.8);
        assert_eq!(white_scale(None, wb), 2.0);
        assert_eq!(white_scale(Some(3.0), None), 1.0);
        assert_eq!(white_scale(Some(0.25), None), 0.5);
        assert_eq!(white_scale(None, Some([0.0, f32::NAN, 0.0, 0.0])), 1.0);
    }
    use image::{DynamicImage, Rgb32FImage};

    fn frame(width: u32, height: u32, square: u32, value: [f32; 3]) -> DynamicImage {
        let (x0, y0) = (width / 3, height / 3);
        DynamicImage::ImageRgb32F(Rgb32FImage::from_fn(width, height, |x, y| {
            if (x0..x0 + square).contains(&x) && (y0..y0 + square).contains(&y) {
                image::Rgb(value)
            } else {
                image::Rgb([0.02, 0.02, 0.02])
            }
        }))
    }

    #[test]
    fn an_area_of_a_cell_sets_it_and_a_small_spot_does_not() {
        // 3000 px: cells of about 47 px. A 96 px square fills at least one
        // whole cell; a 12 px square is diluted into its cell's mean.
        let large = measure(&frame(3000, 2000, 96, [0.95; 3])).unwrap();
        let small = measure(&frame(3000, 2000, 12, [0.95; 3])).unwrap();
        assert!((large - 0.95).abs() < 0.01, "large {large}");
        assert!(small < 0.1, "small {small}");
    }

    #[test]
    fn luminance_not_the_largest_channel() {
        // A saturated blue at white has almost no luminance.
        let blue = measure(&frame(3000, 2000, 200, [0.0, 0.0, 0.95])).unwrap();
        let green = measure(&frame(3000, 2000, 200, [0.0, 0.95, 0.0])).unwrap();
        assert!(blue < 0.1, "blue {blue}");
        assert!((green - 0.95 * 0.7169).abs() < 0.01, "green {green}");
    }

    #[test]
    fn independent_of_resolution() {
        let make = |w: u32, h: u32| {
            DynamicImage::ImageRgb32F(Rgb32FImage::from_fn(w, h, |x, y| {
                let v = 0.01 + 0.5 * (x as f32 / w as f32) * (y as f32 / h as f32);
                image::Rgb([v, v * 0.8, v * 1.1])
            }))
        };
        let full = measure(&make(6000, 4000)).unwrap();
        let small = measure(&make(1500, 1000)).unwrap();
        assert!((full / small).log2().abs() < 0.02, "{full} vs {small}");
    }
}
