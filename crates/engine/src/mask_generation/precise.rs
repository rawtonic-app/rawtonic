//! `maskVersion` 2 layers: coverage computed in floating point and kept at 16
//! bits, AI masks grown and feathered in proportion to the photo (not to the
//! mask's crop and grid), and the layer's Refine edge.
//! notes: reference/local-masks-baseline.md "WP5".

use super::*;
use rawtonic_recipe::masks;

/// AI mask types whose grow and feather version 2 applies itself; a depth
/// range keeps its own blur and the 8-bit steps.
const AI_GROW_FEATHER: [&str; 5] = [
    "ai-subject",
    "ai-foreground",
    "ai-sky",
    "ai-landscape",
    "ai-people",
];

/// Whether a version 2 layer's coverage at full opacity is finer than 8
/// bits: a gradient, a sub-mask opacity, an AI mask's grow or feather, or
/// Refine edge. Otherwise its mask is the 8-bit one, which also keeps brush
/// layers on the byte path while painting: every step on bytes is exact
/// before version 5; from version 5 each screen or product fold of two soft
/// components is rounded to the nearest byte (`fold::FoldLaw::fold_bytes`).
fn full_needs_wide(def: &MaskDefinition) -> bool {
    def.refine_radius().is_some()
        || def.sub_masks.iter().filter(|sub| sub.visible).any(|sub| {
            sub.opacity < 100.0
                || matches!(sub.mask_type.as_str(), "radial" | "linear")
                || (AI_GROW_FEATHER.contains(&sub.mask_type.as_str())
                    && grow_feather(&sub.parameters).is_some())
        })
}

/// Whether a version 2 layer's mask is finer than 8 bits.
pub(super) fn needs_wide(def: &MaskDefinition) -> bool {
    def.opacity < 100.0 || full_needs_wide(def)
}

/// A version 2 layer's mask. The full-opacity mask is made first and the
/// opacity applied to it, as `cached_or_generated_mask` derives a layer below
/// full opacity from the cached full one, so both give the same pixels.
pub(super) fn layer_mask(
    def: &MaskDefinition,
    width: u32,
    height: u32,
    scale: f32,
    crop_offset: (f32, f32),
    geometry: &PhotoGeometry,
    warped_image: Option<&ParametricMaskSource>,
) -> MaskBitmap {
    let full = if full_needs_wide(def) {
        let mut coverage = combined_coverage(
            def,
            width,
            height,
            scale,
            crop_offset,
            geometry,
            warped_image,
        );
        if def.invert {
            coverage.par_iter_mut().for_each(|v| *v = 1.0 - *v);
        }
        if let (Some(radius), Some(source)) = (def.refine_radius(), warped_image) {
            let sampler = SourceSampler::new(source, scale, crop_offset);
            refine_edge(
                &mut coverage,
                width as usize,
                height as usize,
                radius * scale,
                &sampler,
                &RefineTuning::for_version(def.mask_version),
            );
        }
        MaskBitmap::from_coverage(width, height, &coverage)
    } else {
        MaskBitmap::from(eight_bit_mask(
            def,
            100.0,
            width,
            height,
            scale,
            crop_offset,
            geometry,
            warped_image,
        ))
    };
    if def.opacity < 100.0 {
        full.with_opacity(def.opacity, true)
    } else {
        full
    }
}

/// The layer's sub-masks combined as `eight_bit_mask` does, each with its
/// invert and opacity, by the layer version's law (`fold::FoldLaw`: max /
/// difference / min before version 5, screen / difference / product from
/// it), in 0–1.
fn combined_coverage(
    def: &MaskDefinition,
    width: u32,
    height: u32,
    scale: f32,
    crop_offset: (f32, f32),
    geometry: &PhotoGeometry,
    warped_image: Option<&ParametricMaskSource>,
) -> Vec<f32> {
    let len = width as usize * height as usize;
    let mut combined: Option<Vec<f32>> = None;
    let law = super::fold::FoldLaw::of(def);
    for sub in &def.sub_masks {
        let Some(mut coverage) = sub_mask_coverage(
            sub,
            def.mask_version,
            width,
            height,
            scale,
            crop_offset,
            geometry,
            warped_image,
        ) else {
            continue;
        };
        let multiplier = (sub.opacity / 100.0).clamp(0.0, 1.0);
        let invert = sub.invert;
        coverage.par_iter_mut().for_each(|v| {
            let value = if invert { 1.0 - *v } else { *v };
            *v = value * multiplier;
        });
        let Some(target) = combined.as_mut() else {
            combined = Some(match sub.mode {
                SubMaskMode::Additive => coverage,
                SubMaskMode::Subtractive | SubMaskMode::Intersect => vec![0.0; len],
            });
            continue;
        };
        law.fold_coverage(sub.mode, target, &coverage);
    }
    combined.unwrap_or_else(|| vec![0.0; len])
}

fn bytes_to_coverage(mask: &GrayImage) -> Vec<f32> {
    mask.as_raw()
        .par_iter()
        .map(|v| *v as f32 / 255.0)
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn sub_mask_coverage(
    sub: &SubMask,
    mask_version: Option<u32>,
    width: u32,
    height: u32,
    scale: f32,
    crop_offset: (f32, f32),
    geometry: &PhotoGeometry,
    warped_image: Option<&ParametricMaskSource>,
) -> Option<Vec<f32>> {
    if !sub.visible {
        return None;
    }
    let placed = if FRAMED_SHAPES.contains(&sub.mask_type.as_str()) {
        warp_drawn_parameters(&sub.mask_type, &sub.parameters, geometry)
    } else {
        Cow::Borrowed(&sub.parameters)
    };
    let drawn = |kind: &str| shape_as_shown(kind, &placed, geometry.shown(), scale);
    let bitmap = |sub: &SubMask| {
        generate_sub_mask_bitmap(
            sub,
            width,
            height,
            scale,
            crop_offset,
            geometry,
            warped_image,
        )
    };
    match sub.mask_type.as_str() {
        "radial" => Some(radial_coverage(
            &drawn("radial"),
            width,
            height,
            scale,
            crop_offset,
        )),
        "linear" => Some(linear_coverage(
            &drawn("linear"),
            width,
            height,
            scale,
            crop_offset,
        )),
        kind if AI_GROW_FEATHER.contains(&kind) => match grow_feather(&sub.parameters) {
            None => bitmap(sub).map(|mask| bytes_to_coverage(&mask)),
            Some(amounts) => {
                let mut parameters = sub.parameters.clone();
                parameters[masks::GROW.name()] = Value::from(0.0);
                parameters[masks::FEATHER.name()] = Value::from(0.0);
                let plain = SubMask {
                    parameters,
                    ..sub.clone()
                };
                // The photo's short side on this grid, so the amounts mean the
                // same in the preview, an export and any crop.
                let base = geometry
                    .size
                    .map_or(width.min(height) as f32, |(w, h)| w.min(h) as f32 * scale);
                // Version 4: grown and feathered on the grid with the photo
                // around it that the two reach, so coverage just outside the
                // crop grows and feathers into it as in the uncropped photo.
                let margin = if crate::recipe_versions::MaskVersion::new(mask_version).beyond_crop()
                {
                    PhotoMargin::reaching(
                        geometry,
                        scale,
                        crop_offset,
                        width,
                        height,
                        amounts,
                        base,
                    )
                } else {
                    PhotoMargin::default()
                };
                let (grid_width, grid_height) = margin.grid(width, height);
                let mut coverage = bytes_to_coverage(&generate_sub_mask_bitmap(
                    &plain,
                    grid_width,
                    grid_height,
                    scale,
                    margin.offset(crop_offset),
                    geometry,
                    warped_image,
                )?);
                grow_and_feather(
                    &mut coverage,
                    grid_width as usize,
                    grid_height as usize,
                    amounts,
                    base,
                );
                Some(margin.crop(coverage, width, height))
            }
        },
        _ => bitmap(sub).map(|mask| bytes_to_coverage(&mask)),
    }
}

/// A radial gradient as `generate_radial_bitmap` draws it, without rounding
/// its centre to whole pixels or its coverage to bytes.
fn radial_coverage(
    params_value: &Value,
    width: u32,
    height: u32,
    scale: f32,
    crop_offset: (f32, f32),
) -> Vec<f32> {
    let params: RadialMaskParameters =
        serde_json::from_value(params_value.clone()).unwrap_or_default();
    let center_x = params.center_x as f32 * scale - crop_offset.0;
    let center_y = params.center_y as f32 * scale - crop_offset.1;
    let radius_x = (params.radius_x as f32 * scale).max(0.01);
    let radius_y = (params.radius_y as f32 * scale).max(0.01);
    let (sin_rot, cos_rot) = (params.rotation * PI / 180.0).sin_cos();
    let mut coverage = vec![0.0; width as usize * height as usize];
    if width == 0 {
        return coverage;
    }
    coverage
        .par_chunks_mut(width as usize)
        .enumerate()
        .for_each(|(y, row)| {
            let dy = y as f32 - center_y;
            for (x, pixel) in row.iter_mut().enumerate() {
                let dx = x as f32 - center_x;
                let norm_x = (dx * cos_rot + dy * sin_rot) / radius_x;
                let norm_y = (-dx * sin_rot + dy * cos_rot) / radius_y;
                let dist = (norm_x * norm_x + norm_y * norm_y).sqrt();
                *pixel = params.coverage(dist);
            }
        });
    coverage
}

/// A linear gradient as `generate_linear_bitmap` draws it, without rounding
/// its coverage to bytes.
fn linear_coverage(
    params_value: &Value,
    width: u32,
    height: u32,
    scale: f32,
    crop_offset: (f32, f32),
) -> Vec<f32> {
    let params: LinearMaskParameters =
        serde_json::from_value(params_value.clone()).unwrap_or_default();
    let mut coverage = vec![0.0; width as usize * height as usize];
    let start_x = params.start_x as f32 * scale - crop_offset.0;
    let start_y = params.start_y as f32 * scale - crop_offset.1;
    let line_x = params.end_x as f32 * scale - crop_offset.0 - start_x;
    let line_y = params.end_y as f32 * scale - crop_offset.1 - start_y;
    let len_sq = line_x * line_x + line_y * line_y;
    if len_sq < 0.01 || width == 0 {
        return coverage;
    }
    let (perp_x, perp_y) = (-line_y / len_sq.sqrt(), line_x / len_sq.sqrt());
    let half_width = (params.range * scale).max(0.01);
    let end_half_width = params
        .range_end
        .map_or(half_width, |range_end| (range_end * scale).max(0.01));
    coverage
        .par_chunks_mut(width as usize)
        .enumerate()
        .for_each(|(y, row)| {
            let pixel_y = y as f32 - start_y;
            for (x, pixel) in row.iter_mut().enumerate() {
                let dist = (x as f32 - start_x) * perp_x + pixel_y * perp_y;
                // Negative distances lie on the start (100%) side.
                let t = if dist > 0.0 {
                    dist / end_half_width
                } else {
                    dist / half_width
                };
                *pixel = if let Some(band) = &params.band {
                    band.coverage(dist, scale)
                } else {
                    params.ramp_coverage((0.5 - t * 0.5).clamp(0.0, 1.0))
                };
            }
        });
    coverage
}

/// An AI mask's grow and feather amounts, when either is set.
fn grow_feather(parameters: &Value) -> Option<(f32, f32)> {
    let amounts: GrowFeatherParameters =
        serde_json::from_value(parameters.clone()).unwrap_or_default();
    (amounts.grow.abs() > 0.01 || amounts.feather > 0.0).then_some((amounts.grow, amounts.feather))
}

/// Pixels of the photo around a mask grid (whole pixels on each side, never
/// past the photo's edges): a grid that far larger is drawn, filtered and
/// cut back.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct PhotoMargin {
    left: u32,
    top: u32,
    right: u32,
    bottom: u32,
}

