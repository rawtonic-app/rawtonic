//! Analysis scopes of the shown frame: histogram, waveform, RGB parade and
//! vectorscope. Their input is the renderer's `analytics_output`
//! (shader.wgsl): the displayed frame's 8-bit values in the shown output
//! space, without the clipping warnings or the colour range view. Every
//! scope counts every pixel, so a clipped one-pixel column always shows.
//!
//! Luma and the colour differences use the shown space's own weights (its
//! Y row of RGB → XYZ: Rec.709 for sRGB, the P3, Adobe RGB or ProPhoto
//! primaries for those spaces), applied to the encoded values as video
//! scopes do (Y′ = Kr·R′ + Kg·G′ + Kb·B′, Cb = (B′ − Y′) / 2(1 − Kb),
//! Cr = (R′ − Y′) / 2(1 − Kr)).
//!
//! The vectorscope can be counted at twice its scale ([`ScopeView`]), shows
//! in which hues saturated pixels clip (its rim gauge) and carries a skin
//! range around its skin line. [`sample_points`] reads blocks of the same
//! frame for the pointer's ring and the sample points, so they land where
//! the trace of their pixels is.

use crate::mask_generation::MaskBitmap;
use crate::output_color_space::{OutputColorSpace, PCS_D50};
use image::DynamicImage;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::sync::OnceLock;

/// Width and height of the waveform, parade and vectorscope images.
pub const SCOPE_SIZE: usize = 256;
/// Width of each channel's strip in the parade, and the gap between them.
pub const PARADE_STRIP: usize = 82;
pub const PARADE_GAP: usize = 5;
/// Pixels per unit of Cb or Cr in the vectorscope: the most saturated
/// colours (|C| up to 0.61: ProPhoto green and magenta; Rec.709 green 0.60)
/// stay inside radius 123 of 128.
pub const VECTORSCOPE_SCALE: f32 = 200.0;
/// The skin line of Rec.709 component scopes, degrees counter-clockwise from
/// +Cb (where the light and dark skin patches of the usual test charts fall).
const SKIN_LINE_REC709_DEGREES: f64 = 123.0;
/// The skin range of Rec.709 component scopes (VSC1): the 5th and 95th
/// percentile of the hues of the 100 people of NIST's skin reflectance data
/// set (Cooksey, Allen and Tsai, J. Res. NIST 122:26, 2017), each lit by D65
/// and encoded in sRGB: 90 of the 100 lie within it (carried into Display
/// P3, Adobe RGB and ProPhoto as the skin line: 90, 86 and 83 of their own
/// hues there, before 8-bit rounding), all within 116°–136°, the median at
/// 128.3°. The hue of a reflectance does not change with
/// exposure (the sRGB curve is a power law above its foot), so the range
/// holds for light and dark skin alike
/// (notes: reference/skin-range-vsc1-2026-11-30.md).
const SKIN_RANGE_REC709_DEGREES: [f64; 2] = [121.07, 133.31];
/// How saturated skin gets: the 95th percentile of the same 100 people's
/// Cb/Cr radius per unit of luma (95 of them within it; also independent of
/// exposure). The range is drawn out to the radius of skin at full luma.
const SKIN_RANGE_CHROMA_PER_LUMA: f64 = 0.213;
/// Hue bins of the rim gauge: 5° each, counter-clockwise from +Cb.
pub const RIM_BINS: usize = 72;
/// A clipped pixel counts on the rim from this Cb/Cr radius on (8 pixels of
/// the vectorscope at 1×): a clipped highlight that keeps a tint (a clipped
/// skin highlight sits near 0.09) counts, a clipped near-neutral white does
/// not (the histogram's triangles show that one).
const RIM_MIN_CHROMA: f32 = 0.04;
/// The bits of a scope frame's alpha that mark a clipped channel (bits 2–4
/// highlights, 5–7 shadows; [`ClippedSides::from_marks`]).
const CHANNEL_MARKS: u8 = 0b1111_1100;

/// Whether some pixel clips each side of the tone range, and in which of
/// red, green and blue: the clipping warnings' own tests (`shader.wgsl`
/// `clipping_channels`: a channel below 0.002 or above 0.998 before the
/// output encoding, in the output or proofed space), whether a warning is on
/// or not.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ClippedSides {
    pub shadows: bool,
    pub highlights: bool,
    pub shadow_channels: [bool; 3],
    pub highlight_channels: [bool; 3],
}

impl ClippedSides {
    /// From the OR of every pixel's `analytics_output` alpha: bit 0
    /// shadows, bit 1 highlights, bits 2–4 the highlight channels, bits 5–7
    /// the shadow channels.
    pub fn from_marks(marks: u8) -> Self {
        Self {
            shadows: marks & 1 != 0,
            highlights: marks & 2 != 0,
            highlight_channels: std::array::from_fn(|c| marks & (4 << c) != 0),
            shadow_channels: std::array::from_fn(|c| marks & (32 << c) != 0),
        }
    }

    /// The sides and channels clipped in either.
    pub fn union(self, other: Self) -> Self {
        Self {
            shadows: self.shadows || other.shadows,
            highlights: self.highlights || other.highlights,
            shadow_channels: std::array::from_fn(|c| {
                self.shadow_channels[c] || other.shadow_channels[c]
            }),
            highlight_channels: std::array::from_fn(|c| {
                self.highlight_channels[c] || other.highlight_channels[c]
            }),
        }
    }
}

/// Luma and colour-difference weights of the space the scopes read.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScopeSpace {
    pub kr: f64,
    pub kg: f64,
    pub kb: f64,
}

impl ScopeSpace {
    /// The weights of `space`: the Y row of its RGB → XYZ matrix.
    pub fn of(space: OutputColorSpace) -> Self {
        let [kr, kg, kb] = space.to_xyz()[1];
        Self { kr, kg, kb }
    }

    pub fn luma(&self, [r, g, b]: [f64; 3]) -> f64 {
        self.kr * r + self.kg * g + self.kb * b
    }

    /// (Cb, Cr) of encoded values in 0–1, each in −0.5…0.5.
    pub fn chroma(&self, rgb: [f64; 3]) -> (f64, f64) {
        let y = self.luma(rgb);
        (
            (rgb[2] - y) / (2.0 * (1.0 - self.kb)),
            (rgb[0] - y) / (2.0 * (1.0 - self.kr)),
        )
    }

    /// Encoded values of luma `y` and colour differences (cb, cr).
    fn rgb_of(&self, y: f64, cb: f64, cr: f64) -> [f64; 3] {
        let r = y + 2.0 * (1.0 - self.kr) * cr;
        let b = y + 2.0 * (1.0 - self.kb) * cb;
        let g = (y - self.kr * r - self.kb * b) / self.kg;
        [r, g, b]
    }
}

/// The 8-bit RGB of `image` and its channel count; floats are rounded as
/// an 8-bit store rounds them.
fn rgb8(image: &DynamicImage) -> (Cow<'_, [u8]>, usize) {
    match image {
        DynamicImage::ImageRgb8(rgb) => (Cow::Borrowed(rgb.as_raw().as_slice()), 3),
        DynamicImage::ImageRgba8(rgba) => (Cow::Borrowed(rgba.as_raw().as_slice()), 4),
        DynamicImage::ImageRgb32F(f) => (
            Cow::Owned(
                f.as_raw()
                    .iter()
                    .map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
                    .collect(),
            ),
            3,
        ),
        _ => (Cow::Owned(image.to_rgb8().into_raw()), 3),
    }
}

/// The scopes' own view options, which the frame does not set (VSC1): the
/// vectorscope's zoom. The default counts them as they always were.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ScopeView {
    /// 2: the vectorscope at twice its scale (colours beyond its circle are
    /// left out); anything else: 1.
    pub vectorscope_zoom: u8,
}

impl Default for ScopeView {
    fn default() -> Self {
        Self {
            vectorscope_zoom: 1,
        }
    }
}

impl ScopeView {
    /// The vectorscope's zoom: 1 or 2.
    pub fn zoom(&self) -> u8 {
        if self.vectorscope_zoom == 2 { 2 } else { 1 }
    }
}

/// Per-code weight tables of one luma or colour-difference sum.
struct Weights([[f32; 256]; 3]);

impl Weights {
    fn new(k: [f64; 3]) -> Self {
        Self(std::array::from_fn(|c| {
            std::array::from_fn(|v| (k[c] * v as f64) as f32)
        }))
    }

    fn sum(&self, r: u8, g: u8, b: u8) -> f32 {
        self.0[0][r as usize] + self.0[1][g as usize] + self.0[2][b as usize]
    }
}

/// Lookup tables of a space: luma in codes, Cb and Cr in vectorscope pixels
/// at the vectorscope's zoom.
struct Tables {
    luma: Weights,
    cb: Weights,
    cr: Weights,
    zoom: f32,
}

impl Tables {
    fn new(space: ScopeSpace) -> Self {
        Self::zoomed(space, 1)
    }

    fn zoomed(space: ScopeSpace, zoom: u8) -> Self {
        let ScopeSpace { kr, kg, kb } = space;
        let scale = VECTORSCOPE_SCALE as f64 * f64::from(zoom);
        let cb_scale = scale / 255.0 / (2.0 * (1.0 - kb));
        let cr_scale = scale / 255.0 / (2.0 * (1.0 - kr));
        Self {
            luma: Weights::new([kr, kg, kb]),
            cb: Weights::new([-kr * cb_scale, -kg * cb_scale, (1.0 - kb) * cb_scale]),
            cr: Weights::new([(1.0 - kr) * cr_scale, -kg * cr_scale, -kb * cr_scale]),
            zoom: f32::from(zoom),
        }
    }

    fn luma(&self, r: u8, g: u8, b: u8) -> usize {
        (self.luma.sum(r, g, b).round() as usize).min(255)
    }

    /// The vectorscope pixel of a colour (x right = +Cb, y down = −Cr), the
    /// nearest one: neutrals are always pixel (128, 128). At 1× a colour
    /// beyond radius 127 sits on it (none of the shown spaces reaches it);
    /// zoomed in, one beyond the shown circle has none.
    fn vector_bin(&self, r: u8, g: u8, b: u8) -> Option<usize> {
        let mut cb = self.cb.sum(r, g, b);
        let mut cr = self.cr.sum(r, g, b);
        let radius_sq = cb * cb + cr * cr;
        if radius_sq > 127.0 * 127.0 {
            if self.zoom > 1.0 {
                return None;
            }
            let scale = 127.0 / radius_sq.sqrt();
            cb *= scale;
            cr *= scale;
        }
        let half = (SCOPE_SIZE / 2) as f32;
        let x = (half + cb).round().clamp(0.0, 255.0) as usize;
        let y = (half - cr).round().clamp(0.0, 255.0) as usize;
        Some(y * SCOPE_SIZE + x)
    }

    /// The rim gauge's hue bin of a colour, or `None` below the gauge's
    /// saturation floor: its vectorscope pixel at 1× looked up in
    /// [`rim_bins`].
    fn rim_bin(&self, r: u8, g: u8, b: u8) -> Option<usize> {
        let cb = self.cb.sum(r, g, b) / self.zoom;
        let cr = self.cr.sum(r, g, b) / self.zoom;
        let half = (SCOPE_SIZE / 2) as f32;
        let x = (half + cb).round().clamp(0.0, 255.0) as usize;
        let y = (half - cr).round().clamp(0.0, 255.0) as usize;
        let bin = rim_bins()[y * SCOPE_SIZE + x];
        (usize::from(bin) < RIM_BINS).then_some(usize::from(bin))
    }
}

/// Per vectorscope pixel at 1×, its hue bin of the rim gauge (5° each,
/// counter-clockwise from +Cb), or `u8::MAX` within [`RIM_MIN_CHROMA`] of
/// the centre.
fn rim_bins() -> &'static [u8] {
    static BINS: OnceLock<Vec<u8>> = OnceLock::new();
    BINS.get_or_init(|| {
        let half = (SCOPE_SIZE / 2) as f32;
        let floor = RIM_MIN_CHROMA * VECTORSCOPE_SCALE;
        (0..SCOPE_SIZE * SCOPE_SIZE)
            .map(|i| {
                let cb = (i % SCOPE_SIZE) as f32 - half;
                let cr = half - (i / SCOPE_SIZE) as f32;
                if cb.hypot(cr) < floor {
                    return u8::MAX;
                }
                let degrees = cr.atan2(cb).to_degrees().rem_euclid(360.0);
                ((degrees / (360.0 / RIM_BINS as f32)) as usize).min(RIM_BINS - 1) as u8
            })
            .collect()
    })
}

/// Partial sums for the display reducer. Preserve the CPU addition order
/// even on GPUs that reassociate chains of floating point additions.
/// Each plane holds 256² red + green sums, then 256 blue terms. The final
/// table maps the 1× vectorscope pixel to its clipping gauge bin.
pub fn reduction_tables(space: ScopeSpace) -> Vec<f32> {
    let tables = Tables::new(space);
    let mut data = Vec::with_capacity(3 * (65536 + 256) + 65536);
    for Weights([red, green, blue]) in [tables.luma, tables.cb, tables.cr] {
        for r in red {
            data.extend(green.iter().map(|g| r + g));
        }
        data.extend(blue);
    }
    data.extend(rim_bins().iter().map(|&bin| f32::from(bin)));
    data
}

/// Counts per 8-bit code of each channel and of luma, over every pixel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistogramCounts {
    pub red: [u32; 256],
    pub green: [u32; 256],
    pub blue: [u32; 256],
    pub luma: [u32; 256],
}

impl HistogramCounts {
    fn zero() -> Self {
        Self {
            red: [0; 256],
            green: [0; 256],
            blue: [0; 256],
            luma: [0; 256],
        }
    }

    fn add(mut self, other: Self) -> Self {
        for i in 0..256 {
            self.red[i] += other.red[i];
            self.green[i] += other.green[i];
            self.blue[i] += other.blue[i];
            self.luma[i] += other.luma[i];
        }
        self
    }
}

pub fn histogram_counts(image: &DynamicImage, space: ScopeSpace) -> HistogramCounts {
    histogram_counts_within(image, space, None)
}

/// Steps of a mask's weight in the scopes: a pixel counts in sixteenths of
/// a pixel, so a full mask counts every pixel exactly once and a soft edge
/// counts in steps of 1/16 (finer would overflow the 32-bit counts of a
/// large frame).
pub const MASK_WEIGHT_STEPS: u32 = 16;

/// A scope frame's layer masks by layer id, each at the frame's size: the
/// scopes can be limited to one of them ([`ScopeWeights::of_mask`]).
pub type LayerMasks = std::sync::Arc<[(String, std::sync::Arc<MaskBitmap>)]>;

