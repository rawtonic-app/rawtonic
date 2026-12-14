use image::{DynamicImage, Rgb32FImage};
use rawler::decoders::Orientation;
use rayon::prelude::*;

pub fn apply_orientation(image: DynamicImage, orientation: Orientation) -> DynamicImage {
    if let DynamicImage::ImageRgb32F(rgb) = &image
        && let Some(oriented) = orient_rgb32f(rgb, orientation)
    {
        return DynamicImage::ImageRgb32F(oriented);
    }
    match orientation {
        Orientation::Normal | Orientation::Unknown => image,
        Orientation::HorizontalFlip => image.fliph(),
        Orientation::Rotate180 => image.rotate180(),
        Orientation::VerticalFlip => image.flipv(),
        Orientation::Transpose => image.rotate90().fliph(),
        Orientation::Rotate90 => image.rotate90(),
        Orientation::Transverse => image.rotate270().fliph(),
        Orientation::Rotate270 => image.rotate270(),
    }
}

/// The quarter turns of a developed RAW (full-resolution float RGB) in
/// parallel square blocks: the same pixels as `image`'s single-threaded
/// `rotate90`/`rotate270` (with `fliph`), which took 45-120 ms on a
/// portrait photo. `None` for the other orientations.
fn orient_rgb32f(image: &Rgb32FImage, orientation: Orientation) -> Option<Rgb32FImage> {
    let (w, h) = (image.width() as usize, image.height() as usize);
    // Source (x, y) of output pixel (row `oy`, column `ox`); the output is
    // h wide and w high.
    let source: fn(usize, usize, usize, usize) -> (usize, usize) = match orientation {
        // rotate90: source (x, y) lands at (h - 1 - y, x).
        Orientation::Rotate90 => |ox, oy, _w, h| (oy, h - 1 - ox),
        // rotate270: source (x, y) lands at (y, w - 1 - x).
        Orientation::Rotate270 => |ox, oy, w, _h| (w - 1 - oy, ox),
        // rotate90 then fliph: (y, x).
        Orientation::Transpose => |ox, oy, _w, _h| (oy, ox),
        // rotate270 then fliph: (h - 1 - y, w - 1 - x).
        Orientation::Transverse => |ox, oy, w, h| (w - 1 - oy, h - 1 - ox),
        _ => return None,
    };
    if w == 0 || h == 0 {
        return None;
    }
    const BLOCK: usize = 64;
    let src = image.as_raw();
    let mut out = vec![0.0f32; w * h * 3];
    out.par_chunks_mut(h * 3 * BLOCK)
        .enumerate()
        .for_each(|(band, rows)| {
            let oy0 = band * BLOCK;
            let band_rows = rows.len() / (h * 3);
            for ox0 in (0..h).step_by(BLOCK) {
                let ox1 = (ox0 + BLOCK).min(h);
                for r in 0..band_rows {
                    let oy = oy0 + r;
                    let line = &mut rows[r * h * 3..][..h * 3];
                    for ox in ox0..ox1 {
                        let (sx, sy) = source(ox, oy, w, h);
                        let s = (sy * w + sx) * 3;
                        line[ox * 3..ox * 3 + 3].copy_from_slice(&src[s..s + 3]);
                    }
                }
            }
        });
    Rgb32FImage::from_raw(h as u32, w as u32, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The parallel quarter turns give `image`'s own pixels.
    #[test]
    fn quarter_turns_match_the_image_crate() {
        for (w, h) in [(1u32, 1u32), (3, 2), (70, 131), (129, 64)] {
            let rgb = Rgb32FImage::from_fn(w, h, |x, y| {
                image::Rgb([x as f32, y as f32, (x * 1000 + y) as f32 + 0.5])
            });
            let image = DynamicImage::ImageRgb32F(rgb);
            for (orientation, expected) in [
                (Orientation::Rotate90, image.rotate90()),
                (Orientation::Rotate270, image.rotate270()),
                (Orientation::Transpose, image.rotate90().fliph()),
                (Orientation::Transverse, image.rotate270().fliph()),
            ] {
                let got = apply_orientation(image.clone(), orientation);
                assert_eq!(
                    got.to_rgb32f().as_raw(),
                    expected.to_rgb32f().as_raw(),
                    "{orientation:?} {w}x{h}"
                );
                assert_eq!((got.width(), got.height()), (h, w));
            }
        }
    }

    /// Timing of a 24 MP portrait turn against `image`'s
    /// (`cargo test --release -p rawtonic-rawdecode --lib quarter_turn_speed -- --ignored --nocapture`).
    #[test]
    #[ignore]
    fn quarter_turn_speed() {
        let rgb = Rgb32FImage::from_fn(6000, 4000, |x, y| image::Rgb([x as f32, y as f32, 1.0]));
        let image = DynamicImage::ImageRgb32F(rgb);
        let best = |f: &dyn Fn() -> DynamicImage| {
            (0..7)
                .map(|_| {
                    let started = std::time::Instant::now();
                    std::hint::black_box(f());
                    started.elapsed().as_secs_f64() * 1000.0
                })
                .fold(f64::MAX, f64::min)
        };
        let ours = best(&|| apply_orientation(image.clone(), Orientation::Rotate90));
        let theirs = best(&|| image.clone().rotate90());
        let clone = best(&|| image.clone());
        println!(
            "rotate90 24 MP: parallel {ours:.1} ms, image {theirs:.1} ms (clone {clone:.1} ms included)"
        );
    }
}
