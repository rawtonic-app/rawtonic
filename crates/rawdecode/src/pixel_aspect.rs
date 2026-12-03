//! Non-square photosites (frame version 4, `source_frame`): a few sensors
//! sample one axis more densely than the other, so their raw frame shows
//! the scene squashed. The Nikon D1X records 4028 × 1324 photosites for a
//! 3:2 scene (pixel aspect 1:2), the Kodak DC120 848 × 976 for a 4:3 one.
//! A DNG says so in its DefaultScale tag (horizontal, vertical); rawler's
//! camera data keep the same numbers for those bodies' own formats.
//!
//! The development stretches the developed frame once, after the demosaic
//! and before anything that works in the photo's pixels, so that every
//! later step (crop, masks, lens geometry, export) sees square pixels.
//! Only the aspect ratio is corrected, by enlarging the more sparsely
//! sampled axis, as LibRaw does: the D1X develops 4012 × 2616 (LibRaw
//! 4024 × 2648 without the default crop). A DNG's uniform scale (DefaultScale
//! below 1 on both axes with a BestQualityScale above 1) only names a
//! smaller default output size and changes nothing here: no photo loses
//! resolution at decode (export sizes are the export's choice).

use image::{DynamicImage, ImageBuffer, Rgb};
use rawler::RawImage;
use rayon::prelude::*;

/// The largest stretch read as a pixel aspect; a larger one is a broken
/// tag, not a sensor, and is ignored.
const LARGEST: f64 = 4.0;

/// How the development stretches the frame to square pixels: width and
/// height factors as reduced fractions (numerator, denominator). At most
/// one axis is stretched and never shrunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PixelStretch {
    pub x: (u32, u32),
    pub y: (u32, u32),
}

impl Default for PixelStretch {
    fn default() -> Self {
        Self::SQUARE
    }
}

impl PixelStretch {
    /// Square photosites: no stretch.
    pub const SQUARE: Self = Self {
        x: (1, 1),
        y: (1, 1),
    };

    /// The stretch for a DNG-style DefaultScale: `horizontal` and
    /// `vertical` as (numerator, denominator). Square where both are equal,
    /// a fraction is degenerate or the ratio exceeds `LARGEST`.
    pub fn from_default_scale(horizontal: (u32, u32), vertical: (u32, u32)) -> Self {
        let ((hn, hd), (vn, vd)) = (horizontal, vertical);
        if hn == 0 || hd == 0 || vn == 0 || vd == 0 {
            return Self::SQUARE;
        }
        // horizontal / vertical = (hn · vd) / (hd · vn).
        let (wide, tall) = (u64::from(hn) * u64::from(vd), u64::from(hd) * u64::from(vn));
        if wide == tall || wide.max(tall) as f64 / wide.min(tall) as f64 > LARGEST {
            return Self::SQUARE;
        }
        let reduce = |n: u64, d: u64| {
            let g = gcd(n, d);
            let (n, d) = (n / g, d / g);
            match (u32::try_from(n), u32::try_from(d)) {
                (Ok(n), Ok(d)) => Some((n, d)),
                _ => None,
            }
        };
        let stretched = if wide > tall {
            reduce(wide, tall).map(|x| Self { x, y: (1, 1) })
        } else {
            reduce(tall, wide).map(|y| Self { x: (1, 1), y })
        };
        stretched.unwrap_or(Self::SQUARE)
    }

    /// The stretch of a decoded (or dummy-decoded) `raw_image`: a DNG's
    /// DefaultScale tag (none: square), else the camera data's.
    pub fn of(raw_image: &RawImage, decoder: &dyn rawler::decoders::Decoder) -> Self {
        if decoder.format_hint() == rawler::decoders::FormatHint::DNG {
            return dng_default_scale(decoder)
                .map_or(Self::SQUARE, |(h, v)| Self::from_default_scale(h, v));
        }
        let [[hn, hd], [vn, vd]] = raw_image.camera.default_scale.0;
        Self::from_default_scale((hn, hd), (vn, vd))
    }