impl PhotoMargin {
    /// As far as `grow_and_feather` with `amounts` reaches, within the photo
    /// (`geometry`'s size, oriented, at `scale`); none when the photo's size
    /// is not known.
    fn reaching(
        geometry: &PhotoGeometry,
        scale: f32,
        crop_offset: (f32, f32),
        width: u32,
        height: u32,
        (grow, feather): (f32, f32),
        base: f32,
    ) -> Self {
        let Some((photo_w, photo_h)) = geometry.size else {
            return Self::default();
        };
        let (photo_w, photo_h) = if geometry.frame.orientation_steps % 2 == 1 {
            (photo_h, photo_w)
        } else {
            (photo_w, photo_h)
        };
        let grow_px = (grow / 100.0 * base * 0.01).abs();
        let sigma = feather / 100.0 * base * 0.005;
        // The rank filters' whole and fractional steps, the blur's kernel.
        let reach = grow_px.floor()
            + 1.0
            + if sigma > 0.01 {
                (sigma * 3.0).ceil()
            } else {
                0.0
            };
        // Grid pixel x samples the photo at x + offset, inside it while
        // 0 ≤ x + offset < the photo's width: whole pixels before the grid
        // fit `floor(offset)`, after it `ceil(room)`.
        let reaching = |pixels: f32| pixels.clamp(0.0, reach) as u32;
        Self {
            left: reaching(crop_offset.0.floor()),
            top: reaching(crop_offset.1.floor()),
            right: reaching((photo_w as f32 * scale - crop_offset.0 - width as f32).ceil()),
            bottom: reaching((photo_h as f32 * scale - crop_offset.1 - height as f32).ceil()),
        }
    }

    fn grid(&self, width: u32, height: u32) -> (u32, u32) {
        (
            width + self.left + self.right,
            height + self.top + self.bottom,
        )
    }

    fn offset(&self, crop_offset: (f32, f32)) -> (f32, f32) {
        (
            crop_offset.0 - self.left as f32,
            crop_offset.1 - self.top as f32,
        )
    }

    /// `coverage` of the larger grid cut back to the `width` × `height` one.
    fn crop(&self, coverage: Vec<f32>, width: u32, height: u32) -> Vec<f32> {
        if *self == Self::default() {
            return coverage;
        }
        let grid_width = (width + self.left + self.right) as usize;
        let (left, top) = (self.left as usize, self.top as usize);
        coverage
            .chunks_exact(grid_width)
            .skip(top)
            .take(height as usize)
            .flat_map(|row| &row[left..left + width as usize])
            .copied()
            .collect()
    }
}

/// `apply_grow_and_feather`'s amounts on coverage: grow by up to 1% and
/// feather with a Gaussian of up to 0.5% of `base` (the photo's short side on
/// this grid), a fractional grow by blending the two nearest whole ones.
fn grow_and_feather(
    coverage: &mut Vec<f32>,
    width: usize,
    height: usize,
    (grow, feather): (f32, f32),
    base: f32,
) {
    let grow_px = grow / 100.0 * base * 0.01;
    if grow_px.abs() > 0.01 {
        let reach = grow_px.abs();
        let whole = reach.floor() as usize;
        let part = reach - whole as f32;
        let dilate = grow_px > 0.0;
        let lower = rank_filter(coverage, width, height, whole, dilate);
        *coverage = if part > 0.0 {
            let upper = rank_filter(&lower, width, height, 1, dilate);
            lower
                .par_iter()
                .zip(upper.par_iter())
                .map(|(a, b)| a + (b - a) * part)
                .collect()
        } else {
            lower
        };
    }
    let sigma = feather / 100.0 * base * 0.005;
    if sigma > 0.01 {
        gaussian_blur(coverage, width, height, sigma);
    }
}

/// Maximum (`dilate`) or minimum over a (2r + 1)² square, as
/// `grayscale_dilate` / `grayscale_erode`.
fn rank_filter(src: &[f32], width: usize, height: usize, r: usize, dilate: bool) -> Vec<f32> {
    if r == 0 || width == 0 || height == 0 {
        return src.to_vec();
    }
    let pick = move |a: f32, b: f32| if dilate { a.max(b) } else { a.min(b) };
    let mut rows = vec![0.0; src.len()];
    rows.par_chunks_mut(width)
        .zip(src.par_chunks(width))
        .for_each(|(out, row)| {
            for x in 0..width {
                let (a, b) = (x.saturating_sub(r), (x + r).min(width - 1));
                *out.get_mut(x).unwrap() = row[a..=b].iter().copied().reduce(pick).unwrap();
            }
        });
    let mut out = vec![0.0; src.len()];
    out.par_chunks_mut(width).enumerate().for_each(|(y, row)| {
        let (a, b) = (y.saturating_sub(r), (y + r).min(height - 1));
        for (x, value) in row.iter_mut().enumerate() {
            *value = (a..=b).map(|yy| rows[yy * width + x]).reduce(pick).unwrap();
        }
    });
    out
}

/// Separable Gaussian blur of a single-channel image, edges clamped.
fn gaussian_blur(values: &mut [f32], width: usize, height: usize, sigma: f32) {
    if width == 0 || height == 0 || sigma <= 0.0 {
        return;
    }
    let radius = (sigma * 3.0).ceil() as isize;
    let kernel: Vec<f32> = {
        let raw: Vec<f32> = (-radius..=radius)
            .map(|i| (-(i * i) as f32 / (2.0 * sigma * sigma)).exp())
            .collect();
        let sum: f32 = raw.iter().sum();
        raw.into_iter().map(|k| k / sum).collect()
    };
    let mut rows = vec![0.0; values.len()];
    rows.par_chunks_mut(width)
        .zip(values.par_chunks(width))
        .for_each(|(out, row)| {
            for (x, value) in out.iter_mut().enumerate() {
                *value = kernel
                    .iter()
                    .enumerate()
                    .map(|(k, weight)| {
                        let xx = (x as isize + k as isize - radius).clamp(0, width as isize - 1);
                        row[xx as usize] * weight
                    })
                    .sum();
            }
        });
    values
        .par_chunks_mut(width)
        .enumerate()
        .for_each(|(y, out)| {
            for (x, value) in out.iter_mut().enumerate() {
                *value = kernel
                    .iter()
                    .enumerate()
                    .map(|(k, weight)| {
                        let yy = (y as isize + k as isize - radius).clamp(0, height as isize - 1);
                        rows[yy as usize * width + x] * weight
                    })
                    .sum();
            }
        });
}