/// Per layer id, clipping marks found under its mask by other renders of a
/// frame (a zoomed drag's block extremes), for scopes limited to that layer.
pub type LayerClipMarks = std::sync::Arc<[(String, ClippedSides)]>;

/// The clipping marks of the pixels a scope limited to `mask` counts (a
/// nonzero weight of [`ScopeWeights::of_mask`], the rule the frame's own
/// count uses): `per_pixel` is each pixel's marks (`analytics_output` alpha,
/// [`ClippedSides::from_marks`]) at the mask's size, row-major. Nothing for
/// another size.
pub fn clip_marks_under(per_pixel: &[u8], mask: &MaskBitmap) -> ClippedSides {
    if mask.as_raw().len() != per_pixel.len() {
        return ClippedSides::default();
    }
    let weights = ScopeWeights::of_mask(mask);
    let marks = per_pixel
        .par_chunks(65_536)
        .zip(weights.weights.par_chunks(65_536))
        .map(|(marks, weights)| {
            marks
                .iter()
                .zip(weights)
                .filter(|(_, w)| **w > 0)
                .fold(0u8, |all, (m, _)| all | m)
        })
        .reduce(|| 0, |a, b| a | b);
    ClippedSides::from_marks(marks)
}

/// Per pixel of a frame, how much the scopes count it (VSC1): a layer's
/// mask in [`MASK_WEIGHT_STEPS`], so the scopes describe what the layer
/// touches and a half-masked pixel counts half.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopeWeights {
    width: u32,
    height: u32,
    weights: Vec<u8>,
    /// Every weight full: a mask over the whole frame.
    full: bool,
}

impl ScopeWeights {
    /// The weights of a layer's mask (its 16-bit coverage when it has one).
    pub fn of_mask(mask: &MaskBitmap) -> Self {
        let steps = MASK_WEIGHT_STEPS;
        let weights: Vec<u8> = match mask.wide() {
            Some(wide) => wide
                .par_iter()
                .map(|&v| ((u32::from(v) * steps + 32_767) / 65_535) as u8)
                .collect(),
            None => mask
                .as_raw()
                .par_iter()
                .map(|&v| ((u32::from(v) * steps + 127) / 255) as u8)
                .collect(),
        };
        let full = weights.par_iter().all(|&w| u32::from(w) == steps);
        Self {
            width: mask.width(),
            height: mask.height(),
            weights,
            full,
        }
    }

    /// Whether they cover `image` pixel for pixel.
    pub fn fit(&self, image: &DynamicImage) -> bool {
        (self.width, self.height) == (image.width(), image.height())
    }

    /// Whether every pixel has full weight (a mask over the whole frame).
    pub fn full(&self) -> bool {
        self.full
    }

    fn row(&self, y: usize) -> &[u8] {
        let width = self.width as usize;
        &self.weights[y * width..(y + 1) * width]
    }
}

/// Weighted counts back in pixels: a full weight is one count.
fn unweight(bins: &mut [u32]) {
    let half = MASK_WEIGHT_STEPS / 2;
    bins.iter_mut()
        .for_each(|c| *c = (*c + half) / MASK_WEIGHT_STEPS);
}

/// [`histogram_counts`] of the pixels `weights` covers, each as much as it
/// covers it (`None`: every pixel once).
pub fn histogram_counts_within(
    image: &DynamicImage,
    space: ScopeSpace,
    weights: Option<&ScopeWeights>,
) -> HistogramCounts {
    let (raw, channels) = rgb8(image);
    let tables = Tables::new(space);
    let Some(weights) = weights.filter(|w| w.fit(image)) else {
        return raw
            .par_chunks(65_536 * channels)
            .fold(HistogramCounts::zero, |mut acc, chunk| {
                for pixel in chunk.chunks_exact(channels) {
                    let (r, g, b) = (pixel[0], pixel[1], pixel[2]);
                    acc.red[r as usize] += 1;
                    acc.green[g as usize] += 1;
                    acc.blue[b as usize] += 1;
                    acc.luma[tables.luma(r, g, b)] += 1;
                }
                acc
            })
            .reduce(HistogramCounts::zero, HistogramCounts::add);
    };
    let mut counts = raw
        .par_chunks(65_536 * channels)
        .zip(weights.weights.par_chunks(65_536))
        .fold(HistogramCounts::zero, |mut acc, (chunk, weights)| {
            for (pixel, &w) in chunk.chunks_exact(channels).zip(weights) {
                if w == 0 {
                    continue;
                }
                let w = u32::from(w);
                let (r, g, b) = (pixel[0], pixel[1], pixel[2]);
                acc.red[r as usize] += w;
                acc.green[g as usize] += w;
                acc.blue[b as usize] += w;
                acc.luma[tables.luma(r, g, b)] += w;
            }
            acc
        })
        .reduce(HistogramCounts::zero, HistogramCounts::add);
    for bins in [
        &mut counts.red,
        &mut counts.green,
        &mut counts.blue,
        &mut counts.luma,
    ] {
        unweight(bins);
    }
    counts
}

/// The clipping marks (`ClippedSides::from_marks`) of the pixels `weights`
/// covers at all, from an RGBA scope frame's alpha (`None` for a frame
/// without it).
pub fn clipped_within(image: &DynamicImage, weights: &ScopeWeights) -> Option<ClippedSides> {
    let DynamicImage::ImageRgba8(rgba) = image else {
        return None;
    };
    if !weights.fit(image) {
        return None;
    }
    let marks = rgba
        .as_raw()
        .par_chunks(4 * 65_536)
        .zip(weights.weights.par_chunks(65_536))
        .map(|(pixels, weights)| {
            pixels
                .as_chunks::<4>()
                .0
                .iter()
                .zip(weights)
                .filter(|(_, w)| **w > 0)
                .fold(0u8, |marks, (pixel, _)| marks | pixel[3])
        })
        .reduce(|| 0, |a, b| a | b);
    Some(ClippedSides::from_marks(marks))
}

/// A histogram's bins (smoothed counts per channel, 1 = the channel's
/// 99th-percentile bin, not capped), the
/// factors that draw them on one scale, and whether each side of the tone
/// range clips somewhere in the image.
#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct HistogramData {
    red: Vec<f32>,
    green: Vec<f32>,
    blue: Vec<f32>,
    luma: Vec<f32>,
    /// Red, green, blue and luma: multiply a channel's bins by its factor
    /// (and cap at 1) to draw all four on one scale; cap the bins at 1 for
    /// a channel on its own scale.
    display_scale: [f32; 4],
    clipped_shadows: bool,
    clipped_highlights: bool,
    /// Which of red, green and blue clip at each side (the renderer's
    /// tests): the colour of a lit clipping triangle (Lightroom's channel
    /// colours).
    shadow_channels: [bool; 3],
    highlight_channels: [bool; 3],
}

/// The histogram of `image` in `space` and the clipping sides the renderer
/// found in it (`clipped`). The inner codes are smoothed for display; codes
/// 0 and 255 keep their own counts, so clipped pixels stay at the ends
/// instead of spreading inwards.
pub fn calculate_histogram_from_image(
    image: &DynamicImage,
    space: ScopeSpace,
    clipped: ClippedSides,
) -> Result<HistogramData, String> {
    calculate_histogram_within(image, space, clipped, None)
}

/// [`calculate_histogram_from_image`] of the pixels `weights` covers
/// ([`histogram_counts_within`]).
pub fn calculate_histogram_within(
    image: &DynamicImage,
    space: ScopeSpace,
    clipped: ClippedSides,
    weights: Option<&ScopeWeights>,
) -> Result<HistogramData, String> {
    let counts = histogram_counts_within(image, space, weights);
    Ok(histogram_from_counts(&counts, clipped))
}

/// Apply the same smoothing and display scales to CPU or GPU counts.
pub fn histogram_from_counts(counts: &HistogramCounts, clipped: ClippedSides) -> HistogramData {
    let smoothed = |bins: [u32; 256]| {
        let mut bins: Vec<f32> = bins.into_iter().map(|c| c as f32).collect();
        smooth_inner(&mut bins, 2.0);
        bins
    };
    let mut channels = [
        smoothed(counts.red),
        smoothed(counts.green),
        smoothed(counts.blue),
        smoothed(counts.luma),
    ];
    // Each channel's bins come on its own scale (1 = its 99th-percentile
    // bin), uncapped: Levels' Auto caps them at 1 itself, and the drawing
    // multiplies them by `display_scale` to put all four on one scale, where
    // a channel with few pixels in a tone stays low beside one with many
    // (every channel counts each pixel once). The inner codes set the shared
    // scale, so a clipped end (a channel blown out or black in most pixels)
    // reaches the top instead of flattening the rest.
    let own = channels.each_ref().map(|bins| histogram_range(bins, 0.99));
    let shared = channels
        .iter()
        .map(|bins| histogram_range(&bins[1..255], 0.99))
        .fold(0.0f32, f32::max);
    let display_scale = own.map(|own| {
        if shared > 1e-6 && own > 1e-6 {
            own / shared
        } else {
            1.0
        }
    });
    for (bins, own) in channels.iter_mut().zip(own) {
        let scale = if own > 1e-6 { 1.0 / own } else { 0.0 };
        for value in bins.iter_mut() {
            *value *= scale;
        }
    }
    let [red, green, blue, luma] = channels;
    HistogramData {
        red,
        green,
        blue,
        luma,
        display_scale,
        clipped_shadows: clipped.shadows,
        clipped_highlights: clipped.highlights,
        shadow_channels: clipped.shadow_channels,
        highlight_channels: clipped.highlight_channels,
    }
}

/// Gaussian smoothing of bins 1–254 among themselves (edges clamped to them).
fn smooth_inner(histogram: &mut [f32], sigma: f32) {
    let len = histogram.len();
    if len < 3 {
        return;
    }
    let radius = (sigma * 3.0).ceil() as i32;
    let kernel: Vec<f32> = (-radius..=radius)
        .map(|x| (-(x * x) as f32 / (2.0 * sigma * sigma)).exp())
        .collect();
    let total: f32 = kernel.iter().sum();
    let original = histogram.to_owned();
    let (first, last) = (1i32, len as i32 - 2);
    for i in first..=last {
        histogram[i as usize] = kernel
            .iter()
            .zip(-radius..=radius)
            .map(|(k, offset)| original[(i + offset).clamp(first, last) as usize] * k)
            .sum::<f32>()
            / total;
    }
}

/// The `percentile_clip` count of `histogram` (a tall bin or two saturate
/// at the top), or its tallest when that one is empty (a few codes filled),
/// so a narrow peak still reaches the top.
fn histogram_range(histogram: &[f32], percentile_clip: f32) -> f32 {
    if histogram.is_empty() {
        return 0.0;
    }
    let mut sorted_data = histogram.to_owned();
    sorted_data.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let clip_index = ((sorted_data.len() - 1) as f32 * percentile_clip).round() as usize;
    let percentile = sorted_data[clip_index.min(sorted_data.len() - 1)];
    if percentile > 1e-6 {
        percentile
    } else {
        sorted_data[sorted_data.len() - 1]
    }
}

/// Which scopes a request wants: all of them, or one mode while dragging.
#[derive(Clone, Copy, Debug)]
struct Wanted {
    rgb: bool,
    luma: bool,
    parade: bool,
    vectorscope: bool,
}

impl Wanted {
    fn of(active_channel: Option<&str>) -> Self {
        let all = active_channel.is_none();
        Self {
            rgb: all || active_channel == Some("rgb"),
            luma: all || active_channel == Some("luma"),
            parade: all || active_channel == Some("parade"),
            vectorscope: all || active_channel == Some("vectorscope"),
        }
    }
}

/// Counts per scope pixel (`SCOPE_SIZE`², row-major). Waveforms: x is the
/// image column (scaled to 256), row 0 is code 255 (100 %), row 255 code 0.
/// The parade holds red, green and blue strips (`PARADE_STRIP` wide,
/// `PARADE_GAP` apart). The vectorscope's centre is neutral, +Cb to the
/// right, +Cr up, `VECTORSCOPE_SCALE` pixels per unit, a colour in its
/// nearest pixel (centres at whole coordinates). `rim` counts per hue bin
/// ([`RIM_BINS`]) the pixels the renderer marked as clipping a channel (the
/// clipping warnings' and the histogram triangles' own test, in an RGBA
/// frame's alpha; none in a frame without one) with a Cb/Cr radius of at
/// least [`RIM_MIN_CHROMA`], from every row (as the clipped ends). Empty
/// when not wanted; the rim goes with the vectorscope.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScopeCounts {
    pub red: Vec<u32>,
    pub green: Vec<u32>,
    pub blue: Vec<u32>,
    pub luma: Vec<u32>,
    pub parade: Vec<u32>,
    pub vectorscope: Vec<u32>,
    pub rim: Vec<u32>,
}

impl ScopeCounts {
    fn zero(wanted: Wanted) -> Self {
        let bins = |on: bool| {
            if on {
                vec![0; SCOPE_SIZE * SCOPE_SIZE]
            } else {
                vec![]
            }
        };
        Self {
            red: bins(wanted.rgb),
            green: bins(wanted.rgb),
            blue: bins(wanted.rgb),
            luma: bins(wanted.luma),
            parade: bins(wanted.parade),
            vectorscope: bins(wanted.vectorscope),
            rim: if wanted.vectorscope {
                vec![0; RIM_BINS]
            } else {
                vec![]
            },
        }
    }

    /// Waveforms counted column by column (`col * 256 + code`) in their
    /// rows (row 0 = code 255).
    fn transposed(mut self) -> Self {
        for bins in [
            &mut self.red,
            &mut self.green,
            &mut self.blue,
            &mut self.luma,
            &mut self.parade,
        ] {
            if bins.is_empty() {
                continue;
            }
            let columns = std::mem::take(bins);
            *bins = (0..SCOPE_SIZE * SCOPE_SIZE)
                .map(|i| columns[(i % SCOPE_SIZE) * SCOPE_SIZE + 255 - i / SCOPE_SIZE])
                .collect();
        }
        self
    }

    fn add(mut self, other: Self) -> Self {
        for (a, b) in [
            (&mut self.red, &other.red),
            (&mut self.green, &other.green),
            (&mut self.blue, &other.blue),
            (&mut self.luma, &other.luma),
            (&mut self.parade, &other.parade),
            (&mut self.vectorscope, &other.vectorscope),
            (&mut self.rim, &other.rim),
        ] {
            a.iter_mut().zip(b).for_each(|(a, b)| *a += b);
        }
        self
    }
}