    pub fn is_square(&self) -> bool {
        *self == Self::SQUARE
    }

    /// A width of `w` photosites in developed pixels.
    pub fn width(&self, w: usize) -> usize {
        scaled(w, self.x)
    }

    /// A height of `h` photosites in developed pixels.
    pub fn height(&self, h: usize) -> usize {
        scaled(h, self.y)
    }

    /// A rectangle (x, y, width, height) of photosites in developed pixels:
    /// its size as the development stretches it.
    pub fn rect(&self, [x, y, w, h]: [usize; 4]) -> [usize; 4] {
        [
            scaled(x, self.x),
            scaled(y, self.y),
            self.width(w),
            self.height(h),
        ]
    }

    /// `image` (unoriented developed RGB) stretched to square pixels.
    pub fn apply(&self, image: DynamicImage) -> DynamicImage {
        if self.is_square() {
            return image;
        }
        let rgb = match image {
            DynamicImage::ImageRgb32F(rgb) => rgb,
            other => other.into_rgb32f(),
        };
        let (w, h) = (rgb.width() as usize, rgb.height() as usize);
        let (nw, nh) = (self.width(w), self.height(h));
        let data = rgb.into_raw();
        let out = if nh != h {
            stretch_rows(&data, w, h, nh)
        } else if nw != w {
            stretch_columns(&data, w, h, nw)
        } else {
            data
        };
        let (nw, nh) = if nh != h { (w, nh) } else { (nw, h) };
        DynamicImage::ImageRgb32F(
            ImageBuffer::<Rgb<f32>, _>::from_raw(nw as u32, nh as u32, out)
                .expect("stretched size matches its samples"),
        )
    }

    /// `mask` (unoriented single-channel mask) stretched to square pixels
    /// without softening its binary flags.
    pub fn apply_mask(&self, mask: image::GrayImage) -> image::GrayImage {
        if self.is_square() {
            return mask;
        }
        let (w, h) = (mask.width() as usize, mask.height() as usize);
        let (nw, nh) = (self.width(w), self.height(h));
        if w == 0 || h == 0 || (nw == w && nh == h) {
            return mask;
        }
        let src = mask.as_raw();
        let mut out = vec![0u8; nw * nh];
        out.par_chunks_mut(nw).enumerate().for_each(|(oy, row)| {
            let sy = (oy * h / nh).min(h - 1);
            let src_row = &src[sy * w..(sy + 1) * w];
            for (ox, dst) in row.iter_mut().enumerate() {
                let sx = (ox * w / nw).min(w - 1);
                *dst = src_row[sx];
            }
        });
        image::GrayImage::from_raw(nw as u32, nh as u32, out)
            .expect("stretched mask size matches its samples")
    }
}

fn gcd(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a.max(1)
}

fn scaled(v: usize, (n, d): (u32, u32)) -> usize {
    ((v as u64 * u64::from(n) + u64::from(d) / 2) / u64::from(d)) as usize
}

/// A DNG's DefaultScale (horizontal, vertical), from its raw IFD.
fn dng_default_scale(decoder: &dyn rawler::decoders::Decoder) -> Option<((u32, u32), (u32, u32))> {
    let ifd = decoder.ifd(rawler::decoders::WellKnownIFD::Raw).ok()??;
    match &ifd.get_entry(rawler::tags::DngTag::DefaultScale)?.value {
        rawler::formats::tiff::Value::Rational(v) if v.len() >= 2 => {
            Some(((v[0].n, v[0].d), (v[1].n, v[1].d)))
        }
        _ => None,
    }
}

/// The four source samples and Catmull-Rom weights of each of `out`
/// positions along an axis of `len` samples (pixel centres aligned).
fn taps(len: usize, out: usize) -> Vec<([usize; 4], [f32; 4])> {
    let step = len as f64 / out as f64;
    let last = len as isize - 1;
    (0..out)
        .map(|o| {
            let src = (o as f64 + 0.5) * step - 0.5;
            let i = src.floor();
            let t = (src - i) as f32;
            let i = i as isize;
            let at = |k: isize| (i + k).clamp(0, last) as usize;
            let (t2, t3) = (t * t, t * t * t);
            let weights = [
                0.5 * (-t3 + 2.0 * t2 - t),
                0.5 * (3.0 * t3 - 5.0 * t2 + 2.0),
                0.5 * (-3.0 * t3 + 4.0 * t2 + t),
                0.5 * (t3 - t2),
            ];
            ([at(-1), at(0), at(1), at(2)], weights)
        })
        .collect()
}