/// Squared Euclidean distance from each pixel to the nearest `feature` pixel
/// and that pixel's index (Felzenszwalb and Huttenlocher's exact transform);
/// infinite distance and `u32::MAX` where there is none.
fn distance_transform(feature: &[bool], width: usize, height: usize) -> (Vec<f32>, Vec<u32>) {
    if width == 0 || height == 0 {
        return (Vec::new(), Vec::new());
    }
    const FAR: f64 = 1e20;
    const STRIPE: usize = 32;
    let stripe_len = STRIPE * height;
    let mut roots = vec![u32::MAX; width * height];
    // With binary input, the nearest feature within a column is either
    // the last one above or the first one below. Scan neighbouring
    // columns together and choose the earlier row at a tie, as EDT does.
    roots
        .par_chunks_mut(stripe_len)
        .enumerate()
        .for_each(|(stripe, roots)| {
            let start = stripe * STRIPE;
            let stride = STRIPE.min(width - start);
            let mut above = [u32::MAX; STRIPE];
            for (y, row) in roots.chunks_exact_mut(stride).enumerate() {
                for (x, (root, previous)) in row.iter_mut().zip(&mut above).enumerate() {
                    if feature[y * width + start + x] {
                        *previous = y as u32;
                    }
                    *root = *previous;
                }
            }
            let mut below = [u32::MAX; STRIPE];
            for (y, row) in roots.chunks_exact_mut(stride).enumerate().rev() {
                let y = y as u32;
                for (root, next) in row.iter_mut().zip(&mut below) {
                    if *root == y {
                        *next = y;
                    } else if *next != u32::MAX && (*root == u32::MAX || *next - y < y - *root) {
                        *root = *next;
                    }
                }
            }
        });

    let mut distance = vec![f32::INFINITY; width * height];
    let mut nearest = vec![u32::MAX; width * height];
    distance
        .par_chunks_mut(width)
        .zip(nearest.par_chunks_mut(width))
        .enumerate()
        .for_each_init(
            || (EdtLine::new(width), vec![0u32; width]),
            |(line, row_roots), (y, (distance, nearest))| {
                for start in (0..width).step_by(STRIPE) {
                    let stride = STRIPE.min(width - start);
                    let offset = start * height + y * stride;
                    row_roots[start..start + stride]
                        .copy_from_slice(&roots[offset..offset + stride]);
                }
                for (f, &root) in line.input.iter_mut().zip(row_roots.iter()) {
                    let dy = y as f64 - root as f64;
                    *f = if root == u32::MAX { FAR } else { dy * dy };
                }
                line.transform(|x, d, root| {
                    if d < FAR / 2.0 {
                        distance[x] = d as f32;
                        nearest[x] = (row_roots[root] as usize * width + root) as u32;
                    }
                });
            },
        );
    (distance, nearest)
}

/// Reusable scratch for the lower envelope of parabolas rooted at each
/// sample of a row.
struct EdtLine {
    input: Vec<f64>,
    roots: Vec<usize>,
    breaks: Vec<f64>,
}

impl EdtLine {
    fn new(len: usize) -> Self {
        Self {
            input: vec![0.0; len],
            roots: vec![0; len],
            breaks: vec![0.0; len + 1],
        }
    }

    fn transform(&mut self, mut output: impl FnMut(usize, f64, usize)) {
        let Self {
            input: f,
            roots: v,
            breaks: z,
        } = self;
        let n = f.len();
        v[0] = 0;
        let mut k = 0usize;
        z[0] = f64::NEG_INFINITY;
        z[1] = f64::INFINITY;
        let intersection = |q: usize, p: usize| {
            ((f[q] + (q * q) as f64) - (f[p] + (p * p) as f64)) / (2.0 * (q as f64 - p as f64))
        };
        for q in 1..n {
            // z[0] is −∞, so k never drops below zero.
            let mut s = intersection(q, v[k]);
            while s <= z[k] {
                k -= 1;
                s = intersection(q, v[k]);
            }
            k += 1;
            v[k] = q;
            z[k] = s;
            z[k + 1] = f64::INFINITY;
        }
        k = 0;
        for q in 0..n {
            while z[k + 1] < q as f64 {
                k += 1;
            }
            let p = v[k];
            let dq = q as f64 - p as f64;
            output(q, dq * dq + f[p], p);
        }
    }
}

/// Constants of Refine edge, in units of the radius where they are lengths.
#[derive(Clone, Copy, Debug)]
pub(super) struct RefineTuning {
    /// Width of the colour averages of the sure regions.
    smoothing: f32,
    /// Foreground and background separation (|F − B| / (|F| + |B|)) at which
    /// the photo starts and ends deciding.
    separation: (f32, f32),
    /// Distance of a colour from the F–B line (/ |F − B|) at which it stops
    /// and starts being trusted less.
    residual: (f32, f32),
    /// Width of the fade back to the mask at the band's edge.
    taper: f32,
    /// `maskVersion` 3: where the foreground colour is a mix of the
    /// backgrounds on both sides of the mask, the side it is mostly made of
    /// is the subject (a thin stroke inside a soft edge).
    both_sides: bool,
}

impl RefineTuning {
    const DEFAULT: Self = Self {
        smoothing: 1.0 / 12.0,
        separation: (0.02, 0.06),
        residual: (0.5, 1.0),
        taper: 0.25,
        both_sides: false,
    };

    pub(super) fn for_version(version: Option<u32>) -> Self {
        Self {
            both_sides: crate::recipe_versions::MaskVersion::new(version).refine_both_sides(),
            ..Self::DEFAULT
        }
    }
}

/// `maskVersion` 3: how far past a pixel (in radii) the sure background on
/// the far side of the mask is looked for.
const REFINE_FAR_REACH: f32 = 4.0;
/// `maskVersion` 3: the foreground colour must be at least this much more
/// one side's than the other's to choose that side as the subject.
const REFINE_MIX_MARGIN: f32 = 0.1;

/// Share of the deepest distance from the 50% line at which the sure
/// regions start when the radius reaches farther.
const SURE_SHARE: f32 = 0.8;