/// The waveform column of image column `x` of `width`.
pub fn waveform_column(x: usize, width: usize) -> usize {
    (x * SCOPE_SIZE / width).min(SCOPE_SIZE - 1)
}

/// The parade column of image column `x` of `width` in channel `c`'s strip.
pub fn parade_column(x: usize, width: usize, c: usize) -> usize {
    c * (PARADE_STRIP + PARADE_GAP) + (x * PARADE_STRIP / width).min(PARADE_STRIP - 1)
}

pub fn scope_counts(
    image: &DynamicImage,
    space: ScopeSpace,
    active_channel: Option<&str>,
) -> Result<ScopeCounts, String> {
    scope_counts_of_rows(image, space, active_channel, 1)
}

/// [`scope_counts_in_view`] at the default view.
pub fn scope_counts_of_rows(
    image: &DynamicImage,
    space: ScopeSpace,
    active_channel: Option<&str>,
    row_step: usize,
) -> Result<ScopeCounts, String> {
    scope_counts_in_view(image, space, active_channel, row_step, ScopeView::default())
}

/// What [`scope_counts_of_rows`] needs to count one row.
struct Frame<'a> {
    wanted: Wanted,
    tables: &'a Tables,
    columns: &'a [usize],
    parade: &'a [[usize; 3]],
    channels: usize,
}

impl Frame<'_> {
    /// Adds one row's pixels to `acc`: each value once (`WEIGHTED` off), or
    /// as much as `weight` says for its code. A row that is not `sampled`
    /// adds no vectorscope point and skips pixels without a clipped end.
    ///
    /// `MASKED`: each pixel also counts as much as `mask` (the row's
    /// weights, [`ScopeWeights`]) says, nothing outside it.
    #[inline(always)]
    fn count_row<const WEIGHTED: bool, const MASKED: bool>(
        &self,
        acc: &mut ScopeCounts,
        row: &[u8],
        weight: &[u32; 256],
        sampled: bool,
        mask: &[u8],
    ) {
        let wanted = self.wanted;
        for (x, pixel) in row.chunks_exact(self.channels).enumerate() {
            let (r, g, b) = (pixel[0] as usize, pixel[1] as usize, pixel[2] as usize);
            let m = if MASKED { u32::from(mask[x]) } else { 1 };
            if MASKED && m == 0 {
                continue;
            }
            // The rim: every row's pixels the renderer marked as clipping a
            // channel (an RGBA frame's alpha), each once, in its hue.
            if wanted.vectorscope
                && self.channels == 4
                && pixel[3] & CHANNEL_MARKS != 0
                && let Some(bin) = self.tables.rim_bin(r as u8, g as u8, b as u8)
            {
                acc.rim[bin] += m;
            }
            // A row not sampled only adds the ends of the range. A luma of
            // 0 or 255 needs a channel there too (luma lies between the
            // smallest and largest channel).
            if WEIGHTED && !sampled && weight[r] | weight[g] | weight[b] == 0 {
                continue;
            }
            let add = |v: usize| if WEIGHTED { weight[v] * m } else { m };
            // An inner code's weight: a sampled row's vectorscope points.
            let vector_weight = if WEIGHTED { weight[128] * m } else { m };
            // Counted column by column (`col * 256 + code`): neighbouring
            // pixels share a column, so they stay in its 1 KB; `transposed`
            // turns it into rows.
            let col = self.columns[x] * SCOPE_SIZE;
            if wanted.rgb {
                acc.red[col + r] += add(r);
                acc.green[col + g] += add(g);
                acc.blue[col + b] += add(b);
            }
            if wanted.luma {
                let y = self.tables.luma(r as u8, g as u8, b as u8);
                acc.luma[col + y] += add(y);
            }
            if wanted.parade {
                let [pr, pg, pb] = self.parade[x];
                acc.parade[pr * SCOPE_SIZE + r] += add(r);
                acc.parade[pg * SCOPE_SIZE + g] += add(g);
                acc.parade[pb * SCOPE_SIZE + b] += add(b);
            }
            if wanted.vectorscope
                && sampled
                && let Some(bin) = self.tables.vector_bin(r as u8, g as u8, b as u8)
            {
                acc.vectorscope[bin] += vector_weight;
            }
        }
    }
}

/// [`scope_counts`] from every `row_step`-th row (0, `row_step`, …), each
/// of its values counted `row_step` times, an estimate of the whole frame's
/// counts. Every column stays in, and the ends of the range (codes 0 and
/// 255 of the waveforms and the parade) are counted exactly, from every
/// row: a clipped highlight one row high still shows. `row_step` is at
/// least 1 and at most the frame's height. The vectorscope is counted at
/// `view`'s zoom.
pub fn scope_counts_in_view(
    image: &DynamicImage,
    space: ScopeSpace,
    active_channel: Option<&str>,
    row_step: usize,
    view: ScopeView,
) -> Result<ScopeCounts, String> {
    scope_counts_within(image, space, active_channel, row_step, view, None)
}

/// [`scope_counts_in_view`] of the pixels `weights` covers, each as much as
/// it covers it (`None`, or weights of another size: every pixel).
pub fn scope_counts_within(
    image: &DynamicImage,
    space: ScopeSpace,
    active_channel: Option<&str>,
    row_step: usize,
    view: ScopeView,
    weights: Option<&ScopeWeights>,
) -> Result<ScopeCounts, String> {
    let mut counts = scope_counts_weighted(image, space, active_channel, row_step, view, weights)?;
    if weights.is_some_and(|w| w.fit(image)) {
        unweight(&mut counts.rim);
    }
    Ok(counts)
}

/// [`scope_counts_within`] with the rim still in weight units (1/16 of a
/// pixel with a mask), so its shares of a small mask keep their fractions.
fn scope_counts_weighted(
    image: &DynamicImage,
    space: ScopeSpace,
    active_channel: Option<&str>,
    row_step: usize,
    view: ScopeView,
    weights: Option<&ScopeWeights>,
) -> Result<ScopeCounts, String> {
    let weights = weights.filter(|w| w.fit(image));
    let wanted = Wanted::of(active_channel);
    let (width, height) = (image.width() as usize, image.height() as usize);
    if width == 0 || height == 0 {
        return Err("Image has zero dimensions.".to_string());
    }
    let row_step = row_step.clamp(1, height);
    let step = row_step as u32;
    let (raw, channels) = rgb8(image);
    let tables = Tables::zoomed(space, view.zoom());
    let columns: Vec<usize> = (0..width).map(|x| waveform_column(x, width)).collect();
    let parade: Vec<[usize; 3]> = (0..width)
        .map(|x| std::array::from_fn(|c| parade_column(x, width, c)))
        .collect();
    let stride = width * channels;
    // Two bands of rows per thread: each job zeroes and merges its own
    // tables (up to 1.5 MB), so more jobs cost more than they balance.
    // A multiple of `row_step`, so each band starts on a sampled row.
    let rows_per_job = height
        .div_ceil(2 * rayon::current_num_threads())
        .max(1)
        .next_multiple_of(row_step);
    // What a value adds: on a sampled row an inner code stands for
    // `row_step` rows; the ends, read from every row, for one.
    let sampled_weight: [u32; 256] =
        std::array::from_fn(|v| if v == 0 || v == 255 { 1 } else { step });
    let skipped_weight: [u32; 256] = std::array::from_fn(|v| u32::from(v == 0 || v == 255));
    let frame = Frame {
        wanted,
        tables: &tables,
        columns: &columns,
        parade: &parade,
        channels,
    };
    let counts = raw
        .par_chunks(stride * rows_per_job)
        .enumerate()
        .fold(
            || ScopeCounts::zero(wanted),
            |mut acc, (band, rows)| {
                for (i, row) in rows.chunks_exact(stride).enumerate() {
                    let (weight, sampled) = if row_step == 1 || i % row_step == 0 {
                        (&sampled_weight, true)
                    } else {
                        (&skipped_weight, false)
                    };
                    match weights {
                        Some(weights) => {
                            let mask = weights.row(band * rows_per_job + i);
                            if row_step == 1 {
                                frame.count_row::<false, true>(&mut acc, row, weight, true, mask);
                            } else {
                                frame.count_row::<true, true>(&mut acc, row, weight, sampled, mask);
                            }
                        }
                        None if row_step == 1 => {
                            frame.count_row::<false, false>(&mut acc, row, weight, true, &[]);
                        }
                        None => frame.count_row::<true, false>(&mut acc, row, weight, sampled, &[]),
                    }
                }
                acc
            },
        )
        .reduce(|| ScopeCounts::zero(wanted), ScopeCounts::add);
    let mut counts = counts.transposed();
    if weights.is_some() {
        for bins in [
            &mut counts.red,
            &mut counts.green,
            &mut counts.blue,
            &mut counts.luma,
            &mut counts.parade,
            &mut counts.vectorscope,
        ] {
            unweight(bins);
        }
    }
    Ok(counts)
}

/// A vectorscope target: where a primary or secondary at `percent` of full
/// signal lands, in scope pixels.
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct VectorscopeTarget {
    pub name: &'static str,
    pub percent: u8,
    pub x: f32,
    pub y: f32,
}

/// The vectorscope position of encoded values in 0–1.
fn vector_point(space: ScopeSpace, rgb: [f64; 3]) -> (f32, f32) {
    let (cb, cr) = space.chroma(rgb);
    let half = (SCOPE_SIZE / 2) as f64;
    let scale = VECTORSCOPE_SCALE as f64;
    ((half + cb * scale) as f32, (half - cr * scale) as f32)
}

/// The 75 % and 100 % targets of red, yellow, green, cyan, blue, magenta.
pub fn vectorscope_targets(space: ScopeSpace) -> Vec<VectorscopeTarget> {
    const COLOURS: [(&str, [f64; 3]); 6] = [
        ("R", [1.0, 0.0, 0.0]),
        ("Yl", [1.0, 1.0, 0.0]),
        ("G", [0.0, 1.0, 0.0]),
        ("Cy", [0.0, 1.0, 1.0]),
        ("B", [0.0, 0.0, 1.0]),
        ("Mg", [1.0, 0.0, 1.0]),
    ];
    [75u8, 100]
        .into_iter()
        .flat_map(|percent| {
            COLOURS.map(|(name, rgb)| {
                let (x, y) = vector_point(space, rgb.map(|v| v * f64::from(percent) / 100.0));
                VectorscopeTarget {
                    name,
                    percent,
                    x,
                    y,
                }
            })
        })
        .collect()
}

/// The colour of Rec.709 luma `luma` and Cb/Cr radius `chroma` at `degrees`
/// (counter-clockwise from +Cb), carried into `space`: its hue there
/// (degrees) and its radius per unit of luma.
fn carried(space: OutputColorSpace, degrees: f64, luma: f64, chroma: f64) -> (f64, f64) {
    let srgb = ScopeSpace::of(OutputColorSpace::Srgb);
    let angle = degrees.to_radians();
    let encoded = srgb.rgb_of(luma, chroma * angle.cos(), chroma * angle.sin());
    let linear = encoded.map(|v| OutputColorSpace::Srgb.transfer().to_linear(v));
    let m = space.from_linear_srgb();
    let target: [f64; 3] = std::array::from_fn(|r| {
        let v: f64 = (0..3).map(|c| m[r][c] * linear[c]).sum();
        space.transfer().from_linear(v)
    });
    let weights = ScopeSpace::of(space);
    let (cb, cr) = weights.chroma(target);
    (
        cr.atan2(cb).to_degrees(),
        cb.hypot(cr) / weights.luma(target),
    )
}

/// The skin line's angle in `space`, degrees counter-clockwise from +Cb: the
/// hue of a colour on the Rec.709 skin line (123°), carried into `space`.
pub fn skin_line_degrees(space: OutputColorSpace) -> f64 {
    carried(space, SKIN_LINE_REC709_DEGREES, 0.6, 0.1).0
}

/// The skin range of the vectorscope in a space: the hues between which
/// most skin lies and how far out skin at full luma reaches.
#[derive(Serialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SkinRange {
    /// Degrees counter-clockwise from +Cb.
    pub from_degrees: f32,
    pub to_degrees: f32,
    /// Vectorscope pixels at 1×.
    pub radius: f32,
}

/// The Rec.709 skin range ([`SKIN_RANGE_REC709_DEGREES`],
/// [`SKIN_RANGE_CHROMA_PER_LUMA`]) carried into `space`, as the skin line.
pub fn skin_range(space: OutputColorSpace) -> SkinRange {
    let [from, to] = SKIN_RANGE_REC709_DEGREES
        .map(|degrees| carried(space, degrees, 0.6, 0.6 * SKIN_RANGE_CHROMA_PER_LUMA));
    SkinRange {
        from_degrees: from.0 as f32,
        to_degrees: to.0 as f32,
        radius: (from.1.max(to.1) * VECTORSCOPE_SCALE as f64) as f32,
    }
}

/// The mean of a block of a scope frame, where the scopes put its pixels:
/// the pointer's ring and the sample points (VSC1).
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ScopeSample {
    /// Mean R, G and B (0–255) in the frame's space.
    pub rgb: [f32; 3],
    /// Luma (0–255) with the space's weights: where the histogram and the
    /// waveform count it.
    pub luma: f32,
    /// Its place in the vectorscope at 1× (scope pixels, neutral at 128,
    /// 128), not clamped.
    pub vector: [f32; 2],
    /// The mean in sRGB (0–255), clipped to sRGB's range: what the pointer
    /// readout and the colour pickers show.
    pub srgb: [f32; 3],
    /// CIE L*a*b* of the mean colour (D50, the white of the ICC connection
    /// space, as Lab readouts use), not clipped.
    pub lab: [f32; 3],
}

/// Encoded values (0–1) of `space` in sRGB, clipped to its range (as the
/// display patch's readout converts them).
fn srgb_of(space: OutputColorSpace, encoded: [f64; 3]) -> [f64; 3] {
    if space == OutputColorSpace::Srgb {
        return encoded;
    }
    let transfer = space.transfer();
    let linear = encoded.map(|v| transfer.to_linear(v));
    let m = space.to_linear_srgb();
    std::array::from_fn(|r| {
        let v: f64 = (0..3).map(|c| m[r][c] * linear[c]).sum();
        OutputColorSpace::Srgb
            .transfer()
            .from_linear(v.clamp(0.0, 1.0))
    })
}