/// A Catmull-Rom sample of four taps, kept within their range: no new
/// extremes (ringing) at edges, as the lens warp's sampling.
#[inline]
fn sample(values: [f32; 4], weights: [f32; 4]) -> f32 {
    let v = values[0] * weights[0]
        + values[1] * weights[1]
        + values[2] * weights[2]
        + values[3] * weights[3];
    let lo = values.iter().copied().fold(f32::INFINITY, f32::min);
    let hi = values.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    v.clamp(lo, hi)
}

/// RGB rows of width `w` resampled from `h` to `nh` rows.
fn stretch_rows(data: &[f32], w: usize, h: usize, nh: usize) -> Vec<f32> {
    let row = w * 3;
    let taps = taps(h, nh);
    let mut out = vec![0.0f32; row * nh];
    out.par_chunks_mut(row)
        .zip(taps.par_iter())
        .for_each(|(dst, (rows, weights))| {
            let src = rows.map(|r| &data[r * row..(r + 1) * row]);
            for (i, d) in dst.iter_mut().enumerate() {
                *d = sample([src[0][i], src[1][i], src[2][i], src[3][i]], *weights);
            }
        });
    out
}

/// RGB rows resampled from width `w` to `nw`.
fn stretch_columns(data: &[f32], w: usize, h: usize, nw: usize) -> Vec<f32> {
    let taps = taps(w, nw);
    let mut out = vec![0.0f32; nw * 3 * h];
    out.par_chunks_mut(nw * 3)
        .zip(data.par_chunks(w * 3))
        .for_each(|(dst, src)| {
            for (o, (cols, weights)) in taps.iter().enumerate() {
                for c in 0..3 {
                    dst[o * 3 + c] = sample(cols.map(|x| src[x * 3 + c]), *weights);
                }
            }
        });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_scale_becomes_a_stretch_of_one_axis() {
        // Nikon D1X: DefaultScale 3/4, 3/2 (half as many rows per height).
        let d1x = PixelStretch::from_default_scale((3, 4), (3, 2));
        assert_eq!(
            d1x,
            PixelStretch {
                x: (1, 1),
                y: (2, 1)
            }
        );
        assert_eq!(d1x.rect([5, 6, 4012, 1308]), [5, 12, 4012, 2616]);
        // Kodak DC120: 80/52 wide.
        let dc120 = PixelStretch::from_default_scale((80, 52), (1, 1));
        assert_eq!(
            dc120,
            PixelStretch {
                x: (20, 13),
                y: (1, 1)
            }
        );
        assert_eq!(dc120.width(832), 1280);
        // A uniform scale (a smaller default size) is no aspect.
        assert!(PixelStretch::from_default_scale((1, 2), (1, 2)).is_square());
        assert!(PixelStretch::from_default_scale((1, 1), (1, 1)).is_square());
        // Broken tags.
        assert!(PixelStretch::from_default_scale((0, 1), (1, 1)).is_square());
        assert!(PixelStretch::from_default_scale((1, 0), (1, 1)).is_square());
        assert!(PixelStretch::from_default_scale((10, 1), (1, 1)).is_square());
    }

    fn image(w: u32, h: u32, f: impl Fn(u32, u32) -> f32) -> DynamicImage {
        DynamicImage::ImageRgb32F(ImageBuffer::from_fn(w, h, |x, y| {
            let v = f(x, y);
            Rgb([v, 2.0 * v, -v])
        }))
    }

    /// A synthetic 2:1 frame (pixels twice as tall as wide in the scene):
    /// the stretch doubles its rows, keeps flat areas and steps exact (no
    /// ringing) and puts each row's content where it lies in the scene.
    #[test]
    fn a_two_to_one_frame_is_stretched_to_square_pixels() {
        let stretch = PixelStretch {
            x: (1, 1),
            y: (2, 1),
        };
        let step = image(6, 8, |_, y| if y < 4 { 0.25 } else { 1.0 });
        let out = stretch.apply(step).into_rgb32f();
        assert_eq!(out.dimensions(), (6, 16));
        for y in 0..16 {
            let v = out.get_pixel(3, y).0;
            assert_eq!(v[1], 2.0 * v[0]);
            assert_eq!(v[2], -v[0]);
            assert!((0.25..=1.0).contains(&v[0]), "{y} {v:?}");
            if y < 5 {
                assert_eq!(v[0], 0.25, "{y}");
            }
            if y > 10 {
                assert_eq!(v[0], 1.0, "{y}");
            }
        }
        // A linear ramp stays linear (Catmull-Rom is exact on it) inside.
        let ramp = image(2, 10, |_, y| y as f32);
        let out = stretch.apply(ramp).into_rgb32f();
        for y in 3..17 {
            let expected = (y as f32 + 0.5) / 2.0 - 0.5;
            assert!((out.get_pixel(0, y).0[0] - expected).abs() < 1e-5, "{y}");
        }
        // Columns, the same way.
        let wide = PixelStretch {
            x: (3, 2),
            y: (1, 1),
        };
        let out = wide.apply(image(8, 3, |x, _| x as f32)).into_rgb32f();
        assert_eq!(out.dimensions(), (12, 3));
        for x in 2..10 {
            let expected = (x as f32 + 0.5) * 8.0 / 12.0 - 0.5;
            assert!((out.get_pixel(x, 1).0[0] - expected).abs() < 1e-5, "{x}");
        }
        // Square: the very image.
        let same = image(4, 4, |x, y| (x * y) as f32);
        assert_eq!(PixelStretch::SQUARE.apply(same.clone()), same);
    }

    /// Only the D1X and the DC120 carry a pixel aspect in rawler's camera
    /// data; `source_frame::changes` lists their formats (NEF, KDC) beside
    /// DNG. A camera added with one needs its format there too.
    #[test]
    fn the_cameras_with_a_pixel_aspect_are_known() {
        let mut found: Vec<String> = rawler::global_loader()
            .get_cameras()
            .values()
            .filter(|camera| {
                let [[hn, hd], [vn, vd]] = camera.default_scale.0;
                !PixelStretch::from_default_scale((hn, hd), (vn, vd)).is_square()
            })
            .map(|camera| format!("{} {}", camera.make, camera.model))
            .collect();
        found.sort();
        found.dedup();
        assert_eq!(
            found,
            [
                "Eastman Kodak Company Kodak DC120 ZOOM Digital Camera",
                "NIKON CORPORATION NIKON D1X"
            ]
        );
    }
}