/// Refine edge: within `radius` pixels of the mask's 50% line the coverage
/// becomes the photo's own mix of the colours on either side. Pixels farther
/// in (the mask's sure foreground) and farther out (sure background) give
/// the colours: for each pixel near the edge, F and B are the averaged
/// colours of the nearest sure pixels, and its coverage is its linear-light
/// colour's share between them (its projection onto the F–B line); where the
/// mask is thinner than the radius, its deepest part is the sure region. Where
/// F and B are alike, or the colour is far from their line, the mask keeps
/// its own coverage; the band's edge fades back to the mask.
///
/// `maskVersion` 3 (`RefineTuning::both_sides`), for a mask thinner than the
/// radius: a thin stroke inside a soft edge has the subject's interior
/// outside it too, so B on one side is the subject. Where F lies on the line between the nearest B and the sure
/// background on the far side of the mask, F is their mix and the side it
/// is mostly made of becomes the foreground, the other the background.
/// notes: reference/local-masks-baseline.md "Task AA".
pub(super) fn refine_edge(
    coverage: &mut [f32],
    width: usize,
    height: usize,
    radius: f32,
    sampler: &SourceSampler,
    tuning: &RefineTuning,
) {
    if radius < 0.5 || width == 0 || height == 0 {
        return;
    }
    // The work area: the 50% line's bounding box, widened by the band and
    // the reach of the sure colours.
    let inside = |i: usize| coverage[i] >= 0.5;
    let contour = (0..height)
        .into_par_iter()
        .filter_map(|y| {
            let mut span: Option<(usize, usize)> = None;
            for x in 0..width {
                let i = y * width + x;
                let here = inside(i);
                let edge = (x + 1 < width && inside(i + 1) != here)
                    || (y + 1 < height && inside(i + width) != here);
                if edge {
                    span = Some(span.map_or((x, x + 1), |(a, _)| (a, x + 1)));
                }
            }
            span.map(|(a, b)| (y, a, b))
        })
        .collect::<Vec<_>>();
    let Some(first) = contour.first() else {
        return;
    };
    let (mut top, mut bottom, mut left, mut right) = (first.0, first.0, first.1, first.2);
    for (y, a, b) in &contour {
        top = top.min(*y);
        bottom = bottom.max(*y);
        left = left.min(*a);
        right = right.max(*b);
    }
    let smoothing = (radius * tuning.smoothing).max(0.75);
    let margin = (2.0 * radius + 3.0 * smoothing).ceil() as usize + 2;
    let x0 = left.saturating_sub(margin);
    let y0 = top.saturating_sub(margin);
    let x1 = (right + margin).min(width - 1);
    let y1 = (bottom + 1 + margin).min(height - 1);
    let (w, h) = (x1 - x0 + 1, y1 - y0 + 1);
    let at = |x: usize, y: usize| coverage[(y0 + y) * width + x0 + x];

    // Signed distance to the 50% line: positive inside.
    let signed: Vec<f32> = {
        let inside: Vec<bool> = (0..w * h)
            .into_par_iter()
            .map(|i| at(i % w, i / w) >= 0.5)
            .collect();
        let outside: Vec<bool> = inside.par_iter().map(|v| !v).collect();
        let (to_inside, _) = distance_transform(&inside, w, h);
        let (to_outside, _) = distance_transform(&outside, w, h);
        inside
            .par_iter()
            .zip(to_inside.par_iter().zip(&to_outside))
            .map(|(inside, (to_inside, to_outside))| {
                if *inside {
                    to_outside.sqrt()
                } else {
                    -to_inside.sqrt()
                }
            })
            .collect()
    };
    if !signed.par_iter().any(|d| d.abs() < radius) {
        return;
    }

    let position = |i: usize| ((x0 + i % w) as f32, (y0 + i / w) as f32);
    let lut = sampler.linear_lut();
    let linear = |i: usize| {
        let (x, y) = position(i);
        sampler
            .at(x, y)
            .map(|p| [lut[p[0] as usize], lut[p[1] as usize], lut[p[2] as usize]])
    };
    let finite = |i: usize| {
        let (x, y) = position(i);
        sampler.source_pixel(x, y).is_some()
    };
    // The sure regions start at the radius, or nearer the line where the
    // mask (or the gap around it) is thinner than that: a stroke narrower
    // than the radius still has a foreground.
    let deepest = |sign: f32| signed.par_iter().map(|d| d * sign).reduce(|| 0.0, f32::max);
    let foreground_depth = deepest(1.0);
    let (depth_f, depth_b) = (
        radius.min(SURE_SHARE * foreground_depth),
        radius.min(SURE_SHARE * deepest(-1.0)),
    );
    // Version 3 reads the far side only where the whole mask lies within
    // the band (a thin stroke); a wider mask has a sure foreground of its
    // own.
    let both_sides = tuning.both_sides && foreground_depth < radius;
    let sure_f: Vec<bool> = (0..w * h)
        .into_par_iter()
        .map(|i| signed[i] >= depth_f.max(1.0) && finite(i))
        .collect();
    let sure_b: Vec<bool> = (0..w * h)
        .into_par_iter()
        .map(|i| signed[i] <= -depth_b.max(1.0) && finite(i))
        .collect();
    let (_, nearest_f) = distance_transform(&sure_f, w, h);
    let (to_sure_b, nearest_b) = distance_transform(&sure_b, w, h);
    // The sure background on the far side of a pixel from its nearest one:
    // marched away from the nearest along the line through both, in steps
    // of the distance to the nearest sure background (which cannot skip
    // one).
    let far_side = |i: usize| -> Option<usize> {
        let nb = nearest_b[i] as usize;
        let (x, y) = ((i % w) as f32, (i / w) as f32);
        let (bx, by) = ((nb % w) as f32, (nb / w) as f32);
        let (vx, vy) = (x - bx, y - by);
        let len = vx.hypot(vy);
        if len < 0.5 {
            return None;
        }
        let (vx, vy) = (vx / len, vy / len);
        let reach = REFINE_FAR_REACH * radius;
        let mut t = 1.0f32;
        while t <= reach {
            let (qx, qy) = (x + vx * t, y + vy * t);
            if qx < 0.0 || qy < 0.0 || qx > (w - 1) as f32 || qy > (h - 1) as f32 {
                return None;
            }
            let q = qy.round() as usize * w + qx.round() as usize;
            let d = to_sure_b[q].sqrt();
            if d <= 1.0 {
                let hit = nearest_b[q] as usize;
                return (hit != u32::MAX as usize).then_some(hit);
            }
            t += d.max(1.0);
        }
        None
    };

    // The band's pixels with their nearest sure foreground and background
    // (and the far side's); the averaged colours are needed only there.
    let band: Vec<_> = (0..w * h)
        .into_par_iter()
        .filter_map(|i| {
            if signed[i].abs() >= radius {
                return None;
            }
            let (nf, nb) = (nearest_f[i], nearest_b[i]);
            if nf == u32::MAX || nb == u32::MAX {
                return None;
            }
            let colour = linear(i)?;
            let far = if both_sides { far_side(i) } else { None };
            Some((i, nf as usize, nb as usize, far, colour))
        })
        .collect();
    let mean_f = SureMeans::at(
        |i| linear(i).unwrap_or([0.0; 3]),
        &sure_f,
        w,
        h,
        smoothing,
        band.iter().map(|p| p.1).collect(),
    );
    let mean_b = SureMeans::at(
        |i| linear(i).unwrap_or([0.0; 3]),
        &sure_b,
        w,
        h,
        smoothing,
        band.iter()
            .flat_map(|p| std::iter::once(p.2).chain(p.3))
            .collect(),
    );

    let refined: Vec<(usize, f32)> = band
        .par_iter()
        .filter_map(|&(i, nf, nb, far, c)| {
            let distance = signed[i].abs();
            let (mut f, mut b) = (mean_f.get(nf), mean_b.get(nb));
            if let Some(far) = far {
                let b2 = mean_b.get(far);
                if let Some((t, true)) = line_share(f, b, b2, AUTO_MASK_BAND)
                    && (0.1..0.9).contains(&t)
                    && (t - 0.5).abs() >= REFINE_MIX_MARGIN
                {
                    // f is a mix of b and b2: the one it is mostly made of
                    // is the subject.
                    (f, b) = if t >= 0.5 { (b, b2) } else { (b2, b) };
                }
            }
            let d = [f[0] - b[0], f[1] - b[1], f[2] - b[2]];
            let dd = d[0] * d[0] + d[1] * d[1] + d[2] * d[2];
            if dd <= 1e-12 {
                return None;
            }
            let cb = [c[0] - b[0], c[1] - b[1], c[2] - b[2]];
            let alpha = ((cb[0] * d[0] + cb[1] * d[1] + cb[2] * d[2]) / dd).clamp(0.0, 1.0);
            let norm = |v: [f32; 3]| (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
            let separation = dd.sqrt() / (norm(f) + norm(b)).max(1e-4);
            let residual = norm([
                cb[0] - alpha * d[0],
                cb[1] - alpha * d[1],
                cb[2] - alpha * d[2],
            ]) / dd.sqrt();
            let ramp = |x: f32, (lo, hi): (f32, f32)| ((x - lo) / (hi - lo)).clamp(0.0, 1.0);
            let confidence =
                ramp(separation, tuning.separation) * (1.0 - ramp(residual, tuning.residual));
            let taper = ((radius - distance) / (radius * tuning.taper).max(1.0)).clamp(0.0, 1.0);
            let weight = confidence * taper;
            Some((i, weight * alpha + (1.0 - weight) * at(i % w, i / w)))
        })
        .collect();
    for (i, value) in refined {
        coverage[(y0 + i / w) * width + x0 + i % w] = value;
    }
}

/// Share of `a` in `c` on the line from `b` to `a`, and whether `c` lies
/// within `band` × |a − b| of that line.
fn line_share(c: [f32; 3], a: [f32; 3], b: [f32; 3], band: f32) -> Option<(f32, bool)> {
    let axis = [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let len_sq = axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2];
    if len_sq <= 1e-12 {
        return None;
    }
    let d = [c[0] - b[0], c[1] - b[1], c[2] - b[2]];
    let t = (d[0] * axis[0] + d[1] * axis[1] + d[2] * axis[2]) / len_sq;
    let r = [d[0] - t * axis[0], d[1] - t * axis[1], d[2] - t * axis[2]];
    let r_sq = r[0] * r[0] + r[1] * r[1] + r[2] * r[2];
    Some((t, r_sq < band * band * len_sq))
}

/// Sure pixels' colours averaged with the sure pixels around them
/// (normalised Gaussian convolution), computed only at the pixels asked
/// for. Each value is bit for bit what blurring the whole region would give
/// there (`gaussian_blur`'s kernel, border clamping and order of sums);
/// other pixels read zero.
struct SureMeans {
    indices: Vec<usize>,
    means: Vec<[f32; 3]>,
}

impl SureMeans {
    fn at(
        colour: impl Fn(usize) -> [f32; 3] + Sync,
        sure: &[bool],
        width: usize,
        height: usize,
        sigma: f32,
        mut indices: Vec<usize>,
    ) -> Self {
        indices.par_sort_unstable();
        indices.dedup();
        let radius = (sigma * 3.0).ceil() as isize;
        let kernel: Vec<f32> = {
            let raw: Vec<f32> = (-radius..=radius)
                .map(|i| (-(i * i) as f32 / (2.0 * sigma * sigma)).exp())
                .collect();
            let sum: f32 = raw.iter().sum();
            raw.into_iter().map(|k| k / sum).collect()
        };
        // Wide kernels can sample the same sure pixel many times. Sample
        // directly for sparse requests, or reuse an RGB grid when visiting
        // all the kernels would cost more lookups than filling the grid.
        let visits = indices.len().saturating_mul(kernel.len().saturating_pow(2));
        let grid = (visits > sure.len()).then(|| {
            sure.par_iter()
                .enumerate()
                .map(|(i, &known)| if known { colour(i) } else { [0.0; 3] })
                .collect::<Vec<_>>()
        });
        let colour_at = |i| grid.as_ref().map_or_else(|| colour(i), |grid| grid[i]);
        let means = indices
            .par_iter()
            .map(|&i| {
                if !sure[i] {
                    return [0.0; 3];
                }
                let (x, y) = ((i % width) as isize, (i / width) as isize);
                // Per channel (weight, r, g, b): the row sums first, then
                // the column sum over them, as the separable blur does.
                let mut total = [0.0f32; 4];
                for (ky, wy) in kernel.iter().enumerate() {
                    let yy = (y + ky as isize - radius).clamp(0, height as isize - 1) as usize;
                    let mut row = [0.0f32; 4];
                    for (kx, wx) in kernel.iter().enumerate() {
                        let xx = (x + kx as isize - radius).clamp(0, width as isize - 1) as usize;
                        let j = yy * width + xx;
                        let (s, c) = if sure[j] {
                            (1.0, colour_at(j))
                        } else {
                            (0.0, [0.0; 3])
                        };
                        row[0] += s * wx;
                        row[1] += c[0] * wx;
                        row[2] += c[1] * wx;
                        row[3] += c[2] * wx;
                    }
                    for k in 0..4 {
                        total[k] += row[k] * wy;
                    }
                }
                if total[0] > 0.0 {
                    [
                        total[1] / total[0],
                        total[2] / total[0],
                        total[3] / total[0],
                    ]
                } else {
                    [0.0; 3]
                }
            })
            .collect();
        Self { indices, means }
    }

    fn get(&self, i: usize) -> [f32; 3] {
        self.indices
            .binary_search(&i)
            .map_or([0.0; 3], |k| self.means[k])
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn linear_tests_band_keeps_fractional_coverage_and_matches_byte_masks() {
        let params = serde_json::json!({"startX": 0.0, "startY": 50.0,
            "endX": 100.0, "endY": 50.0, "band": {"width": 20.0, "feather": 10.0}});
        let coverage = super::linear_coverage(&params, 100, 100, 1.0, (0.0, 0.0));
        let bytes = super::super::generate_linear_bitmap(&params, 100, 100, 1.0, (0.0, 0.0));
        assert_eq!(coverage[45 * 100 + 30], 1.0);
        assert_eq!(coverage[35 * 100 + 30], 0.5);
        assert_eq!(coverage[65 * 100 + 30], 0.5);
        assert_eq!(coverage[25 * 100 + 30], 0.0);
        for (float, byte) in coverage.iter().zip(bytes.as_raw()) {
            assert_eq!((float * 255.0) as u8, *byte);
        }
    }

    use super::*;

    fn brute_force(feature: &[bool], width: usize, height: usize) -> Vec<f32> {
        (0..width * height)
            .map(|i| {
                let (x, y) = ((i % width) as f32, (i / width) as f32);
                (0..width * height)
                    .filter(|j| feature[*j])
                    .map(|j| {
                        let (fx, fy) = ((j % width) as f32, (j / width) as f32);
                        (x - fx).powi(2) + (y - fy).powi(2)
                    })
                    .fold(f32::INFINITY, f32::min)
            })
            .collect()
    }

    #[test]
    fn distance_transform_is_exact() {
        let (width, height) = (67, 17);
        let feature: Vec<bool> = (0..width * height)
            .map(|i| (i * 7919) % 31 == 0 || i == 5)
            .collect();
        let (distance, nearest) = distance_transform(&feature, width, height);
        let expected = brute_force(&feature, width, height);
        for i in 0..width * height {
            assert_eq!(distance[i], expected[i], "pixel {i}");
            let expected_root = (0..width * height)
                .filter(|&j| feature[j])
                .min_by_key(|&j| {
                    let d = (i % width).abs_diff(j % width).pow(2)
                        + (i / width).abs_diff(j / width).pow(2);
                    (d, j % width, j / width)
                })
                .unwrap();
            assert_eq!(nearest[i] as usize, expected_root, "pixel {i}");
        }
        let (none, nearest) = distance_transform(&[false; 6], 3, 2);
        assert!(none.iter().all(|d| d.is_infinite()));
        assert!(nearest.iter().all(|n| *n == u32::MAX));
    }

    /// A photo with a soft vertical edge from red (left) to blue (right),
    /// half way at `edge`, and a step mask whose 50% line is `offset` px off.
    fn soft_edge(
        width: u32,
        height: u32,
        edge: f32,
        offset: f32,
    ) -> (ParametricMaskSource, Vec<f32>) {
        let lut = srgb8_linear_lut();
        let encode = |linear: f32| {
            (0..256)
                .min_by(|a, b| {
                    (lut[*a] - linear)
                        .abs()
                        .partial_cmp(&(lut[*b] - linear).abs())
                        .unwrap()
                })
                .unwrap() as u8
        };
        let image = image::RgbaImage::from_fn(width, height, |x, _| {
            // Coverage of red in linear light: a 6 px wide ramp.
            let a = (0.5 - (x as f32 + 0.5 - edge) / 6.0).clamp(0.0, 1.0);
            Rgba([encode(0.8 * a), encode(0.05), encode(0.7 * (1.0 - a)), 255])
        });
        let source = ParametricMaskSource::new(
            Arc::new(DynamicImage::ImageRgba8(image)),
            (width as f64, height as f64),
        )
        .unwrap();
        let mask = (0..width * height)
            .map(|i| ((i % width) as f32 + 0.5 < edge + offset) as u8 as f32)
            .collect();
        (source, mask)
    }

    #[test]
    fn refine_edge_moves_the_edge_to_the_photos() {
        let (width, height) = (120, 40);
        for offset in [-9.0, 7.0] {
            let (source, mut mask) = soft_edge(width, height, 60.0, offset);
            let sampler = SourceSampler::new(&source, 1.0, (0.0, 0.0));
            refine_edge(
                &mut mask,
                width as usize,
                height as usize,
                16.0,
                &sampler,
                &RefineTuning::DEFAULT,
            );
            let row = &mask[20 * width as usize..21 * width as usize];
            // The photo's own mix: 50% at x + 0.5 = 60, a 6 px ramp.
            for (x, value) in row.iter().enumerate() {
                let expected = (0.5 - (x as f32 + 0.5 - 60.0) / 6.0).clamp(0.0, 1.0);
                assert!(
                    (value - expected).abs() < 0.03,
                    "offset {offset}, x {x}: {value} vs {expected}"
                );
            }
        }
    }

    /// `SureMeans` the old way: the whole region blurred.
    fn sure_mean(
        colours: &[[f32; 3]],
        sure: &[bool],
        width: usize,
        height: usize,
        sigma: f32,
    ) -> Vec<[f32; 3]> {
        let mut weight: Vec<f32> = sure.iter().map(|s| *s as u8 as f32).collect();
        gaussian_blur(&mut weight, width, height, sigma);
        let channels: Vec<Vec<f32>> = (0..3)
            .into_par_iter()
            .map(|c| {
                let mut channel: Vec<f32> = colours
                    .iter()
                    .zip(sure)
                    .map(|(colour, s)| if *s { colour[c] } else { 0.0 })
                    .collect();
                gaussian_blur(&mut channel, width, height, sigma);
                channel
            })
            .collect();
        (0..width * height)
            .map(|i| {
                if sure[i] && weight[i] > 0.0 {
                    [
                        channels[0][i] / weight[i],
                        channels[1][i] / weight[i],
                        channels[2][i] / weight[i],
                    ]
                } else {
                    [0.0; 3]
                }
            })
            .collect()
    }

    #[test]
    fn sure_means_match_blurring_the_whole_region() {
        let (w, h) = (90usize, 70usize);
        let colours: Vec<[f32; 3]> = (0..w * h)
            .map(|i| {
                let (x, y) = ((i % w) as f32, (i / w) as f32);
                [
                    (x * 0.37).sin().abs(),
                    (y * 0.11).cos().abs(),
                    ((x + y) * 0.05).fract(),
                ]
            })
            .collect();
        let sure: Vec<bool> = (0..w * h)
            .map(|i| (i * 7919) % 13 < 9 && i % w > 3)
            .collect();
        for sigma in [0.75f32, 3.3] {
            let whole = sure_mean(&colours, &sure, w, h, sigma);
            let lazy = SureMeans::at(
                |i| colours[i],
                &sure,
                w,
                h,
                sigma,
                (0..w * h).rev().collect(),
            );
            for (i, mean) in whole.iter().enumerate() {
                assert_eq!(lazy.get(i), *mean, "sigma {sigma}, pixel {i}");
            }
        }
    }

    #[test]
    fn refine_edge_v3_reads_a_thin_masks_far_side() {
        // A thin stroke 8 px inside a 40 px wide soft edge: its sure
        // foreground is itself a mix, and its inner outside is the subject.
        // Version 2 takes that outside for background and drops the subject;
        // version 3 keeps it and follows the photo's own mix.
        let (width, height) = (240usize, 20usize);
        let lut = srgb8_linear_lut();
        let encode = |linear: f32| {
            (0..256)
                .min_by(|a, b| {
                    (lut[*a] - linear)
                        .abs()
                        .total_cmp(&(lut[*b] - linear).abs())
                })
                .unwrap() as u8
        };
        let share = |x: f32| (0.5 - (x + 0.5 - 120.0) / 40.0).clamp(0.0, 1.0);
        let image = image::RgbaImage::from_fn(width as u32, height as u32, |x, _| {
            let a = share(x as f32);
            Rgba([encode(0.8 * a), encode(0.05), encode(0.7 * (1.0 - a)), 255])
        });
        let source = ParametricMaskSource::new(
            Arc::new(DynamicImage::ImageRgba8(image)),
            (width as f64, height as f64),
        )
        .unwrap();
        let sampler = SourceSampler::new(&source, 1.0, (0.0, 0.0));
        let stroke: Vec<f32> = (0..width * height)
            .map(|i| (((i % width) as f32 + 0.5 - 112.0).abs() < 20.0) as u8 as f32)
            .collect();
        let refined = |version: Option<u32>| {
            let mut mask = stroke.clone();
            refine_edge(
                &mut mask,
                width,
                height,
                30.0,
                &sampler,
                &RefineTuning::for_version(version),
            );
            mask[10 * width..11 * width].to_vec()
        };
        let (v2, v3) = (refined(Some(2)), refined(Some(3)));
        let mean = |row: &[f32], xs: std::ops::Range<usize>| {
            row[xs.clone()].iter().sum::<f32>() / xs.len() as f32
        };
        assert!(mean(&v2, 94..100) < 0.6, "version 2 {:?}", &v2[94..100]);
        assert!(mean(&v3, 94..100) > 0.9, "version 3 {:?}", &v3[94..100]);
        for (x, value) in v3.iter().enumerate().take(128).skip(104) {
            let expected = share(x as f32);
            assert!(
                (value - expected).abs() < 0.1,
                "x {x}: {value} vs {expected}"
            );
        }
    }

    #[test]
    fn refine_edge_leaves_alike_colours_and_far_pixels_alone() {
        let (width, height) = (80, 20);
        let image = image::RgbaImage::from_pixel(width, height, Rgba([90, 120, 60, 255]));
        let source = ParametricMaskSource::new(
            Arc::new(DynamicImage::ImageRgba8(image)),
            (width as f64, height as f64),
        )
        .unwrap();
        let sampler = SourceSampler::new(&source, 1.0, (0.0, 0.0));
        let mask: Vec<f32> = (0..width * height)
            .map(|i| (i % width) as f32 / (width - 1) as f32)
            .collect();
        let mut refined = mask.clone();
        refine_edge(&mut refined, 80, 20, 10.0, &sampler, &RefineTuning::DEFAULT);
        assert_eq!(refined, mask);
    }

    fn layer(
        mask_version: Option<u32>,
        refine_edge: Option<f32>,
        opacity: f32,
        sub: Value,
    ) -> MaskDefinition {
        serde_json::from_value(serde_json::json!({
            "id": "l", "name": "l", "visible": true, "invert": false, "opacity": opacity,
            "adjustments": {}, "subMasks": [sub],
            "maskVersion": mask_version, "refineEdge": refine_edge,
        }))
        .unwrap()
    }

    fn radial() -> Value {
        serde_json::json!({"id": "r", "type": "radial", "visible": true, "mode": "additive",
            "parameters": {"centerX": 40.3, "centerY": 30.7, "radiusX": 30.0, "radiusY": 20.0,
                           "rotation": 15.0, "feather": 0.8}})
    }

    fn brush() -> Value {
        serde_json::json!({"id": "b", "type": "brush", "visible": true, "mode": "additive",
            "parameters": {"lines": [{"tool": "brush", "brushSize": 20.0, "feather": 0.5,
                "points": [{"x": 10.0, "y": 10.0}, {"x": 60.0, "y": 40.0}]}]}})
    }

    #[test]
    fn version_two_keeps_bytes_where_they_are_exact() {
        let geometry = PhotoGeometry::default();
        let generate = |def: &MaskDefinition| {
            generate_layer_mask(def, 80, 60, 1.0, (0.0, 0.0), &geometry, None).unwrap()
        };
        // A brush layer at full opacity: the same bytes, no 16-bit plane.
        let old = generate(&layer(None, None, 100.0, brush()));
        let new = generate(&layer(Some(2), None, 100.0, brush()));
        assert!(old.wide().is_none() && new.wide().is_none());
        assert_eq!(old, new);
        // Gradients and opacity below 100% are 16-bit; their bytes are the
        // rounded coverage.
        for def in [
            layer(Some(2), None, 100.0, radial()),
            layer(Some(2), None, 37.0, brush()),
        ] {
            let mask = generate(&def);
            let wide = mask.wide().unwrap();
            for (byte, value) in mask.as_raw().iter().zip(wide) {
                assert_eq!(*byte, (*value as f32 / 65535.0 * 255.0).round() as u8);
            }
        }
        // The 16-bit radial gradient follows the shape without 8-bit steps.
        let mask = generate(&layer(Some(2), None, 100.0, radial()));
        let levels: std::collections::HashSet<u16> = mask.wide().unwrap().iter().copied().collect();
        let bytes: std::collections::HashSet<u8> = mask.as_raw().iter().copied().collect();
        assert!(
            levels.len() > 4 * bytes.len(),
            "{} vs {}",
            levels.len(),
            bytes.len()
        );
        // Without the photo, Refine edge leaves the layer as it is.
        let refined = generate(&layer(Some(2), Some(12.0), 100.0, radial()));
        assert_eq!(refined, mask);
    }

    #[test]
    fn version_four_grows_and_feathers_from_beyond_the_crop() {
        // A 400 × 240 photo whose subject ends just left of the crop.
        let (photo_w, photo_h) = (400u32, 240u32);
        let subject = GrayImage::from_fn(photo_w, photo_h, |x, y| {
            Luma([if (60..98).contains(&x) && (50..190).contains(&y) {
                255
            } else {
                0
            }])
        });
        let mut png = std::io::Cursor::new(Vec::new());
        subject.write_to(&mut png, image::ImageFormat::Png).unwrap();
        let url = format!(
            "data:image/png;base64,{}",
            general_purpose::STANDARD.encode(png.into_inner())
        );
        let sub = serde_json::json!({"id": "s", "type": "ai-subject", "visible": true,
            "mode": "additive", "parameters": {"startX": 0.0, "startY": 0.0, "endX": 0.0,
            "endY": 0.0, "maskDataBase64": url, "grow": 100.0, "feather": 100.0}});
        let geometry = PhotoGeometry::default().with_photo_size(photo_w as f64, photo_h as f64);
        let (crop, width, height) = ((100u32, 40u32), 200u32, 160u32);
        let generate = |version, w, h, offset: (u32, u32)| {
            let def = layer(Some(version), None, 100.0, sub.clone());
            let offset = (offset.0 as f32, offset.1 as f32);
            generate_layer_mask(&def, w, h, 1.0, offset, &geometry, None).unwrap()
        };
        let whole = generate(4, photo_w, photo_h, (0, 0));
        let whole = whole.wide().unwrap();
        let cut: Vec<u16> = (crop.1..crop.1 + height)
            .flat_map(|y| {
                let row = (y * photo_w + crop.0) as usize;
                whole[row..row + width as usize].to_vec()
            })
            .collect();
        // Version 4: the cropped mask is the uncropped photo's, cut.
        let cropped = generate(4, width, height, crop);
        assert_eq!(cropped.wide().unwrap(), cut.as_slice());
        assert!(
            cut[(60 * width) as usize] > 0,
            "the grown subject reaches into the crop"
        );
        // Version 3 grew and feathered the crop alone: nothing reaches in.
        let old = generate(3, width, height, crop);
        assert!(old.as_raw().iter().all(|&v| v == 0));

        // A fractional crop: its last pixel samples the photo at x = 397.5,
        // the column after it at 398.5 and 399.5 (inside the photo), where
        // the only coverage is.
        let edge = GrayImage::from_fn(photo_w, photo_h, |x, _| {
            Luma([if x == 399 { 255 } else { 0 }])
        });
        let mut png = std::io::Cursor::new(Vec::new());
        edge.write_to(&mut png, image::ImageFormat::Png).unwrap();
        let mut sub = sub.clone();
        sub["parameters"]["maskDataBase64"] = Value::from(format!(
            "data:image/png;base64,{}",
            general_purpose::STANDARD.encode(png.into_inner())
        ));
        let def = layer(Some(4), None, 100.0, sub);
        let mask = generate_layer_mask(&def, 98, 20, 1.0, (300.5, 100.0), &geometry, None).unwrap();
        assert!(
            mask.as_raw()[97] > 0,
            "the column at 399.5 grows into the crop"
        );
    }

    #[test]
    fn wide_masks_are_known_before_generating() {
        // Exports size their GPU mask array from `layer_mask_is_wide` before
        // any mask exists; a wrong answer changes the exported bytes.
        let geometry = PhotoGeometry::default();
        for version in [None, Some(2), Some(3)] {
            for refine in [None, Some(12.0)] {
                for opacity in [100.0, 61.0] {
                    for sub in [radial(), brush()] {
                        let mut def = layer(version, refine, opacity, sub);
                        for invert in [false, true] {
                            def.invert = invert;
                            let mask =
                                generate_layer_mask(&def, 80, 60, 1.0, (0.0, 0.0), &geometry, None)
                                    .unwrap();
                            assert_eq!(
                                layer_mask_is_wide(&def),
                                mask.wide().is_some(),
                                "version {version:?} refine {refine:?} opacity {opacity} invert {invert}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn version_two_opacity_from_the_cache_matches_a_fresh_mask() {
        let geometry = PhotoGeometry::default();
        for sub in [radial(), brush()] {
            for opacity in [100.0, 61.0, 3.0] {
                let def = layer(Some(2), None, opacity, sub.clone());
                let full = MaskDefinition {
                    opacity: 100.0,
                    ..def.clone()
                };
                let cache = std::sync::Mutex::new(MaskBitmapCache::new());
                cached_or_generated_mask(&cache, &full, 80, 60, 1.0, (0.0, 0.0), &geometry, None)
                    .unwrap();
                let derived = cached_or_generated_mask(
                    &cache,
                    &def,
                    80,
                    60,
                    1.0,
                    (0.0, 0.0),
                    &geometry,
                    None,
                )
                .unwrap()
                .unwrap();
                let fresh =
                    generate_layer_mask(&def, 80, 60, 1.0, (0.0, 0.0), &geometry, None).unwrap();
                assert_eq!(*derived, fresh, "opacity {opacity}");
            }
        }
    }

    /// Refine edge's cost on a preview and a full-resolution grid with a
    /// large subject (its whole outline in the band).
    /// `cargo test -p rawtonic-engine --release -- --ignored refine_edge_timing --nocapture`
    #[test]
    #[ignore = "timing"]
    fn refine_edge_timing() {
        for (width, height, radius) in [(1536u32, 1024u32, 10.0f32), (6000, 4000, 40.0)] {
            let image = image::RgbaImage::from_fn(width, height, |x, y| {
                let d = ((x as f32 - width as f32 / 2.0).powi(2)
                    + (y as f32 - height as f32 / 2.0).powi(2))
                .sqrt();
                let v = ((d / height as f32 * 7.0).sin() * 60.0 + 120.0) as u8;
                Rgba([v, 255 - v, (x % 251) as u8, 255])
            });
            let source = ParametricMaskSource::new(
                Arc::new(DynamicImage::ImageRgba8(image)),
                (width as f64, height as f64),
            )
            .unwrap();
            let sampler = SourceSampler::new(&source, 1.0, (0.0, 0.0));
            let disc: Vec<f32> = (0..width * height)
                .map(|i| {
                    let (x, y) = ((i % width) as f32, (i / width) as f32);
                    let d = ((x - width as f32 / 2.0).powi(2) + (y - height as f32 / 2.0).powi(2))
                        .sqrt();
                    (d < height as f32 * 0.4) as u8 as f32
                })
                .collect();
            // A thin stroke (narrower than the radius) across the photo.
            let stroke: Vec<f32> = (0..width * height)
                .map(|i| {
                    let (x, y) = ((i % width) as f32, (i / width) as f32);
                    let centre =
                        height as f32 / 2.0 + (x / width as f32 * 9.0).sin() * radius * 3.0;
                    ((y - centre).abs() < radius * 0.7) as u8 as f32
                })
                .collect();
            for (shape, mask) in [("disc", &disc), ("thin stroke", &stroke)] {
                for version in [2, 3] {
                    let mut times = Vec::new();
                    for _ in 0..5 {
                        let mut m = mask.clone();
                        let start = std::time::Instant::now();
                        refine_edge(
                            &mut m,
                            width as usize,
                            height as usize,
                            radius,
                            &sampler,
                            &RefineTuning::for_version(Some(version)),
                        );
                        times.push(start.elapsed().as_secs_f64() * 1000.0);
                    }
                    times.sort_by(|a, b| a.partial_cmp(b).unwrap());
                    println!(
                        "refine_edge {width}x{height} radius {radius}, {shape}, version {version}: median {:.1} ms (min {:.1}, max {:.1})",
                        times[2], times[0], times[4]
                    );
                }
            }
        }
    }

    /// The layer stage of a live brush stroke per move (the brush prefix
    /// cache keeps earlier moves): 8-bit and version 2 layers at full and
    /// 60 % opacity, a 300 px brush on a 1536 × 1024 preview.
    /// `cargo test -p rawtonic-engine --release -- --ignored brush_layer_stage_timing --nocapture`
    #[test]
    #[ignore = "timing: run with --release"]
    fn brush_layer_stage_timing() {
        let (w, h) = (1536u32, 1024u32);
        let scale = w as f32 / 7728.0;
        let geometry = PhotoGeometry::default();
        for (label, version, opacity) in [
            ("8-bit, 100%", None, 100.0),
            ("8-bit, 60%", None, 60.0),
            ("v2, 100%", Some(2), 100.0),
            ("v2, 60%", Some(2), 60.0),
        ] {
            let mut times = Vec::new();
            for stroke in 0..5 {
                clear_brush_prefixes();
                let y = 2000.0 + stroke as f64 * 300.0;
                for n in 2..=60usize {
                    let points: Vec<Value> = (0..n)
                        .map(|i| serde_json::json!({"x": 800.0 + i as f64 * 100.0, "y": y + 40.0 * (i as f64 / 6.0).sin()}))
                        .collect();
                    let sub = serde_json::json!({"id": "b", "type": "brush", "visible": true, "mode": "additive",
                        "parameters": {"lines": [{"tool": "brush", "brushSize": 300.0, "feather": 0.5,
                            "hardness": 50.0, "points": points}]}});
                    let def = layer(version, None, opacity, sub);
                    let started = std::time::Instant::now();
                    let mask = generate_layer_mask(&def, w, h, scale, (0.0, 0.0), &geometry, None);
                    times.push(started.elapsed().as_secs_f64() * 1000.0);
                    std::hint::black_box(mask);
                }
            }
            times.sort_by(f64::total_cmp);
            let at = |q: f64| times[((times.len() - 1) as f64 * q).round() as usize];
            println!(
                "{label}: layer stage per move p50 {:.2} ms, p95 {:.2} ms ({} moves)",
                at(0.5),
                at(0.95),
                times.len()
            );
        }
    }

    #[test]
    fn rank_filter_and_blur_match_their_definitions() {
        let (width, height) = (9, 7);
        let mut src = vec![0.0; width * height];
        src[3 * width + 4] = 1.0;
        let grown = rank_filter(&src, width, height, 2, true);
        for y in 0..height {
            for x in 0..width {
                let inside = x.abs_diff(4) <= 2 && y.abs_diff(3) <= 2;
                assert_eq!(grown[y * width + x], inside as u8 as f32);
            }
        }
        assert_eq!(rank_filter(&grown, width, height, 2, false), src);
        let mut flat = vec![0.25; width * height];
        gaussian_blur(&mut flat, width, height, 1.5);
        assert!(flat.iter().all(|v| (v - 0.25).abs() < 1e-6));
    }
}

/// `maskVersion` 5: components add as screen and intersect as product, on
/// the 16-bit and the 8-bit mask; older layers keep max and min.
#[cfg(test)]
mod fold_law_tests {
    use super::*;
    use serde_json::json;

    const MODES: [&str; 3] = ["additive", "subtractive", "intersect"];

    fn layer(version: Option<u32>, subs: Vec<Value>) -> MaskDefinition {
        serde_json::from_value(json!({
            "id": "l", "name": "l", "visible": true, "invert": false, "opacity": 100.0,
            "adjustments": {}, "subMasks": subs, "maskVersion": version,
        }))
        .unwrap()
    }

    /// Two radials whose soft edges cross in the middle of the frame.
    fn radial(id: &str, x: f32, mode: &str) -> Value {
        json!({"id": id, "type": "radial", "visible": true, "mode": mode,
            "parameters": {"centerX": x, "centerY": 30.0, "radiusX": 28.0, "radiusY": 24.0,
                           "rotation": 0.0, "feather": 0.9}})
    }

    /// Two soft brush strokes that cross (8-bit components).
    fn brush(id: &str, from: (f32, f32), to: (f32, f32), mode: &str) -> Value {
        json!({"id": id, "type": "brush", "visible": true, "mode": mode,
            "parameters": {"lines": [{"tool": "brush", "brushSize": 30.0, "feather": 0.9,
                "points": [{"x": from.0, "y": from.1}, {"x": to.0, "y": to.1}]}]}})
    }

    fn coverage(def: &MaskDefinition) -> (Vec<f32>, bool) {
        let mask = generate_layer_mask(
            def,
            100,
            60,
            1.0,
            (0.0, 0.0),
            &PhotoGeometry::default(),
            None,
        )
        .unwrap();
        match mask.wide() {
            Some(wide) => (wide.iter().map(|v| *v as f32 / 65535.0).collect(), true),
            None => (
                mask.as_raw().iter().map(|v| *v as f32 / 255.0).collect(),
                false,
            ),
        }
    }

    fn law(version: Option<u32>, mode: &str, a: f32, b: f32) -> f32 {
        let soft = version.is_some_and(|v| v >= 5);
        match (mode, soft) {
            ("additive", false) => a.max(b),
            ("additive", true) => a + b - a * b,
            ("intersect", false) => a.min(b),
            ("intersect", true) => a * b,
            _ => (a - b).max(0.0),
        }
    }

    /// The layer of `a` and `b` (folded by `b`'s mode) against the law on
    /// each one's own mask; returns the mean coverage where both are soft.
    fn check(version: Option<u32>, a: Value, b: Value, mode: &str) -> (f32, bool) {
        let (alone_a, wide) = coverage(&layer(version, vec![a.clone()]));
        let mut b_alone = b.clone();
        b_alone["mode"] = json!("additive");
        let (alone_b, _) = coverage(&layer(version, vec![b_alone]));
        let (both, both_wide) = coverage(&layer(version, vec![a, b]));
        assert_eq!(wide, both_wide);
        // One step of the stored precision on each input and the result.
        let tolerance = if wide { 3.0 / 65535.0 } else { 1.5 / 255.0 };
        let (mut sum, mut count) = (0.0, 0);
        for ((x, y), got) in alone_a.iter().zip(&alone_b).zip(&both) {
            let want = law(version, mode, *x, *y);
            assert!(
                (got - want).abs() <= tolerance,
                "{version:?} {mode}: {got} vs {want} from {x}, {y}"
            );
            if (0.1..0.9).contains(x) && (0.1..0.9).contains(y) {
                sum += got;
                count += 1;
            }
        }
        assert!(count > 50, "{count} soft pixels");
        (sum / count as f32, wide)
    }

    #[test]
    fn each_version_folds_soft_gradients_by_its_law() {
        for mode in MODES {
            let mut means = Vec::new();
            for version in [None, Some(2), Some(4), Some(5)] {
                let (mean, wide) = check(
                    version,
                    radial("a", 38.0, "additive"),
                    radial("b", 62.0, mode),
                    mode,
                );
                assert_eq!(wide, version.is_some());
                means.push(mean);
            }
            // Where both are soft, screen covers more than max and the product
            // less than min; the difference is the same under both laws.
            match mode {
                "additive" => assert!(means[3] > means[2] + 0.05, "{means:?}"),
                "intersect" => assert!(means[3] < means[2] - 0.05, "{means:?}"),
                _ => assert!((means[3] - means[2]).abs() < 1e-6, "{means:?}"),
            }
        }
    }

    #[test]
    fn each_version_folds_soft_brushes_by_its_law_on_the_byte_mask() {
        for mode in MODES {
            for version in [None, Some(4), Some(5)] {
                let (_, wide) = check(
                    version,
                    brush("a", (20.0, 30.0), (80.0, 30.0), "additive"),
                    brush("b", (50.0, 5.0), (50.0, 55.0), mode),
                    mode,
                );
                assert!(!wide);
            }
        }
    }

    #[test]
    fn version_four_layers_keep_their_bytes() {
        // max / min / difference of the 16-bit and 8-bit masks, as before
        // version 5: the old fold, written out.
        for mode in MODES {
            for (a, b) in [
                (radial("a", 38.0, "additive"), radial("b", 62.0, mode)),
                (
                    brush("a", (20.0, 30.0), (80.0, 30.0), "additive"),
                    brush("b", (50.0, 5.0), (50.0, 55.0), mode),
                ),
            ] {
                for version in [None, Some(4)] {
                    let mask = |subs| {
                        generate_layer_mask(
                            &layer(version, subs),
                            100,
                            60,
                            1.0,
                            (0.0, 0.0),
                            &PhotoGeometry::default(),
                            None,
                        )
                        .unwrap()
                    };
                    let mut b_alone = b.clone();
                    b_alone["mode"] = json!("additive");
                    let (ma, mb, both) = (
                        mask(vec![a.clone()]),
                        mask(vec![b_alone]),
                        mask(vec![a.clone(), b.clone()]),
                    );
                    let fold = |x: u16, y: u16| match mode {
                        "additive" => x.max(y),
                        "intersect" => x.min(y),
                        _ => x.saturating_sub(y),
                    };
                    match (ma.wide(), mb.wide(), both.wide()) {
                        (Some(x), Some(y), Some(got)) => {
                            // Folded in f32 and quantised once: max and min
                            // commute with the rounding, the difference is
                            // within one step.
                            for ((x, y), got) in x.iter().zip(y).zip(got) {
                                assert!(fold(*x, *y).abs_diff(*got) <= 1);
                            }
                        }
                        (None, None, None) => {
                            for ((x, y), got) in
                                ma.as_raw().iter().zip(mb.as_raw()).zip(both.as_raw())
                            {
                                assert_eq!(fold(*x as u16, *y as u16), *got as u16);
                            }
                        }
                        other => panic!("mixed precision {:?}", other.2.is_some()),
                    }
                }
            }
        }
    }
}

/// `gradientVersion` 2 (bell radial, eased linear): new gradients only.
#[cfg(test)]
mod gradient_version_tests {
    use super::*;
    use serde_json::json;

    fn radial(feather: f32, version: Option<u32>) -> Value {
        let mut p = json!({"centerX": 100.0, "centerY": 100.0, "radiusX": 80.0,
            "radiusY": 40.0, "rotation": 0.0, "feather": feather});
        if let Some(v) = version {
            p["gradientVersion"] = json!(v);
        }
        p
    }

    /// Coverage along the long axis at elliptical distance `d`.
    fn along(params: &Value, d: f32) -> f32 {
        let coverage = radial_coverage(params, 400, 200, 1.0, (0.0, 0.0));
        coverage[100 * 400 + (100.0 + 80.0 * d).round() as usize]
    }

    #[test]
    fn bell_radial_holds_the_core_and_runs_out_beyond_the_ellipse() {
        let p = radial(1.0, Some(2));
        assert!(along(&p, 0.0) > 0.999);
        assert!(along(&p, 0.3) > 0.97, "{}", along(&p, 0.3));
        let half = along(&p, 0.7875);
        assert!((half - 0.5).abs() < 0.01, "{half}");
        // A tenth of the effect is left just outside the ellipse.
        assert!((along(&p, 1.1) - 0.1).abs() < 0.02, "{}", along(&p, 1.1));
        assert!(along(&p, 1.5) < 0.001);
        // The straight ramp of version 1 lost 30 % at 0.3 and ended on it.
        let old = radial(1.0, None);
        assert!((along(&old, 0.3) - 0.7).abs() < 0.01);
        assert_eq!(along(&old, 1.1), 0.0);
    }

    #[test]
    fn bell_radial_is_monotonic_in_distance_and_continuous_in_feather() {
        let mut last_half = 1.0;
        for step in 1..=100 {
            let feather = step as f32 / 100.0;
            let mut last = 1.0;
            for i in 0..=200 {
                let c = bell_falloff(i as f32 / 100.0, feather);
                assert!(c <= last + 1e-6, "feather {feather} at {i}");
                last = c;
            }
            // The 50 % line moves inwards smoothly as the feather grows.
            let half = (0..=2000)
                .map(|i| i as f32 / 1000.0)
                .find(|&d| bell_falloff(d, feather) < 0.5)
                .unwrap();
            assert!(
                half <= last_half + 1e-3 && last_half - half < 0.02,
                "{feather}"
            );
            last_half = half;
        }
    }

    #[test]
    fn hard_ellipse_and_version_1_keep_their_pixels() {
        // Feather 0 is the hard ellipse in both versions.
        let hard = radial_coverage(&radial(0.0, None), 300, 200, 1.0, (0.0, 0.0));
        let hard2 = radial_coverage(&radial(0.0, Some(2)), 300, 200, 1.0, (0.0, 0.0));
        assert_eq!(hard, hard2);
        // A missing or version 1 key is the old ramp, at 8 and 16 bits.
        for v in [None, Some(1)] {
            let p = radial(0.5, v);
            let legacy = radial(0.5, None);
            assert_eq!(
                radial_coverage(&p, 300, 200, 1.0, (0.0, 0.0)),
                radial_coverage(&legacy, 300, 200, 1.0, (0.0, 0.0))
            );
            assert_eq!(
                super::super::generate_radial_bitmap(&p, 300, 200, 1.0, (0.0, 0.0), false),
                super::super::generate_radial_bitmap(&legacy, 300, 200, 1.0, (0.0, 0.0), false)
            );
        }
    }

    #[test]
    fn byte_masks_draw_the_same_bell() {
        // The 8-bit path (layers before maskVersion 2) rounds the centre to
        // whole pixels; at integer centres it is the 16-bit coverage in bytes.
        for feather in [0.1, 0.5, 1.0] {
            let p = radial(feather, Some(2));
            let coverage = radial_coverage(&p, 300, 200, 1.0, (0.0, 0.0));
            let bytes = super::super::generate_radial_bitmap(&p, 300, 200, 1.0, (0.0, 0.0), false);
            for (float, byte) in coverage.iter().zip(bytes.as_raw()) {
                assert_eq!((float * 255.0) as u8, *byte);
            }
        }
        let p = json!({"startX": 0.0, "startY": 50.0, "endX": 100.0, "endY": 50.0,
            "range": 40.0, "gradientVersion": 2});
        let coverage = linear_coverage(&p, 100, 100, 1.0, (0.0, 0.0));
        let bytes = super::super::generate_linear_bitmap(&p, 100, 100, 1.0, (0.0, 0.0));
        for (float, byte) in coverage.iter().zip(bytes.as_raw()) {
            assert_eq!((float * 255.0) as u8, *byte);
        }
    }

    #[test]
    fn eased_linear_keeps_its_lines_and_eases_between_them() {
        // Start (100 %) at y 10, central line at y 50, end (0 %) at y 90.
        let p = |v: Option<u32>| {
            let mut p =
                json!({"startX": 0.0, "startY": 50.0, "endX": 100.0, "endY": 50.0, "range": 40.0});
            if let Some(v) = v {
                p["gradientVersion"] = json!(v);
            }
            p
        };
        let new = linear_coverage(&p(Some(2)), 100, 100, 1.0, (0.0, 0.0));
        let old = linear_coverage(&p(None), 100, 100, 1.0, (0.0, 0.0));
        let at = |c: &[f32], y: usize| c[y * 100 + 30];
        assert_eq!(at(&new, 5), 1.0);
        assert_eq!(at(&new, 50), 0.5);
        assert_eq!(at(&new, 95), 0.0);
        // A quarter of the way from the start line: 0.844 instead of 0.75.
        assert!((at(&new, 30) - 0.84375).abs() < 1e-5, "{}", at(&new, 30));
        assert!((at(&old, 30) - 0.75).abs() < 1e-5);
        assert!((at(&new, 70) - 0.15625).abs() < 1e-5);
    }
}