/// CIE L*a*b* (D50) of encoded values (0–1) of `space`: its linear values
/// through the space's colorants in the D50 connection space (Bradford).
fn lab_d50(space: OutputColorSpace, encoded: [f64; 3]) -> [f64; 3] {
    let transfer = space.transfer();
    let linear = encoded.map(|v| transfer.to_linear(v));
    let colorants = space.pcs_colorants();
    let xyz: [f64; 3] = std::array::from_fn(|r| (0..3).map(|c| colorants[c][r] * linear[c]).sum());
    const DELTA: f64 = 6.0 / 29.0;
    let f = |t: f64| {
        if t > DELTA.powi(3) {
            t.cbrt()
        } else {
            t / (3.0 * DELTA * DELTA) + 4.0 / 29.0
        }
    };
    let [fx, fy, fz] = std::array::from_fn(|i| f(xyz[i] / PCS_D50[i]));
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

/// The samples of `image`, a scope frame in `space`, at `points` (0–1
/// across and down the frame): the mean of the `2 radius + 1` square block
/// centred on the pixel each point falls on, clipped at the frame's edges;
/// `None` for a point outside the frame.
pub fn sample_points(
    image: &DynamicImage,
    space: OutputColorSpace,
    points: &[[f64; 2]],
    radius: u32,
) -> Vec<Option<ScopeSample>> {
    let (width, height) = (image.width(), image.height());
    let (raw, channels) = rgb8(image);
    let weights = ScopeSpace::of(space);
    points
        .iter()
        .map(|&[x, y]| {
            if width == 0 || height == 0 || !(0.0..=1.0).contains(&x) || !(0.0..=1.0).contains(&y) {
                return None;
            }
            let cx = ((x * f64::from(width)).floor() as u32).min(width - 1);
            let cy = ((y * f64::from(height)).floor() as u32).min(height - 1);
            let mut sum = [0u64; 3];
            let mut count = 0u64;
            for py in cy.saturating_sub(radius)..=(cy + radius).min(height - 1) {
                for px in cx.saturating_sub(radius)..=(cx + radius).min(width - 1) {
                    let at = (py as usize * width as usize + px as usize) * channels;
                    for (c, total) in sum.iter_mut().enumerate() {
                        *total += u64::from(raw[at + c]);
                    }
                    count += 1;
                }
            }
            let mean = sum.map(|total| total as f64 / count as f64);
            let (vx, vy) = vector_point(weights, mean.map(|v| v / 255.0));
            let encoded = mean.map(|v| v / 255.0);
            Some(ScopeSample {
                rgb: mean.map(|v| v as f32),
                luma: weights.luma(mean) as f32,
                vector: [vx, vy],
                srgb: srgb_of(space, encoded).map(|v| (v * 255.0) as f32),
                lab: lab_d50(space, encoded).map(|v| v as f32),
            })
        })
        .collect()
}

/// One scope image (`SCOPE_SIZE`² RGBA) as a PNG. The webview decodes it
/// off its main thread (an `<img>`): raw RGBA was ~350 KB of base64 per
/// update for the main thread to parse and unpack, which delayed the live
/// preview frames during drags (notes: parity-gaps/G23-analysis.md, WFT);
/// the PNG as base64 inside the event still cost the main thread ~0.5 ms
/// per RGB update (SCP5), so it is loaded by URL.
/// Fast compression: the update rate (~10/s while dragging) matters more
/// than the bytes; the images are mostly empty or smooth.
fn encode_scope_png(rgba: &[u8]) -> Result<Vec<u8>, String> {
    let mut png = Vec::with_capacity(rgba.len() / 4);
    let mut encoder = png::Encoder::new(&mut png, SCOPE_SIZE as u32, SCOPE_SIZE as u32);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
    writer.write_image_data(rgba).map_err(|e| e.to_string())?;
    writer.finish().map_err(|e| e.to_string())?;
    Ok(png)
}

/// The scope images are PNGs (`encode_scope_png`) of `width` x `height`
/// RGBA, empty for a mode that was not computed. The desktop app serves
/// them to its webview by URL (`scope_images` in src-tauri), never inside
/// an event.
#[derive(Clone)]
pub struct WaveformData {
    pub rgb: Vec<u8>,
    pub luma: Vec<u8>,
    pub parade: Vec<u8>,
    pub vectorscope: Vec<u8>,
    pub width: u32,
    pub height: u32,
    /// Where the vectorscope's 75 % and 100 % targets are (scope pixels at
    /// 1×).
    pub vectorscope_targets: Vec<VectorscopeTarget>,
    /// The skin line, degrees counter-clockwise from +Cb.
    pub skin_line_degrees: f32,
    /// The skin range around it.
    pub skin_range: SkinRange,
    /// The zoom the vectorscope image was counted at (1 or 2).
    pub vectorscope_zoom: u8,
    /// The rim gauge: per hue bin ([`RIM_BINS`]), the share of the frame's
    /// pixels that clip in that hue; empty without the vectorscope.
    pub rim_clipping: Vec<f32>,
    /// Whether the vectorscope image carries a pinned reference trace
    /// (azure for the edit, orange for the reference, white where they overlap).
    pub has_reference: bool,
}

/// Vectorscope bin counts (`SCOPE_SIZE`², row-major) of `image` in `space`
/// at `view`'s zoom, from every row: used to cache a pinned reference photo's
/// trace at scope size (VSC2).
pub fn vectorscope_counts_in_view(
    image: &DynamicImage,
    space: ScopeSpace,
    view: ScopeView,
) -> Result<Vec<u32>, String> {
    scope_counts_in_view(image, space, Some("vectorscope"), 1, view).map(|c| c.vectorscope)
}

/// Converts an 8-bit scope frame from `from` into `to` (via linear sRGB and
/// Bradford adaptation when white points differ), clamping out-of-gamut values
/// to `[0, 1]` and preserving any alpha channel. Used when a cached reference
/// frame was rendered in another output space (e.g. Soft Proof toggled).
pub fn convert_scope_frame(
    image: &DynamicImage,
    from: OutputColorSpace,
    to: OutputColorSpace,
) -> DynamicImage {
    if from == to {
        return image.clone();
    }
    let (raw, channels) = rgb8(image);
    let (width, height) = (image.width(), image.height());
    let from_t = from.transfer();
    let to_t = to.transfer();
    let to_lin: [f64; 256] = std::array::from_fn(|v| from_t.to_linear(v as f64 / 255.0));
    let a = to.from_linear_srgb();
    let b = from.to_linear_srgb();
    let m: [[f64; 3]; 3] =
        std::array::from_fn(|r| std::array::from_fn(|c| (0..3).map(|k| a[r][k] * b[k][c]).sum()));
    let convert_rgb = |r: u8, g: u8, b: u8| -> [u8; 3] {
        let lin = [to_lin[r as usize], to_lin[g as usize], to_lin[b as usize]];
        std::array::from_fn(|row| {
            let v = m[row][0] * lin[0] + m[row][1] * lin[1] + m[row][2] * lin[2];
            (to_t.from_linear(v.clamp(0.0, 1.0)).clamp(0.0, 1.0) * 255.0).round() as u8
        })
    };
    if channels == 4 {
        let mut out = vec![0u8; raw.len()];
        out.par_chunks_mut(4 * 4096)
            .zip(raw.par_chunks(4 * 4096))
            .for_each(|(dst, src)| {
                for (d, s) in dst
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .zip(src.as_chunks::<4>().0.iter())
                {
                    let rgb = convert_rgb(s[0], s[1], s[2]);
                    d[0..3].copy_from_slice(&rgb);
                    d[3] = s[3];
                }
            });
        DynamicImage::ImageRgba8(
            image::RgbaImage::from_raw(width, height, out).expect("rgba dimensions match"),
        )
    } else {
        let mut out = vec![0u8; (width as usize) * (height as usize) * 3];
        out.par_chunks_mut(3 * 4096)
            .zip(raw.par_chunks(channels * 4096))
            .for_each(|(dst, src)| {
                for (d, s) in dst
                    .as_chunks_mut::<3>()
                    .0
                    .iter_mut()
                    .zip(src.chunks_exact(channels))
                {
                    let rgb = convert_rgb(s[0], s[1], s[2]);
                    d.copy_from_slice(&rgb);
                }
            });
        DynamicImage::ImageRgb8(
            image::RgbImage::from_raw(width, height, out).expect("rgb dimensions match"),
        )
    }
}

/// Brightness per count: logarithmic, so sparse values stay visible.
fn log_scale(bins: &[u32]) -> impl Fn(u32) -> u8 + '_ {
    let max = bins.iter().copied().max().unwrap_or(0);
    let scale = if max > 0 {
        255.0 / (1.0 + max as f32).ln()
    } else {
        0.0
    };
    move |v| ((1.0 + v as f32).ln() * scale) as u8
}

/// The scopes of `image` in `space` as RGBA images (`SCOPE_SIZE`²), the
/// vectorscope's targets and skin line. `active_channel` limits the work to
/// one mode (a drag's: only the shown scope is drawn).
pub fn calculate_waveform_from_image(
    image: &DynamicImage,
    space: OutputColorSpace,
    active_channel: Option<&str>,
) -> Result<WaveformData, String> {
    calculate_waveform_of_rows(image, space, active_channel, 1)
}

/// [`calculate_waveform_from_image`] from every `row_step`-th row
/// ([`scope_counts_of_rows`]): a drag frame's scopes at a fraction of the
/// work: an approximation of the whole frame's trace density (a trace can
/// show denser or fainter); the clipped ends of the waveforms and the
/// parade stay exact.
pub fn calculate_waveform_of_rows(
    image: &DynamicImage,
    space: OutputColorSpace,
    active_channel: Option<&str>,
    row_step: usize,
) -> Result<WaveformData, String> {
    calculate_waveform_in_view(image, space, active_channel, row_step, ScopeView::default())
}

/// [`calculate_waveform_of_rows`] with the vectorscope at `view`'s zoom.
pub fn calculate_waveform_in_view(
    image: &DynamicImage,
    space: OutputColorSpace,
    active_channel: Option<&str>,
    row_step: usize,
    view: ScopeView,
) -> Result<WaveformData, String> {
    calculate_waveform_within(image, space, active_channel, row_step, view, None)
}

/// [`calculate_waveform_in_view`] of the pixels `mask` covers
/// ([`scope_counts_within`]); the rim's shares are of those pixels.
pub fn calculate_waveform_within(
    image: &DynamicImage,
    space: OutputColorSpace,
    active_channel: Option<&str>,
    row_step: usize,
    view: ScopeView,
    mask: Option<&ScopeWeights>,
) -> Result<WaveformData, String> {
    calculate_waveform_with_reference(image, space, active_channel, row_step, view, mask, None)
}

/// [`calculate_waveform_within`] with an optional pinned reference photo's
/// vectorscope counts (`SCOPE_SIZE`², VSC2). With `reference` present, the
/// edit's trace is drawn in azure (`#008cff`), the reference's in orange
/// (`#ff7300`), and overlapping bins blend to white (`#ffffff`) when equal.
/// Without `reference`, every scope image is byte-identical to before.
pub fn calculate_waveform_with_reference(
    image: &DynamicImage,
    space: OutputColorSpace,
    active_channel: Option<&str>,
    row_step: usize,
    view: ScopeView,
    mask: Option<&ScopeWeights>,
    reference: Option<&[u32]>,
) -> Result<WaveformData, String> {
    let mask = mask.filter(|m| m.fit(image));
    let weights = ScopeSpace::of(space);
    let counts = scope_counts_weighted(image, weights, active_channel, row_step, view, mask)?;
    let rim_weight = match mask.filter(|_| !counts.rim.is_empty()) {
        // Both in weight units: the rim is not rounded to pixels.
        Some(mask) => {
            let total: u64 = mask.weights.par_iter().map(|&w| u64::from(w)).sum();
            total as f64
        }
        None => image.width() as f64 * image.height() as f64,
    }
    .max(1.0);
    waveform_from_counts(&counts, space, view, reference, rim_weight)
}