/// Local camera fixtures only; never check photographs into the repo.
#[cfg(test)]
mod fixture_tests {
    use crate::raw_processing::{DecodeOptions, develop_raw_image, developed_frame};
    use crate::source_frame::{VERSION, frame};
    use rawler::rawsource::RawSource;

    /// Every file of the fixture folder develops at the size its frame
    /// tells, in every frame version; files with non-square photosites
    /// develop square pixels from version 4 only (also in the fast
    /// development), every other file as in version 3.
    #[test]
    #[ignore = "requires RAWTONIC_RAW_FIXTURES pointing to a local sample directory"]
    fn non_square_photosites_develop_square_pixels_from_version_4() {
        let dir = std::env::var("RAWTONIC_RAW_FIXTURES").expect("local fixture directory");
        let mut stretched = 0;
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            let source = RawSource::new_from_slice(&bytes);
            let (Some(old), Some(new)) = (frame(&source, VERSION - 1), frame(&source, VERSION))
            else {
                continue;
            };
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            for (version, frame) in [(VERSION - 1, old), (VERSION, new)] {
                let developed = develop_raw_image(
                    &bytes,
                    &DecodeOptions {
                        frame_version: version,
                        ..Default::default()
                    },
                )
                .unwrap();
                let size = (developed.width(), developed.height());
                assert_eq!(size, frame.size(), "{name} v{version}");
                assert_eq!(
                    developed_frame(&source, version).and_then(|f| f.size),
                    Some(size),
                    "{name} v{version}"
                );
                let fast = develop_raw_image(
                    &bytes,
                    &DecodeOptions {
                        frame_version: version,
                        fast_demosaic: true,
                        ..Default::default()
                    },
                )
                .unwrap();
                let aspect = |w: u32, h: u32| f64::from(w) / f64::from(h);
                assert!(
                    (aspect(fast.width(), fast.height()) / aspect(size.0, size.1) - 1.0).abs()
                        < 0.01,
                    "{name} v{version}: fast {}x{} vs {size:?}",
                    fast.width(),
                    fast.height()
                );
            }
            if new.stretch.is_square() {
                assert_eq!(old, new, "{name}");
            } else {
                assert_ne!(old.size(), new.size(), "{name}");
                println!(
                    "{name}: {:?} -> {:?} ({:?})",
                    old.size(),
                    new.size(),
                    new.stretch
                );
                stretched += 1;
            }
        }
        assert!(stretched > 0, "no file with non-square photosites");
    }

    /// A DNG converted from a file with non-square photosites (rawler's
    /// writer stores the camera data's DefaultScale, as Adobe's converter
    /// does) is stretched by its tag alike. The DNGs are written into
    /// `RAWTONIC_DNG_OUT`.
    #[test]
    #[ignore = "requires RAWTONIC_RAW_FIXTURES and RAWTONIC_DNG_OUT (local folders)"]
    fn a_dng_is_stretched_by_its_default_scale() {
        let dir = std::env::var("RAWTONIC_RAW_FIXTURES").expect("local fixture directory");
        let out = std::path::PathBuf::from(
            std::env::var("RAWTONIC_DNG_OUT").expect("folder for the converted DNGs"),
        );
        let mut converted = 0;
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let Ok(source) = RawSource::new(&path) else {
                continue;
            };
            let Some(original) = frame(&source, VERSION) else {
                continue;
            };
            if original.stretch.is_square() {
                continue;
            }
            let name = path.file_stem().unwrap().to_string_lossy().into_owned();
            let dng_path = out.join(format!("{name}.dng"));
            // Converted in memory, then written in one step and never over
            // an existing file (an original in that folder).
            let mut dng_bytes = std::io::Cursor::new(Vec::new());
            rawler::dng::convert::convert_raw_file(
                &path,
                &mut dng_bytes,
                &rawler::dng::convert::ConvertParams::default(),
            )
            .unwrap();
            std::io::Write::write_all(
                &mut std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&dng_path)
                    .expect("RAWTONIC_DNG_OUT must not hold a DNG of that name"),
                &dng_bytes.into_inner(),
            )
            .unwrap();
            let dng = RawSource::new(&dng_path).unwrap();
            let (old, new) = (
                frame(&dng, VERSION - 1).unwrap(),
                frame(&dng, VERSION).unwrap(),
            );
            assert_eq!(new.stretch, original.stretch, "{name}");
            assert!(old.stretch.is_square(), "{name}");
            let aspect = |(w, h): (u32, u32)| f64::from(w) / f64::from(h);
            assert!(
                (aspect(new.size()) / aspect(original.size()) - 1.0).abs() < 0.01,
                "{name}: {:?} vs {:?}",
                new.size(),
                original.size()
            );
            let developed = develop_raw_image(
                &std::fs::read(&dng_path).unwrap(),
                &DecodeOptions {
                    frame_version: VERSION,
                    ..Default::default()
                },
            )
            .unwrap();
            assert_eq!(
                (developed.width(), developed.height()),
                new.size(),
                "{name}"
            );
            println!("{name}.dng: {:?} -> {:?}", old.size(), new.size());
            converted += 1;
        }
        assert!(converted > 0, "no file with non-square photosites");
    }
}