/// Encode already accumulated scope planes. Only the vectorscope needs the rim weight.
pub fn waveform_from_counts(
    counts: &ScopeCounts,
    space: OutputColorSpace,
    view: ScopeView,
    reference: Option<&[u32]>,
    rim_weight: f64,
) -> Result<WaveformData, String> {
    let weights = ScopeSpace::of(space);
    let zoom = f64::from(view.zoom());
    let pixels = SCOPE_SIZE * SCOPE_SIZE;
    let reference = reference.filter(|r| r.len() == pixels);
    let encode = |rgba: Vec<u8>| {
        if rgba.is_empty() {
            Ok(Vec::new())
        } else {
            encode_scope_png(&rgba)
        }
    };

    let mut rgb = vec![];
    if !counts.red.is_empty() {
        let (lr, lg, lb) = (
            log_scale(&counts.red),
            log_scale(&counts.green),
            log_scale(&counts.blue),
        );
        rgb = vec![0u8; pixels * 4];
        for i in 0..pixels {
            let c = [lr(counts.red[i]), lg(counts.green[i]), lb(counts.blue[i])];
            rgb[i * 4..i * 4 + 3].copy_from_slice(&c);
            rgb[i * 4 + 3] = c[0].max(c[1]).max(c[2]);
        }
    }

    let mut luma = vec![];
    if !counts.luma.is_empty() {
        let l = log_scale(&counts.luma);
        luma = vec![0u8; pixels * 4];
        for i in 0..pixels {
            if counts.luma[i] > 0 {
                luma[i * 4..i * 4 + 4].copy_from_slice(&[255, 255, 255, l(counts.luma[i])]);
            }
        }
    }

    let mut parade = vec![];
    if !counts.parade.is_empty() {
        let l = log_scale(&counts.parade);
        parade = vec![0u8; pixels * 4];
        for i in 0..pixels {
            if counts.parade[i] > 0 {
                let channel = (i % SCOPE_SIZE) / (PARADE_STRIP + PARADE_GAP);
                parade[i * 4 + channel] = 255;
                parade[i * 4 + 3] = l(counts.parade[i]);
            }
        }
    }

    let mut vector = vec![];
    if !counts.vectorscope.is_empty() {
        let l = log_scale(&counts.vectorscope);
        vector = vec![0u8; pixels * 4];
        if let Some(ref_counts) = reference {
            // Edit-only bins draw in azure (#008cff), reference-only in orange
            // (#ff7300), and any overlapping bin (present in both) draws in
            // neutral white (#ffffff) regardless of density ratio.
            let lr = log_scale(ref_counts);
            for i in 0..pixels {
                let e = l(counts.vectorscope[i]);
                let r = lr(ref_counts[i]);
                let m = e.max(r);
                if m == 0 {
                    continue;
                }
                let rgb = match (e > 0, r > 0) {
                    (true, true) => [255, 255, 255],
                    (true, false) => [0, 140, 255],
                    (false, true) => [255, 115, 0],
                    (false, false) => unreachable!(),
                };
                vector[i * 4..i * 4 + 3].copy_from_slice(&rgb);
                vector[i * 4 + 3] = m;
            }
        } else {
            let half = (SCOPE_SIZE / 2) as f64;
            for i in 0..pixels {
                if counts.vectorscope[i] > 0 {
                    // Each point in the hue it stands for, at mid luma.
                    let scale = VECTORSCOPE_SCALE as f64 * zoom;
                    let cb = ((i % SCOPE_SIZE) as f64 - half) / scale;
                    let cr = (half - (i / SCOPE_SIZE) as f64) / scale;
                    let colour = weights.rgb_of(0.5, cb, cr);
                    for c in 0..3 {
                        vector[i * 4 + c] = (colour[c].clamp(0.0, 1.0) * 255.0).round() as u8;
                    }
                    vector[i * 4 + 3] = l(counts.vectorscope[i]);
                }
            }
        }
    }

    Ok(WaveformData {
        rgb: encode(rgb)?,
        luma: encode(luma)?,
        parade: encode(parade)?,
        vectorscope: encode(vector)?,
        width: SCOPE_SIZE as u32,
        height: SCOPE_SIZE as u32,
        vectorscope_targets: vectorscope_targets(weights),
        skin_line_degrees: skin_line_degrees(space) as f32,
        skin_range: skin_range(space),
        vectorscope_zoom: view.zoom(),
        rim_clipping: {
            counts
                .rim
                .iter()
                .map(|&count| (f64::from(count) / rim_weight) as f32)
                .collect()
        },
        has_reference: reference.is_some(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgb, RgbImage, RgbaImage};

    const SPACES: [OutputColorSpace; 4] = OutputColorSpace::ALL;

    /// Ground truth of a code's luma: the space's weights in f64, rounded.
    fn true_luma(space: ScopeSpace, [r, g, b]: [u8; 3]) -> usize {
        space
            .luma([r, g, b].map(f64::from))
            .round()
            .clamp(0.0, 255.0) as usize
    }

    /// A 16-bit-style test frame quantised to the 8-bit output codes the
    /// renderer stores: a grey ramp over all codes (rows 0–3), the six
    /// primaries and secondaries at 50 %, 75 % and 100 % (rows 4–9), a
    /// clipped one-pixel column at an odd x (x = 101) and a black one at
    /// x = 0.
    fn test_frame(width: u32) -> RgbImage {
        RgbImage::from_fn(width, 10, |x, y| {
            if x == 101 {
                return Rgb([255; 3]);
            }
            if x == 0 {
                return Rgb([0; 3]);
            }
            match y {
                0..=3 => Rgb([(x * 255 / (width - 1)) as u8; 3]),
                _ => {
                    let colours = [
                        [1, 0, 0],
                        [1, 1, 0],
                        [0, 1, 0],
                        [0, 1, 1],
                        [0, 0, 1],
                        [1, 0, 1],
                    ];
                    let level = [128u32, 191, 255][(x as usize * 3 / width as usize).min(2)];
                    Rgb(colours[y as usize - 4].map(|c| (c * level) as u8))
                }
            }
        })
    }

    #[test]
    fn luma_weights_are_each_spaces_own() {
        let srgb = ScopeSpace::of(OutputColorSpace::Srgb);
        // Rec.709 / sRGB: 0.2126, 0.7152, 0.0722.
        assert!((srgb.kr - 0.2126).abs() < 1e-4, "{srgb:?}");
        assert!((srgb.kg - 0.7152).abs() < 1e-4, "{srgb:?}");
        assert!((srgb.kb - 0.0722).abs() < 1e-4, "{srgb:?}");
        // Display P3 (SMPTE EG 432-1, D65): 0.2290, 0.6917, 0.0793.
        let p3 = ScopeSpace::of(OutputColorSpace::DisplayP3);
        assert!((p3.kr - 0.2290).abs() < 1e-4, "{p3:?}");
        assert!((p3.kg - 0.6917).abs() < 1e-4, "{p3:?}");
        assert!((p3.kb - 0.0793).abs() < 1e-4, "{p3:?}");
        for space in SPACES {
            let k = ScopeSpace::of(space);
            assert!((k.kr + k.kg + k.kb - 1.0).abs() < 1e-9, "{space:?}");
        }
    }

    #[test]
    fn histogram_counts_every_pixel_at_its_code() {
        for width in [256u32, 257, 600] {
            let frame = test_frame(width);
            for space in SPACES {
                let k = ScopeSpace::of(space);
                let mut truth = HistogramCounts::zero();
                for p in frame.pixels() {
                    truth.red[p[0] as usize] += 1;
                    truth.green[p[1] as usize] += 1;
                    truth.blue[p[2] as usize] += 1;
                    truth.luma[true_luma(k, p.0)] += 1;
                }
                for image in [
                    DynamicImage::ImageRgb8(frame.clone()),
                    DynamicImage::ImageRgba8(DynamicImage::ImageRgb8(frame.clone()).to_rgba8()),
                    DynamicImage::ImageRgb32F(DynamicImage::ImageRgb8(frame.clone()).to_rgb32f()),
                ] {
                    assert_eq!(histogram_counts(&image, k), truth, "{width} {space:?}");
                }
                // The clipped column (10 pixels) and the black one are all there.
                assert!(truth.red[255] >= 10 && truth.red[0] >= 10);
            }
        }
    }

    #[test]
    fn histogram_keeps_clipped_counts_at_the_ends() {
        // Mid grey with a clipped one-pixel column at an odd x.
        let frame = RgbImage::from_fn(400, 300, |x, _| {
            Rgb(if x == 101 { [255; 3] } else { [128; 3] })
        });
        let k = ScopeSpace::of(OutputColorSpace::Srgb);
        let data = serde_json::to_value(
            calculate_histogram_from_image(
                &DynamicImage::ImageRgb8(frame),
                k,
                ClippedSides::default(),
            )
            .unwrap(),
        )
        .unwrap();
        let red: Vec<f64> = serde_json::from_value(data["red"].clone()).unwrap();
        assert!(red[255] > 0.0, "the clipped column is lost");
        // Nothing of it spreads to 249–254.
        assert!(red[249..255].iter().all(|v| *v == 0.0), "{:?}", &red[249..]);
    }

    #[test]
    fn clipping_marks_carry_the_renderers_channels() {
        // Shadows in blue, highlights in red and green.
        let clipped = ClippedSides::from_marks(1 | 2 | (0b011 << 2) | (0b100 << 5));
        assert!(clipped.shadows && clipped.highlights);
        assert_eq!(clipped.highlight_channels, [true, true, false]);
        assert_eq!(clipped.shadow_channels, [false, false, true]);
        assert_eq!(ClippedSides::from_marks(0), ClippedSides::default());
        let data = serde_json::to_value(
            calculate_histogram_from_image(
                &DynamicImage::ImageRgb8(test_frame(64)),
                ScopeSpace::of(OutputColorSpace::Srgb),
                clipped,
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(
            data["highlightChannels"],
            serde_json::json!([true, true, false])
        );
        assert_eq!(
            data["shadowChannels"],
            serde_json::json!([false, false, true])
        );
    }

    #[test]
    fn a_blown_out_channel_keeps_its_spike() {
        // Red entirely at 255, green at both ends, blue in a few codes.
        let frame = RgbImage::from_fn(300, 200, |x, _| {
            Rgb([255, if x % 2 == 0 { 0 } else { 255 }, 100 + (x % 3) as u8])
        });
        let data = serde_json::to_value(
            calculate_histogram_from_image(
                &DynamicImage::ImageRgb8(frame),
                ScopeSpace::of(OutputColorSpace::Srgb),
                ClippedSides::default(),
            )
            .unwrap(),
        )
        .unwrap();
        let bins = |c: &str| -> Vec<f64> { serde_json::from_value(data[c].clone()).unwrap() };
        assert_eq!(bins("red")[255], 1.0);
        assert_eq!((bins("green")[0], bins("green")[255]), (1.0, 1.0));
        assert!(bins("blue")[100..103].iter().all(|v| *v > 0.0));
    }

    #[test]
    fn channels_share_one_display_scale() {
        // Every red pixel at one code; green spread evenly over all codes,
        // so each green code holds about 1/256 of what red's code holds.
        // Blue black throughout: a clipped end does not set the scale.
        let frame = RgbImage::from_fn(512, 300, |x, _| Rgb([100, (x / 2) as u8, 0]));
        let data = serde_json::to_value(
            calculate_histogram_from_image(
                &DynamicImage::ImageRgb8(frame),
                ScopeSpace::of(OutputColorSpace::Srgb),
                ClippedSides::default(),
            )
            .unwrap(),
        )
        .unwrap();
        let bins = |c: &str| -> Vec<f64> { serde_json::from_value(data[c].clone()).unwrap() };
        let scale: Vec<f64> = serde_json::from_value(data["displayScale"].clone()).unwrap();
        let shown = |c: &str, i: usize, k: usize| (bins(c)[i] * scale[k]).min(1.0);
        // The bins themselves stay per channel (Levels' Auto reads them).
        assert_eq!(bins("green")[128], 1.0);
        assert_eq!(shown("red", 100, 0), 1.0);
        // Scaled on its own, the even green would fill the plot (1.0).
        let green = shown("green", 128, 1);
        assert!(green > 0.0 && green < 0.1, "{green}");
        assert_eq!(shown("blue", 0, 2), 1.0);
    }

    #[test]
    fn a_black_spike_reaches_the_top_on_the_shared_scale() {
        // Red concentrated at one code; green black in 80 % of the pixels
        // and spread over the inner codes in the rest.
        let frame = RgbImage::from_fn(500, 300, |x, _| {
            Rgb([100, if x < 400 { 0 } else { 1 + (x - 400) as u8 * 2 }, 50])
        });
        let data = serde_json::to_value(
            calculate_histogram_from_image(
                &DynamicImage::ImageRgb8(frame),
                ScopeSpace::of(OutputColorSpace::Srgb),
                ClippedSides::default(),
            )
            .unwrap(),
        )
        .unwrap();
        let green: Vec<f64> = serde_json::from_value(data["green"].clone()).unwrap();
        let scale: Vec<f64> = serde_json::from_value(data["displayScale"].clone()).unwrap();
        // The bins are not capped, so the spike keeps its count ...
        assert!(green[0] > 1.0, "{}", green[0]);
        // ... and draws at the top on the shared scale.
        assert_eq!((green[0] * scale[1]).min(1.0), 1.0);
    }

    #[test]
    fn waveform_and_parade_put_each_pixel_at_its_column_and_value() {
        for width in [256u32, 257, 600] {
            let frame = test_frame(width);
            let image = DynamicImage::ImageRgb8(frame.clone());
            for space in SPACES {
                let k = ScopeSpace::of(space);
                let counts = scope_counts(&image, k, None).unwrap();
                let mut truth = ScopeCounts::zero(Wanted::of(None));
                let w = width as usize;
                for (x, _, p) in frame.enumerate_pixels() {
                    let x = x as usize;
                    // Column = the image column scaled to 256; row 0 = 100 %.
                    let col = x * 256 / w;
                    let at = |v: u8, col: usize| (255 - v as usize) * 256 + col;
                    truth.red[at(p[0], col)] += 1;
                    truth.green[at(p[1], col)] += 1;
                    truth.blue[at(p[2], col)] += 1;
                    truth.luma[at(true_luma(k, p.0) as u8, col)] += 1;
                    for c in 0..3 {
                        truth.parade[at(p[c], c * 87 + x * 82 / w)] += 1;
                    }
                    let (vx, vy) = vector_point(k, p.0.map(|v| f64::from(v) / 255.0));
                    truth.vectorscope[vy.round() as usize * 256 + vx.round() as usize] += 1;
                }
                assert_eq!(counts.red, truth.red, "{width} {space:?}");
                assert_eq!(counts.green, truth.green);
                assert_eq!(counts.blue, truth.blue);
                assert_eq!(counts.luma, truth.luma, "{width} {space:?}");
                assert_eq!(counts.parade, truth.parade, "{width} {space:?}");
                let moved: u32 = counts
                    .vectorscope
                    .iter()
                    .zip(&truth.vectorscope)
                    .map(|(a, b)| a.abs_diff(*b))
                    .sum();
                // f32 tables against f64: a point may land one pixel over.
                assert!(
                    moved <= 2 * (width * 10 / 100),
                    "{width} {space:?}: {moved}"
                );
                // The clipped column at 100 % in its own waveform column.
                let clipped_col = 101 * 256 / w;
                assert!(counts.luma[clipped_col] >= 10, "{width} {space:?}");
                // The parade strips stay apart.
                for row in 0..256 {
                    for gap in [82..87, 169..174] {
                        assert!(gap.clone().all(|x| counts.parade[row * 256 + x] == 0));
                    }
                }
            }
        }
    }

    #[test]
    fn vectorscope_targets_are_where_the_colours_land() {
        for space in SPACES {
            let k = ScopeSpace::of(space);
            let targets = vectorscope_targets(k);
            assert_eq!(targets.len(), 12);
            for t in &targets {
                // A patch of exactly the target's codes falls in its pixel.
                let level = (f32::from(t.percent) / 100.0 * 255.0).round() as u8;
                let rgb = match t.name {
                    "R" => [level, 0, 0],
                    "Yl" => [level, level, 0],
                    "G" => [0, level, 0],
                    "Cy" => [0, level, level],
                    "B" => [0, 0, level],
                    _ => [level, 0, level],
                };
                let patch = DynamicImage::ImageRgb8(RgbImage::from_pixel(4, 4, Rgb(rgb)));
                let counts = scope_counts(&patch, k, Some("vectorscope")).unwrap();
                let bin = counts.vectorscope.iter().position(|&c| c > 0).unwrap();
                let (bx, by) = ((bin % 256) as f32, (bin / 256) as f32);
                // 75 % codes round (191.25 → 191): within a pixel and a half.
                assert!(
                    (bx - t.x).abs() < 1.5 && (by - t.y).abs() < 1.5,
                    "{space:?} {t:?} at {bx},{by}"
                );
                // Inside the scope, never at its clamp radius.
                let r = ((t.x - 128.0).powi(2) + (t.y - 128.0).powi(2)).sqrt();
                assert!(r < 124.0, "{space:?} {t:?}: {r}");
            }
            // Colour bars order counter-clockwise from +Cb: B, Mg, R, Yl, G, Cy.
            let angle = |name: &str| {
                let t = targets
                    .iter()
                    .find(|t| t.name == name && t.percent == 100)
                    .unwrap();
                (128.0 - t.y)
                    .atan2(t.x - 128.0)
                    .to_degrees()
                    .rem_euclid(360.0)
            };
            let order: Vec<f32> = ["B", "Mg", "R", "Yl", "G", "Cy"].map(angle).to_vec();
            let start = order[0];
            let unwrapped: Vec<f32> = order
                .iter()
                .map(|a| (a - start).rem_euclid(360.0))
                .collect();
            assert!(
                unwrapped.windows(2).all(|w| w[0] < w[1]),
                "{space:?} {order:?}"
            );
        }
        // sRGB / Rec.709: red at 102.9°, the classic component position.
        let srgb = vectorscope_targets(ScopeSpace::of(OutputColorSpace::Srgb));
        let red = srgb
            .iter()
            .find(|t| t.name == "R" && t.percent == 100)
            .unwrap();
        let angle = (128.0 - red.y).atan2(red.x - 128.0).to_degrees();
        assert!((angle - 102.9).abs() < 0.2, "{angle}");
    }

    #[test]
    fn skin_line_is_123_degrees_in_srgb_and_follows_the_space() {
        assert!((skin_line_degrees(OutputColorSpace::Srgb) - 123.0).abs() < 1e-6);
        for space in SPACES {
            let a = skin_line_degrees(space);
            // Between the red and yellow targets in every space.
            let t = vectorscope_targets(ScopeSpace::of(space));
            let at = |name: &str| {
                let t = t
                    .iter()
                    .find(|t| t.name == name && t.percent == 100)
                    .unwrap();
                f64::from((128.0 - t.y).atan2(t.x - 128.0).to_degrees())
            };
            assert!(at("R") < a && a < at("Yl"), "{space:?}: {a}");
        }
    }

    #[test]
    fn one_mode_computes_only_that_scope() {
        let image = DynamicImage::ImageRgb8(test_frame(300));
        let k = ScopeSpace::of(OutputColorSpace::Srgb);
        let all = scope_counts(&image, k, None).unwrap();
        let luma = scope_counts(&image, k, Some("luma")).unwrap();
        assert!(luma.red.is_empty() && luma.parade.is_empty() && luma.vectorscope.is_empty());
        assert_eq!(luma.luma, all.luma);
        let vector = scope_counts(&image, k, Some("vectorscope")).unwrap();
        assert_eq!(vector.vectorscope, all.vectorscope);
        assert!(vector.luma.is_empty());
        let data =
            calculate_waveform_from_image(&image, OutputColorSpace::Srgb, Some("parade")).unwrap();
        assert!(data.rgb.is_empty() && !data.parade.is_empty());
        // The RGB waveform alone: the panel draws only the shown mode.
        let rgb =
            calculate_waveform_from_image(&image, OutputColorSpace::Srgb, Some("rgb")).unwrap();
        assert!(!rgb.rgb.is_empty() && rgb.luma.is_empty() && rgb.parade.is_empty());
    }

    /// The webview draws each scope from its PNG: it must decode to exactly
    /// the RGBA image the counts give (lossless, full size, alpha kept).
    #[test]
    fn scope_images_are_lossless_pngs_of_the_rgba() {
        let image = DynamicImage::ImageRgb8(test_frame(300));
        for space in SPACES {
            let data = calculate_waveform_from_image(&image, space, None).unwrap();
            let counts = scope_counts(&image, ScopeSpace::of(space), Some("luma")).unwrap();
            let l = log_scale(&counts.luma);
            for (mode, encoded) in [
                ("rgb", &data.rgb),
                ("luma", &data.luma),
                ("parade", &data.parade),
                ("vectorscope", &data.vectorscope),
            ] {
                let decoded = image::load_from_memory_with_format(encoded, image::ImageFormat::Png)
                    .unwrap_or_else(|e| panic!("{mode} {space:?}: {e}"));
                assert_eq!(decoded.color(), image::ColorType::Rgba8, "{mode}");
                let rgba = decoded.to_rgba8();
                assert_eq!(
                    rgba.dimensions(),
                    (SCOPE_SIZE as u32, SCOPE_SIZE as u32),
                    "{mode}"
                );
                if mode == "luma" {
                    for (i, px) in rgba.pixels().enumerate() {
                        let want = if counts.luma[i] > 0 {
                            [255, 255, 255, l(counts.luma[i])]
                        } else {
                            [0; 4]
                        };
                        assert_eq!(px.0, want, "luma pixel {i} {space:?}");
                    }
                }
            }
        }
    }

    /// Time per scope update (histogram + all scopes, as a settled frame
    /// asks; and one mode, as a drag asks) on frames of the preview's and
    /// the camera's sizes: `cargo test --release -p rawtonic-engine --lib
    /// scopes::tests::timing -- --ignored --nocapture`.
    #[test]
    #[ignore = "timing; run in release"]
    fn timing() {
        for (label, w, h) in [
            ("preview 2560x1707", 2560u32, 1707u32),
            ("preview 3840x2560", 3840, 2560),
            ("24 MP 6000x4000", 6000, 4000),
            ("45 MP 8256x5504", 8256, 5504),
        ] {
            let mut seed = 0x9e37_79b9u32;
            let rgba = RgbaImage::from_fn(w, h, |_, _| {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                image::Rgba(seed.to_le_bytes())
            });
            // Photo-like: smooth gradients with a little grain.
            let smooth = RgbaImage::from_fn(w, h, |x, y| {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                let n = (seed % 9) as f32 - 4.0;
                let fx = x as f32 / w as f32;
                let fy = y as f32 / h as f32;
                let v = |a: f32| (a * 255.0 + n).clamp(0.0, 255.0) as u8;
                image::Rgba([v(fx), v(0.5 * fx + 0.5 * fy), v(fy * fy), 255])
            });
            for (content, image) in [
                ("noise", DynamicImage::ImageRgba8(rgba.clone())),
                ("smooth", DynamicImage::ImageRgba8(smooth)),
            ] {
                let k = ScopeSpace::of(OutputColorSpace::DisplayP3);
                let time = |f: &dyn Fn()| {
                    f();
                    let runs = 5;
                    let start = std::time::Instant::now();
                    for _ in 0..runs {
                        f();
                    }
                    start.elapsed().as_secs_f64() * 1000.0 / runs as f64
                };
                let histogram = time(&|| {
                    calculate_histogram_from_image(&image, k, ClippedSides::default()).unwrap();
                });
                let all = time(&|| {
                    calculate_waveform_from_image(&image, OutputColorSpace::DisplayP3, None)
                        .unwrap();
                });
                let luma = time(&|| {
                    calculate_waveform_from_image(
                        &image,
                        OutputColorSpace::DisplayP3,
                        Some("luma"),
                    )
                    .unwrap();
                });
                let vector = time(&|| {
                    calculate_waveform_from_image(
                        &image,
                        OutputColorSpace::DisplayP3,
                        Some("vectorscope"),
                    )
                    .unwrap();
                });
                let counts = time(&|| {
                    scope_counts(&image, k, None).unwrap();
                });
                // Limited to a layer: a soft radial mask over half the frame.
                let mask = ScopeWeights::of_mask(&MaskBitmap::from(image::GrayImage::from_fn(
                    w,
                    h,
                    |x, y| {
                        let d = ((x as f32 / w as f32 - 0.5).powi(2)
                            + (y as f32 / h as f32 - 0.5).powi(2))
                        .sqrt();
                        image::Luma([((0.45 - d) / 0.1 * 255.0).clamp(0.0, 255.0) as u8])
                    },
                )));
                let masked_weights = time(&|| {
                    ScopeWeights::of_mask(&MaskBitmap::from(image::GrayImage::new(w, h)));
                });
                let masked_histogram = time(&|| {
                    calculate_histogram_within(&image, k, ClippedSides::default(), Some(&mask))
                        .unwrap();
                });
                let masked_vector = time(&|| {
                    calculate_waveform_within(
                        &image,
                        OutputColorSpace::DisplayP3,
                        Some("vectorscope"),
                        2,
                        ScopeView::default(),
                        Some(&mask),
                    )
                    .unwrap();
                });
                let drag_vector = time(&|| {
                    calculate_waveform_of_rows(
                        &image,
                        OutputColorSpace::DisplayP3,
                        Some("vectorscope"),
                        2,
                    )
                    .unwrap();
                });
                println!(
                    "{label} {content}: histogram {histogram:.1} ms, all scopes {all:.1} ms (counting {counts:.1}), luma {luma:.1} ms, vectorscope {vector:.1} ms; drag vectorscope {drag_vector:.1} ms; masked: histogram {masked_histogram:.1} ms, drag vectorscope {masked_vector:.1} ms, weights {masked_weights:.1} ms ({} threads)",
                    rayon::current_num_threads()
                );
            }
        }
    }

    /// FNV-1a of `bytes`: a stable fingerprint of the scope images.
    fn fingerprint(bytes: &[u8]) -> u64 {
        bytes.iter().fold(0xcbf2_9ce4_8422_2325u64, |hash, &byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        })
    }

    /// A photo-like frame: smooth gradients, saturated corners, a clipped
    /// highlight and a black patch, so every scope and the rim have content.
    fn photo_frame() -> RgbaImage {
        RgbaImage::from_fn(613, 409, |x, y| {
            let (fx, fy) = (x as f32 / 612.0, y as f32 / 408.0);
            let v = |a: f32| (a.clamp(0.0, 1.0) * 255.0).round() as u8;
            if (40..60).contains(&x) && (30..50).contains(&y) {
                return image::Rgba([255, 255, 255, 2]);
            }
            if (500..530).contains(&x) && (350..380).contains(&y) {
                return image::Rgba([0, 0, 0, 1]);
            }
            if x > 560 {
                return image::Rgba([255, v(fy * 0.6), 0, 4]);
            }
            image::Rgba([v(fx), v(0.3 + 0.4 * fy), v(1.0 - fx * fy), (x % 7) as u8])
        })
    }

    /// The scope images and histograms of frames without any of the
    /// vectorscope's view options are the ones they always were (frozen
    /// before VSC1's zoom, rim gauge and skin range).
    #[test]
    fn scope_images_stay_what_they_were() {
        let frames = [
            DynamicImage::ImageRgb8(test_frame(300)),
            DynamicImage::ImageRgba8(photo_frame()),
        ];
        let mut prints = vec![];
        for image in &frames {
            for space in SPACES {
                for row_step in [1, 2] {
                    let data = calculate_waveform_of_rows(image, space, None, row_step).unwrap();
                    prints.push(fingerprint(
                        &[
                            data.rgb.as_slice(),
                            data.luma.as_slice(),
                            data.parade.as_slice(),
                            data.vectorscope.as_slice(),
                        ]
                        .concat(),
                    ));
                }
                let histogram = calculate_histogram_from_image(
                    image,
                    ScopeSpace::of(space),
                    ClippedSides::default(),
                )
                .unwrap();
                prints.push(fingerprint(
                    serde_json::to_string(&histogram).unwrap().as_bytes(),
                ));
            }
        }
        assert_eq!(prints, GOLDEN_SCOPE_PRINTS);
    }

    /// Printed by the test above on main `512fa982f`, before VSC1's
    /// vectorscope options: per frame and space the PNGs at row step 1 and
    /// 2, then the histogram.
    const GOLDEN_SCOPE_PRINTS: [u64; 24] = [
        0xcc307354a8f5e240,
        0x518df7fd7080bd81,
        0x739c5fc3ab5918c8,
        0x96d4a9a750c81c1b,
        0xc8804233c31b4807,
        0xa68156077cc6a8b2,
        0xa91deab9500d3516,
        0x08a9b587f34c6f6a,
        0xc08fef1c19d686c2,
        0xc5d9c1c67748773e,
        0x1c3fc5ef2c10b8a1,
        0x65cd642ca2ce48ee,
        0x2f0012487452f273,
        0x377e8887a82e64b8,
        0xd8902fe79ceeb7b6,
        0x83460b44e6b82cf3,
        0xd7dce1ca4a9cfd26,
        0x518a1d81d85845e2,
        0xfd30a6e7abed432d,
        0xc0de702f22d6448b,
        0x7c93ba23daeaddf1,
        0x1e13ada29592354e,
        0xa5d6ad34c43748c8,
        0xc8007614d3eb8103,
    ];

    /// The vectorscope at 2×: each colour twice as far from the centre, the
    /// colours beyond the shown circle left out; the waveforms and the
    /// colours of the points stay what they were.
    #[test]
    fn zoom_doubles_the_vectorscope_and_leaves_out_what_lies_beyond() {
        let k = ScopeSpace::of(OutputColorSpace::Srgb);
        let skin = [205u8, 160, 130];
        let red = [255u8, 0, 0];
        let frame = DynamicImage::ImageRgb8(RgbImage::from_fn(40, 10, |x, _| {
            Rgb(if x < 20 { skin } else { red })
        }));
        let zoomed = ScopeView {
            vectorscope_zoom: 2,
        };
        let one = scope_counts_in_view(&frame, k, None, 1, ScopeView::default()).unwrap();
        let two = scope_counts_in_view(&frame, k, None, 1, zoomed).unwrap();
        assert_eq!(
            (&one.luma, &one.parade, &one.red),
            (&two.luma, &two.parade, &two.red)
        );
        let (sx, sy) = vector_point(k, skin.map(|v| f64::from(v) / 255.0));
        // The counts within a pixel of (x, y) (f32 tables against f64).
        let near = |bins: &[u32], x: f32, y: f32| -> u32 {
            let (x, y) = (x.round() as usize, y.round() as usize);
            (y - 1..=y + 1)
                .flat_map(|row| (x - 1..=x + 1).map(move |col| bins[row * SCOPE_SIZE + col]))
                .sum()
        };
        assert_eq!(near(&one.vectorscope, sx, sy), 200);
        // Twice as far out.
        let (zx, zy) = (128.0 + 2.0 * (sx - 128.0), 128.0 + 2.0 * (sy - 128.0));
        assert_eq!(near(&two.vectorscope, zx, zy), 200);
        // Red lies beyond radius 127 at 2×: only the skin half is counted.
        assert_eq!(two.vectorscope.iter().sum::<u32>(), 200);
        assert_eq!(one.vectorscope.iter().sum::<u32>(), 400);
        let data =
            calculate_waveform_in_view(&frame, OutputColorSpace::Srgb, None, 1, zoomed).unwrap();
        assert_eq!(data.vectorscope_zoom, 2);
        let plain = calculate_waveform_of_rows(&frame, OutputColorSpace::Srgb, None, 1).unwrap();
        assert_eq!(plain.vectorscope_zoom, 1);
        assert_eq!((&plain.luma, &plain.rgb), (&data.luma, &data.rgb));
        assert_ne!(plain.vectorscope, data.vectorscope);
    }

    /// The rim gauge counts the pixels the renderer marked as clipping a
    /// channel that keep a hue, in that hue's bin, from every row; neutral
    /// clipping, saturated colours that do not clip and a code 255 the
    /// renderer did not mark (a channel just under its threshold, rounded
    /// up) stay off it.
    #[test]
    fn the_rim_counts_clipped_saturated_pixels_in_their_hue() {
        let k = ScopeSpace::of(OutputColorSpace::Srgb);
        let hue_bin = |rgb: [u8; 3]| {
            let (cb, cr) = k.chroma(rgb.map(|v| f64::from(v) / 255.0));
            (cr.atan2(cb).to_degrees().rem_euclid(360.0) / 5.0) as usize
        };
        // Marks (ClippedSides::from_marks): 2 highlights, 4/8/16 highlight
        // red/green/blue, 1 shadows, 32/64/128 shadow red/green/blue.
        let red_marks = 2 | 4 | 1 | 64 | 128;
        // Rows: clipped white, clipped red, a clipped skin highlight, an
        // unclipped saturated red, red at code 255 without a mark, mid
        // grey; the clipped red also on row 7, which a drag's every second
        // row skips.
        let rows: [[u8; 4]; 6] = [
            [255, 255, 255, 2 | 4 | 8 | 16],
            [255, 0, 0, red_marks],
            [255, 228, 196, 2 | 4],
            [200, 60, 50, 0],
            [255, 40, 30, 0],
            [128, 128, 128, 0],
        ];
        let mut frame = RgbaImage::from_fn(30, 9, |_, y| image::Rgba(rows[(y as usize).min(5)]));
        for x in 0..30 {
            frame.put_pixel(x, 7, image::Rgba([255, 0, 0, red_marks]));
        }
        let frame = DynamicImage::ImageRgba8(frame);
        let counts = scope_counts(&frame, k, Some("vectorscope")).unwrap();
        assert_eq!(counts.rim.len(), RIM_BINS);
        let red = hue_bin([255, 0, 0]);
        let highlight = hue_bin([255, 228, 196]);
        assert_ne!(red, highlight);
        assert_eq!(counts.rim[red], 60);
        // The highlight's bin from its vectorscope pixel: within a bin of
        // its exact hue (19 pixels out, a pixel is about 3°).
        let lit: Vec<usize> = (0..RIM_BINS).filter(|&b| counts.rim[b] > 0).collect();
        assert_eq!(lit.len(), 2, "{lit:?}");
        assert!(
            lit.iter()
                .any(|&b| b.abs_diff(highlight) <= 1 && counts.rim[b] == 30),
            "{lit:?} {highlight}"
        );
        assert_eq!(counts.rim.iter().sum::<u32>(), 90);
        // Exact with a drag's row step too.
        let sampled = scope_counts_of_rows(&frame, k, Some("vectorscope"), 2).unwrap();
        assert_eq!(sampled.rim, counts.rim);
        // And the same at 2×.
        let zoomed = scope_counts_in_view(
            &frame,
            k,
            Some("vectorscope"),
            1,
            ScopeView {
                vectorscope_zoom: 2,
            },
        )
        .unwrap();
        assert_eq!(zoomed.rim, counts.rim);
        // As shares of the frame's pixels; none without the vectorscope.
        let data =
            calculate_waveform_from_image(&frame, OutputColorSpace::Srgb, Some("vectorscope"))
                .unwrap();
        assert!((data.rim_clipping[red] - 60.0 / 270.0).abs() < 1e-6);
        let luma =
            calculate_waveform_from_image(&frame, OutputColorSpace::Srgb, Some("luma")).unwrap();
        assert!(luma.rim_clipping.is_empty());
        // A frame without marks has none on the rim, whatever its codes.
        let rgb = DynamicImage::ImageRgb8(frame.to_rgb8());
        let unmarked = scope_counts(&rgb, k, Some("vectorscope")).unwrap();
        assert!(unmarked.rim.iter().all(|&c| c == 0));
    }

    #[test]
    fn the_skin_range_holds_the_skin_line_in_every_space() {
        let srgb = skin_range(OutputColorSpace::Srgb);
        assert!((srgb.from_degrees - 121.07).abs() < 1e-4, "{srgb:?}");
        assert!((srgb.to_degrees - 133.31).abs() < 1e-4, "{srgb:?}");
        // 0.213 of a unit of Cb/Cr at full luma.
        assert!((srgb.radius - 42.6).abs() < 1e-3, "{srgb:?}");
        for space in SPACES {
            let range = skin_range(space);
            let line = skin_line_degrees(space) as f32;
            assert!(
                range.from_degrees < line && line < range.to_degrees,
                "{space:?}: {range:?} {line}"
            );
            // Wider spaces hold the same colour nearer to neutral.
            assert!(range.radius <= srgb.radius + 1e-3, "{space:?}: {range:?}");
        }
    }

    /// A sample is the mean of its block, in the frame's codes, where the
    /// vectorscope and the histogram count those pixels.
    #[test]
    fn a_sample_is_its_blocks_mean_where_the_scopes_count_it() {
        let k = ScopeSpace::of(OutputColorSpace::DisplayP3);
        let mut frame = RgbaImage::from_pixel(50, 40, image::Rgba([100, 100, 100, 7]));
        // A 3 x 3 block around pixel (10, 20) of two colours.
        for (i, (x, y)) in (9..12)
            .flat_map(|x| (19..22).map(move |y| (x, y)))
            .enumerate()
        {
            let v = if i % 2 == 0 {
                [210, 150, 120]
            } else {
                [200, 140, 126]
            };
            frame.put_pixel(x, y, image::Rgba([v[0], v[1], v[2], 255]));
        }
        let image = DynamicImage::ImageRgba8(frame);
        let samples = sample_points(
            &image,
            OutputColorSpace::DisplayP3,
            &[
                [10.5 / 50.0, 20.5 / 40.0],
                [0.0, 0.0],
                [1.0, 1.0],
                [1.2, 0.5],
            ],
            1,
        );
        let block = samples[0].clone().unwrap();
        let mean = [
            (5.0 * 210.0 + 4.0 * 200.0) / 9.0,
            (5.0 * 150.0 + 4.0 * 140.0) / 9.0,
            (5.0 * 120.0 + 4.0 * 126.0) / 9.0,
        ];
        for (got, want) in block.rgb.iter().zip(mean) {
            assert!((f64::from(*got) - want).abs() < 1e-4, "{block:?}");
        }
        assert!((f64::from(block.luma) - k.luma(mean)).abs() < 1e-3);
        let (vx, vy) = vector_point(k, mean.map(|v| v / 255.0));
        assert_eq!(block.vector, [vx, vy]);
        // Corners: the block is clipped at the frame's edges (grey only).
        for corner in [&samples[1], &samples[2]] {
            assert_eq!(corner.as_ref().unwrap().rgb, [100.0; 3]);
            assert_eq!(corner.as_ref().unwrap().vector, [128.0, 128.0]);
        }
        assert!(samples[3].is_none());
    }

    /// A mask of `width` x `height` from coverage per pixel.
    fn mask_of(width: u32, height: u32, coverage: impl Fn(u32, u32) -> u8) -> MaskBitmap {
        MaskBitmap::from(image::GrayImage::from_fn(width, height, |x, y| {
            image::Luma([coverage(x, y)])
        }))
    }

    /// A mask over the whole frame counts every scope exactly as the whole
    /// photo does: the same images and histogram, byte for byte.
    #[test]
    fn a_full_mask_is_the_whole_photo_byte_for_byte() {
        let frame = DynamicImage::ImageRgba8(photo_frame());
        let full = ScopeWeights::of_mask(&mask_of(613, 409, |_, _| 255));
        let wide =
            ScopeWeights::of_mask(&MaskBitmap::from_coverage(613, 409, &vec![1.0; 613 * 409]));
        assert_eq!(full, wide);
        for space in SPACES {
            for row_step in [1, 2] {
                for view in [
                    ScopeView::default(),
                    ScopeView {
                        vectorscope_zoom: 2,
                    },
                ] {
                    let whole =
                        calculate_waveform_in_view(&frame, space, None, row_step, view).unwrap();
                    let masked =
                        calculate_waveform_within(&frame, space, None, row_step, view, Some(&full))
                            .unwrap();
                    assert_eq!(
                        (&whole.rgb, &whole.luma, &whole.parade, &whole.vectorscope),
                        (
                            &masked.rgb,
                            &masked.luma,
                            &masked.parade,
                            &masked.vectorscope
                        ),
                        "{space:?} {row_step} {view:?}"
                    );
                    assert_eq!(whole.rim_clipping, masked.rim_clipping);
                }
            }
            let k = ScopeSpace::of(space);
            let clipped = ClippedSides::from_marks(0b1010_0110);
            assert_eq!(
                serde_json::to_string(&calculate_histogram_from_image(&frame, k, clipped).unwrap())
                    .unwrap(),
                serde_json::to_string(
                    &calculate_histogram_within(&frame, k, clipped, Some(&full)).unwrap()
                )
                .unwrap()
            );
        }
    }

    /// A hard mask counts the pixels it covers and nothing else; a soft one
    /// counts a half-covered pixel half.
    #[test]
    fn a_mask_counts_what_it_covers_as_much_as_it_covers_it() {
        let k = ScopeSpace::of(OutputColorSpace::Srgb);
        let frame = photo_frame();
        let image = DynamicImage::ImageRgba8(frame.clone());
        // The left 200 columns.
        let left = ScopeWeights::of_mask(&mask_of(613, 409, |x, _| if x < 200 { 255 } else { 0 }));
        let part =
            DynamicImage::ImageRgba8(image::imageops::crop_imm(&frame, 0, 0, 200, 409).to_image());
        assert_eq!(
            histogram_counts_within(&image, k, Some(&left)),
            histogram_counts(&part, k)
        );
        let masked =
            scope_counts_within(&image, k, None, 1, ScopeView::default(), Some(&left)).unwrap();
        let alone = scope_counts(&part, k, None).unwrap();
        assert_eq!(masked.vectorscope, alone.vectorscope);
        assert_eq!(masked.rim, alone.rim);
        // Waveform columns stay the frame's: nothing right of column 200.
        let first_empty = waveform_column(200, 613) + 1;
        for row in 0..SCOPE_SIZE {
            assert!(
                masked.luma[row * SCOPE_SIZE + first_empty..(row + 1) * SCOPE_SIZE]
                    .iter()
                    .all(|&c| c == 0)
            );
        }
        // Half coverage everywhere: half of every count (in 1/16 steps).
        let half = ScopeWeights::of_mask(&mask_of(613, 409, |_, _| 128));
        let whole = histogram_counts(&image, k);
        let halved = histogram_counts_within(&image, k, Some(&half));
        for (h, w) in halved.luma.iter().zip(whole.luma) {
            // 128/255 is 8.5/16 → 8/16 of each pixel, rounded per bin.
            assert_eq!(*h, (w * 8 + 8) / 16, "{h} {w}");
        }
        // An empty mask counts nothing; weights of another size are ignored.
        let none = ScopeWeights::of_mask(&mask_of(613, 409, |_, _| 0));
        assert!(
            histogram_counts_within(&image, k, Some(&none))
                .luma
                .iter()
                .all(|&c| c == 0)
        );
        let other = ScopeWeights::of_mask(&mask_of(10, 10, |_, _| 0));
        assert_eq!(histogram_counts_within(&image, k, Some(&other)), whole);
    }

    /// A mask over the whole frame is known as such (the analytics worker
    /// then keeps every clipping mark, a zoomed drag's block extremes too),
    /// and the rim's share of a small mask keeps its fraction of a pixel.
    #[test]
    fn a_full_mask_is_known_and_a_small_masks_rim_keeps_its_fractions() {
        assert!(ScopeWeights::of_mask(&mask_of(40, 30, |_, _| 255)).full());
        assert!(
            !ScopeWeights::of_mask(&mask_of(40, 30, |x, _| if x == 0 { 200 } else { 255 })).full()
        );
        // 1000 covered pixels at full weight, one clipped saturated red
        // pixel (marked) covered a quarter: its share is 0.25 / 1000.25.
        let frame = RgbaImage::from_fn(50, 21, |x, y| {
            if (x, y) == (0, 20) {
                image::Rgba([255, 0, 0, 2 | 4 | 64 | 128])
            } else {
                image::Rgba([120, 110, 100, 0])
            }
        });
        let mask = ScopeWeights::of_mask(&mask_of(50, 21, |x, y| match (x, y) {
            (0, 20) => 64,
            (_, 20) => 0,
            _ => 255,
        }));
        let data = calculate_waveform_within(
            &DynamicImage::ImageRgba8(frame),
            OutputColorSpace::Srgb,
            Some("vectorscope"),
            1,
            ScopeView::default(),
            Some(&mask),
        )
        .unwrap();
        let share: f32 = data.rim_clipping.iter().sum();
        // 64/255 is 4/16 of a pixel: 4 / (1000 * 16 + 4).
        assert!((share - 4.0 / 16_004.0).abs() < 1e-7, "{share}");
        assert!(share > 1e-4, "above the rim's lighting share");
    }

    /// The clipping marks under a mask come from the pixels it covers.
    #[test]
    fn clipping_marks_within_a_mask_are_its_pixels() {
        let frame = DynamicImage::ImageRgba8(photo_frame());
        // photo_frame: clipped white (alpha 2) at x 40..60, y 30..50; black
        // (alpha 1) at x 500..530, y 350..380.
        let white = ScopeWeights::of_mask(&mask_of(613, 409, |x, y| {
            if (40..60).contains(&x) && (30..50).contains(&y) {
                200
            } else {
                0
            }
        }));
        let marks = clipped_within(&frame, &white).unwrap();
        assert!(marks.highlights && !marks.shadows, "{marks:?}");
        let nothing = ScopeWeights::of_mask(&mask_of(613, 409, |_, _| 0));
        assert_eq!(
            clipped_within(&frame, &nothing),
            Some(ClippedSides::default())
        );
        let rgb = DynamicImage::ImageRgb8(test_frame(300));
        let any = ScopeWeights::of_mask(&mask_of(300, 10, |_, _| 255));
        assert_eq!(clipped_within(&rgb, &any), None);
    }

    /// The readout's sRGB and Lab of a sample: sRGB as the pointer readout
    /// converts it (clipped), Lab in D50 of the unclipped colour.
    #[test]
    fn a_sample_reads_in_srgb_and_lab() {
        let sample_of = |space: OutputColorSpace, rgb: [u8; 3]| {
            let image = DynamicImage::ImageRgb8(RgbImage::from_pixel(3, 3, Rgb(rgb)));
            sample_points(&image, space, &[[0.5, 0.5]], 1)[0]
                .clone()
                .unwrap()
        };
        let close = |a: [f32; 3], b: [f32; 3], tolerance: f32| {
            a.iter().zip(b).all(|(a, b)| (a - b).abs() <= tolerance)
        };
        let white = sample_of(OutputColorSpace::Srgb, [255; 3]);
        assert!(close(white.lab, [100.0, 0.0, 0.0], 0.05), "{white:?}");
        assert_eq!(white.srgb, [255.0; 3]);
        // sRGB red: L*a*b* (D50, Bradford) 54.29, 80.80, 69.89.
        let red = sample_of(OutputColorSpace::Srgb, [255, 0, 0]);
        assert!(close(red.lab, [54.29, 80.80, 69.89], 0.1), "{red:?}");
        // Mid grey: L* 53.6.
        let grey = sample_of(OutputColorSpace::Srgb, [128; 3]);
        assert!(close(grey.lab, [53.59, 0.0, 0.0], 0.05), "{grey:?}");
        // The same colour in Display P3 reads the same in sRGB and Lab;
        // a P3 green beyond sRGB is clipped in sRGB, not in Lab.
        let p3 = sample_of(OutputColorSpace::DisplayP3, [234, 51, 35]);
        assert!(close(p3.srgb, [255.0, 0.0, 0.0], 1.5), "{p3:?}");
        assert!(close(p3.lab, red.lab, 0.6), "{p3:?} vs {red:?}");
        let green = sample_of(OutputColorSpace::DisplayP3, [0, 255, 0]);
        assert_eq!(green.srgb[1], 255.0);
        assert!(green.srgb[0] == 0.0 && green.srgb[2] == 0.0, "{green:?}");
        let srgb_green = sample_of(OutputColorSpace::Srgb, [0, 255, 0]);
        assert!(green.lab[1] < srgb_green.lab[1] - 5.0, "{green:?}");
    }

    #[test]
    fn rgba_alpha_counts_only_on_the_rim() {
        let frame = test_frame(257);
        let mut rgba = RgbaImage::new(257, 10);
        for (x, y, p) in frame.enumerate_pixels() {
            rgba.put_pixel(x, y, image::Rgba([p[0], p[1], p[2], ((x * 7) % 256) as u8]));
        }
        let k = ScopeSpace::of(OutputColorSpace::DisplayP3);
        let mut a = scope_counts(&DynamicImage::ImageRgba8(rgba), k, None).unwrap();
        let b = scope_counts(&DynamicImage::ImageRgb8(frame), k, None).unwrap();
        // The alpha's clipping marks light the rim; a frame without them
        // has none.
        assert!(a.rim.iter().any(|&c| c > 0));
        assert!(b.rim.iter().all(|&c| c == 0));
        a.rim.clone_from(&b.rim);
        assert_eq!(a, b);
    }

    /// A drag's scopes count the inner values of rows 0, 2, 4, … twice,
    /// whatever the bands the threads split the frame into.
    #[test]
    fn every_second_row_counts_the_even_rows_twice() {
        let k = ScopeSpace::of(OutputColorSpace::Srgb);
        for (width, height) in [(257u32, 37u32), (600, 10), (64, 2), (300, 101)] {
            // Codes 1–254 only: the ends are counted from every row.
            let inner = |v: u32| 1 + (v % 254) as u8;
            let frame = RgbImage::from_fn(width, height, |x, y| {
                Rgb([
                    inner(x * 7 + y * 13),
                    inner(x * 3 + y * 29),
                    inner(x + y * 101),
                ])
            });
            let even =
                RgbImage::from_fn(width, height.div_ceil(2), |x, y| *frame.get_pixel(x, 2 * y));
            let (frame, even) = (
                DynamicImage::ImageRgb8(frame),
                DynamicImage::ImageRgb8(even),
            );
            for threads in [1, 3, 8] {
                let pool = rayon::ThreadPoolBuilder::new()
                    .num_threads(threads)
                    .build()
                    .unwrap();
                pool.install(|| {
                    let mut twice = scope_counts(&even, k, None).unwrap();
                    for bins in [
                        &mut twice.red,
                        &mut twice.green,
                        &mut twice.blue,
                        &mut twice.luma,
                        &mut twice.parade,
                        &mut twice.vectorscope,
                    ] {
                        bins.iter_mut().for_each(|c| *c *= 2);
                    }
                    assert_eq!(
                        scope_counts_of_rows(&frame, k, None, 2).unwrap(),
                        twice,
                        "{width}x{height}, {threads} threads"
                    );
                    assert_eq!(
                        scope_counts_of_rows(&frame, k, None, 1).unwrap(),
                        scope_counts(&frame, k, None).unwrap()
                    );
                });
            }
        }
        // A step beyond the frame's height counts its first row.
        let tiny = DynamicImage::ImageRgba8(RgbaImage::from_pixel(1, 1, image::Rgba([9, 9, 9, 0])));
        assert_eq!(
            scope_counts_of_rows(&tiny, k, None, usize::MAX).unwrap(),
            scope_counts(&tiny, k, None).unwrap()
        );
    }

    /// A clipped highlight or a black one row high, on a row the drag
    /// skips, still shows at the ends of the waveforms and the parade, with
    /// the whole frame's counts there.
    #[test]
    fn a_clipped_detail_on_a_skipped_row_still_shows() {
        let k = ScopeSpace::of(OutputColorSpace::Srgb);
        let mut frame = RgbImage::from_fn(600, 41, |x, y| {
            Rgb([(x % 200 + 20) as u8, 120, (y * 3 + 40) as u8])
        });
        // Rows 3 and 7 are not sampled with a step of 2.
        for x in 100..104 {
            frame.put_pixel(x, 3, Rgb([255, 255, 255]));
            frame.put_pixel(x + 300, 7, Rgb([0, 0, 0]));
        }
        frame.put_pixel(450, 9, Rgb([255, 40, 0]));
        let frame = DynamicImage::ImageRgb8(frame);
        let all = scope_counts(&frame, k, None).unwrap();
        let sampled = scope_counts_of_rows(&frame, k, None, 2).unwrap();
        // Rows 0 (code 255) and 255 (code 0) of each waveform image.
        let ends = |bins: &[u32]| -> Vec<u32> {
            bins[..SCOPE_SIZE]
                .iter()
                .chain(&bins[255 * SCOPE_SIZE..])
                .copied()
                .collect()
        };
        for (a, b) in [
            (&all.red, &sampled.red),
            (&all.green, &sampled.green),
            (&all.blue, &sampled.blue),
            (&all.luma, &sampled.luma),
            (&all.parade, &sampled.parade),
        ] {
            assert_eq!(ends(a), ends(b));
            assert!(ends(b).iter().any(|c| *c > 0));
        }
        assert!(
            sampled.luma[waveform_column(101, 600)] > 0,
            "the white detail"
        );
        assert!(
            sampled.luma[255 * SCOPE_SIZE + waveform_column(401, 600)] > 0,
            "the black one"
        );
    }

    /// Each counted row stands for two: a frame of identical row pairs
    /// draws the scopes of every row.
    #[test]
    fn every_second_row_keeps_the_brightness() {
        let half = test_frame(600);
        let doubled = RgbImage::from_fn(600, 20, |x, y| *half.get_pixel(x, y / 2));
        let image = DynamicImage::ImageRgb8(doubled);
        let all = calculate_waveform_from_image(&image, OutputColorSpace::Srgb, None).unwrap();
        let sampled = calculate_waveform_of_rows(&image, OutputColorSpace::Srgb, None, 2).unwrap();
        assert_eq!(
            (&all.rgb, &all.luma, &all.parade, &all.vectorscope),
            (
                &sampled.rgb,
                &sampled.luma,
                &sampled.parade,
                &sampled.vectorscope
            )
        );
    }

    /// With a pinned reference trace, edit-only bins draw in azure (#008cff),
    /// reference-only bins in orange (#ff7300), equal overlap in white
    /// (#ffffff), and waveforms stay unchanged; without a reference (or with
    /// an invalid slice length), the single-photo trace is unchanged.
    #[test]
    fn reference_overlay_draws_azure_orange_and_white_on_overlap() {
        let k = ScopeSpace::of(OutputColorSpace::Srgb);
        let edit_only = [220u8, 60, 60];
        let ref_only = [60u8, 220, 60];
        let shared = [60u8, 60, 220];
        let edit_frame = DynamicImage::ImageRgb8(RgbImage::from_fn(20, 10, |x, _| {
            Rgb(if x < 10 { edit_only } else { shared })
        }));
        let ref_frame = DynamicImage::ImageRgb8(RgbImage::from_fn(20, 10, |x, _| {
            Rgb(if x < 10 { ref_only } else { shared })
        }));
        let ref_counts = vectorscope_counts_in_view(&ref_frame, k, ScopeView::default()).unwrap();
        let plain =
            calculate_waveform_from_image(&edit_frame, OutputColorSpace::Srgb, None).unwrap();
        assert!(!plain.has_reference);
        let overlay = calculate_waveform_with_reference(
            &edit_frame,
            OutputColorSpace::Srgb,
            None,
            1,
            ScopeView::default(),
            None,
            Some(&ref_counts),
        )
        .unwrap();
        assert!(overlay.has_reference);
        // Waveforms and parade are unaffected by the reference trace.
        assert_eq!(
            (&overlay.rgb, &overlay.luma, &overlay.parade),
            (&plain.rgb, &plain.luma, &plain.parade)
        );
        assert_ne!(overlay.vectorscope, plain.vectorscope);

        let decoded =
            image::load_from_memory_with_format(&overlay.vectorscope, image::ImageFormat::Png)
                .unwrap()
                .to_rgba8();
        let bin_of = |rgb: [u8; 3]| {
            let (vx, vy) = vector_point(k, rgb.map(|v| f64::from(v) / 255.0));
            (vx.round() as u32, vy.round() as u32)
        };
        let px = |rgb: [u8; 3]| {
            let (x, y) = bin_of(rgb);
            decoded.get_pixel(x, y).0
        };
        // Edit-only: pure azure #008cff, full density (both bins have 100 px = max).
        assert_eq!(px(edit_only), [0, 140, 255, 255]);
        // Reference-only: pure orange #ff7300, full density.
        assert_eq!(px(ref_only), [255, 115, 0, 255]);
        // Shared at equal density: pure white #ffffff.
        assert_eq!(px(shared), [255, 255, 255, 255]);
        // Empty corner: transparent.
        assert_eq!(decoded.get_pixel(0, 0).0, [0, 0, 0, 0]);

        // Unequal-density overlap (e.g. a small face vs a close-up sharing a
        // skin bin) still turns pure white rather than staying tinted.
        let sparse_edit = DynamicImage::ImageRgb8(RgbImage::from_fn(20, 10, |x, y| {
            Rgb(if x == 0 && y == 0 { shared } else { edit_only })
        }));
        let unequal = calculate_waveform_with_reference(
            &sparse_edit,
            OutputColorSpace::Srgb,
            Some("vectorscope"),
            1,
            ScopeView::default(),
            None,
            Some(&ref_counts),
        )
        .unwrap();
        let unequal_rgba =
            image::load_from_memory_with_format(&unequal.vectorscope, image::ImageFormat::Png)
                .unwrap()
                .to_rgba8();
        let (sx, sy) = bin_of(shared);
        assert_eq!(unequal_rgba.get_pixel(sx, sy).0, [255, 255, 255, 255]);

        // Same photo as edit and reference: every non-transparent pixel is pure white.
        let photo = DynamicImage::ImageRgba8(photo_frame());
        let same_counts = vectorscope_counts_in_view(&photo, k, ScopeView::default()).unwrap();
        let same = calculate_waveform_with_reference(
            &photo,
            OutputColorSpace::Srgb,
            Some("vectorscope"),
            1,
            ScopeView::default(),
            None,
            Some(&same_counts),
        )
        .unwrap();
        let same_rgba =
            image::load_from_memory_with_format(&same.vectorscope, image::ImageFormat::Png)
                .unwrap()
                .to_rgba8();
        let mut lit = 0usize;
        for pixel in same_rgba.pixels() {
            if pixel.0[3] > 0 {
                lit += 1;
                assert_eq!(&pixel.0[0..3], &[255, 255, 255], "{:?}", pixel.0);
            }
        }
        assert!(lit > 50, "expected non-empty trace, got {lit}");

        // Invalid slice length is ignored safely and matches no-reference output.
        let bad = calculate_waveform_with_reference(
            &edit_frame,
            OutputColorSpace::Srgb,
            None,
            1,
            ScopeView::default(),
            None,
            Some(&[1, 2, 3]),
        )
        .unwrap();
        assert!(!bad.has_reference);
        assert_eq!(bad.vectorscope, plain.vectorscope);
    }

    #[test]
    fn convert_scope_frame_carries_colours_across_spaces_and_keeps_alpha() {
        // Pure sRGB red encoded in Display P3 is roughly [234, 51, 35].
        let p3_red =
            DynamicImage::ImageRgba8(RgbaImage::from_pixel(4, 4, image::Rgba([234, 51, 35, 19])));
        let in_srgb =
            convert_scope_frame(&p3_red, OutputColorSpace::DisplayP3, OutputColorSpace::Srgb);
        let rgba = in_srgb.to_rgba8();
        let px = rgba.get_pixel(0, 0).0;
        assert!(px[0] >= 253 && px[1] <= 3 && px[2] <= 3, "{px:?}");
        assert_eq!(px[3], 19);

        // Identity conversion keeps pixels byte-identical.
        let same = convert_scope_frame(
            &p3_red,
            OutputColorSpace::DisplayP3,
            OutputColorSpace::DisplayP3,
        );
        assert_eq!(same.to_rgba8().as_raw(), p3_red.to_rgba8().as_raw());
    }

    #[test]
    fn vectorscope_counts_in_view_matches_scope_counts_at_1x_and_2x() {
        let frame = DynamicImage::ImageRgba8(photo_frame());
        let k = ScopeSpace::of(OutputColorSpace::DisplayP3);
        for zoom in [1u8, 2] {
            let view = ScopeView {
                vectorscope_zoom: zoom,
            };
            assert_eq!(
                vectorscope_counts_in_view(&frame, k, view).unwrap(),
                scope_counts_in_view(&frame, k, Some("vectorscope"), 1, view)
                    .unwrap()
                    .vectorscope
            );
        }
    }
}
