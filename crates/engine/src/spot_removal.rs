//! Spot removal: Lightroom's Healing / Capture One's Heal and Clone as
//! parametric, full-precision operations on the photo's base image.
//!
//! Each spot is a circle (centre, radius) with a source circle of the same
//! size. Clone copies the source with a feathered edge. Heal copies the
//! source's texture and matches it to the surroundings: the difference
//! between target and source along the circle is interpolated into the disc
//! as a harmonic function (the Poisson integral of the disc, which is what
//! Poisson image cloning solves for a circular region), so tone and colour
//! join seamlessly while the source's grain and detail come along.
//!
//! Spots are kept in the coordinates the masks use (the photo after its
//! orientation steps, flips, straightening and geometry correction, before
//! the crop) and applied in float on the base image before every
//! adjustment, so later edits see healed pixels at full precision. The
//! inherited heal/clone patches were baked as 8-bit JPEG.

use image::{DynamicImage, Rgb32FImage};
use rawtonic_recipe::geometry;
use rayon::prelude::*;
use serde::Deserialize;
use serde_json::Value;

use crate::lightroom_retouch::BaseSpot;

/// One spot as the frontend stores it (`adjustments.spots`).
#[derive(Deserialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Spot {
    #[serde(default = "default_mode")]
    pub mode: String,
    pub x: f64,
    pub y: f64,
    pub radius: f64,
    pub source_x: f64,
    pub source_y: f64,
    /// Soft edge, 0–100 % of the radius.
    #[serde(default = "default_feather")]
    pub feather: f64,
    /// 0–100.
    #[serde(default = "default_opacity")]
    pub opacity: f64,
    #[serde(default = "default_visible")]
    pub visible: bool,
    /// A brush stroke (Lightroom's heal strokes, Capture One's heal mask):
    /// the path the brush of `radius` followed. `x`/`y` is its first point
    /// and `sourceX`/`sourceY` where that point copies from, so the whole
    /// stroke copies from one offset. Fewer than two points: a circle.
    #[serde(default)]
    pub points: Vec<StrokePoint>,
}

#[derive(Deserialize, serde::Serialize, Debug, Clone, Copy, PartialEq)]
pub struct StrokePoint {
    pub x: f64,
    pub y: f64,
}

fn default_mode() -> String {
    "heal".into()
}
fn default_feather() -> f64 {
    0.0
}
fn default_opacity() -> f64 {
    100.0
}
fn default_visible() -> bool {
    true
}

/// The visible spots of a recipe.
pub fn spots(adjustments: &Value) -> Vec<Spot> {
    adjustments
        .get("spots")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| serde_json::from_value::<Spot>(item.clone()).ok())
                .filter(|s| s.visible && s.radius > 0.5 && s.opacity > 0.0)
                .collect()
        })
        .unwrap_or_default()
}

/// `adjustments` with its spots placed for a copy of the base image at
/// `scale` of its full resolution (spot positions and sizes are in
/// full-resolution pixels of the mask frame). Keep geometry for legacy spots.
pub fn scaled_spots_recipe(adjustments: &Value, scale: f64) -> Value {
    let mut recipe = crate::mask_generation::mask_warp(adjustments);
    for key in [
        geometry::ORIENTATION_STEPS.name(),
        geometry::ROTATION.name(),
        geometry::FLIP_HORIZONTAL.name(),
        geometry::FLIP_VERTICAL.name(),
    ] {
        if let Some(value) = adjustments.get(key) {
            recipe[key] = value.clone();
        }
    }
    let Some(items) = adjustments.get("spots").and_then(Value::as_array) else {
        return recipe;
    };
    let scale_value = |item: &mut Value, key: &str| {
        if let Some(v) = item.get(key).and_then(Value::as_f64) {
            item[key] = serde_json::json!(v * scale);
        }
    };
    let spots: Vec<Value> = items
        .iter()
        .cloned()
        .map(|mut item| {
            for key in ["x", "y", "radius", "sourceX", "sourceY"] {
                scale_value(&mut item, key);
            }
            if let Some(points) = item.get_mut("points").and_then(Value::as_array_mut) {
                for point in points {
                    scale_value(point, "x");
                    scale_value(point, "y");
                }
            }
            item
        })
        .collect();
    recipe["spots"] = Value::Array(spots);
    recipe
}

/// Whether the recipe has spots to apply, Lightroom's imported ones not yet
/// placed included (`lightroom_retouch`).
pub fn has_spots(adjustments: &Value) -> bool {
    !spots(adjustments).is_empty() || crate::lightroom_retouch::has_renderable(adjustments, "spots")
}

/// Mask-frame dimensions of a base image (orientation steps swap them).
pub(crate) fn mask_frame(adjustments: &Value, width: u32, height: u32) -> (f64, f64) {
    let steps = adjustments[geometry::ORIENTATION_STEPS.name()]
        .as_u64()
        .unwrap_or(0);
    if steps % 2 == 1 {
        (height as f64, width as f64)
    } else {
        (width as f64, height as f64)
    }
}

/// A mask-frame point in base-image pixels.
pub(crate) fn to_base(adjustments: &Value, frame: (f64, f64), x: f64, y: f64) -> (f64, f64) {
    crate::image_processing::inverse_transform_point(x, y, frame.0, frame.1, adjustments)
}

/// Read a spot in its drawing geometry. An absent warp inherits the
/// current correction, while an empty one explicitly selects identity.
pub(crate) fn spot_geometry(item: &Value, current: &Value) -> Value {
    let frame = &item["frame"];
    let mut geometry = frame["warp"]
        .as_object()
        .cloned()
        .map(Value::Object)
        .unwrap_or_else(|| crate::mask_generation::mask_warp(current));
    for key in [
        "orientationSteps",
        "rotation",
        "flipHorizontal",
        "flipVertical",
    ] {
        geometry[key] = if frame.is_object() {
            &frame[key]
        } else {
            &current[key]
        }
        .clone();
    }
    geometry
}

/// Display only. Each point of a stroke copies from a fixed offset in
/// decoded pixels, which need not be a translation on the screen.
pub fn shown_spot(item: &Value, current: &Value, width: u32, height: u32) -> Option<Value> {
    let previous = spot_geometry(item, current);
    let from = mask_frame(&previous, width, height);
    let to = mask_frame(current, width, height);
    let base = |x, y| to_base(&previous, from, x, y);
    let project = |p| crate::red_eye::to_mask(current, to, p);
    let mut shown = carry_spot(item, &|x, y| project(base(x, y)))?;
    if let Some(radius) = carried_radius((&previous, from), (current, to), item, &shown) {
        shown["radius"] = serde_json::json!(radius);
    }
    let centre = base(item["x"].as_f64()?, item["y"].as_f64()?);
    let source = base(item["sourceX"].as_f64()?, item["sourceY"].as_f64()?);
    let edge = base(
        item["x"].as_f64()? + item["radius"].as_f64()?,
        item["y"].as_f64()?,
    );
    let radius = (edge.0 - centre.0).hypot(edge.1 - centre.1);
    let src = (shown["sourceX"].as_f64()?, shown["sourceY"].as_f64()?);
    shown["sourceRadius"] = serde_json::json!(crate::lightroom_retouch::mask_radius(
        current, to, src, source, radius
    ));
    if let Some(points) = item["points"].as_array() {
        let path = points
            .iter()
            .map(|p| {
                let (x, y) = base(p["x"].as_f64()?, p["y"].as_f64()?);
                let (x, y) = project((
                    x + (source.0 - centre.0).round(),
                    y + (source.1 - centre.1).round(),
                ))?;
                Some(serde_json::json!({"x":x,"y":y}))
            })
            .collect::<Option<Vec<_>>>()?;
        shown["sourcePoints"] = Value::Array(path);
    }
    Some(shown)
}

/// The radius `carried` needs for its disc to be as wide in the photo's
/// pixels as `item`'s was; none when it already is (to a thousandth).
fn carried_radius(
    (previous, from): (&Value, (f64, f64)),
    (next, to): (&Value, (f64, f64)),
    item: &Value,
    carried: &Value,
) -> Option<f64> {
    let num = |value: &Value, key: &str| value.get(key).and_then(Value::as_f64);
    let (x, y, r) = (num(item, "x")?, num(item, "y")?, num(item, "radius")?);
    let (nx, ny) = (num(carried, "x")?, num(carried, "y")?);
    let width = |adjustments: &Value, frame, x: f64, y: f64, length: f64| {
        let (cx, cy) = to_base(adjustments, frame, x, y);
        let (ex, ey) = to_base(adjustments, frame, x + length, y);
        (ex - cx).hypot(ey - cy)
    };
    let was = width(previous, from, x, y, r);
    let unit = width(next, to, nx, ny, 1.0);
    if !(was > 0.0 && unit > 1e-9 && r > 0.0) {
        return None;
    }
    // The scale of one pixel is a start; under strong perspective it
    // changes along a large heal, so the radius is fitted over its whole
    // distance (a fixed point, a few steps).
    let mut radius = was / unit;
    for _ in 0..12 {
        let reached = width(next, to, nx, ny, radius);
        if !(reached > 1e-9 && reached.is_finite()) {
            break;
        }
        let fitted = radius * was / reached;
        let done = (fitted - radius).abs() <= 1e-6 * radius;
        radius = fitted;
        if done {
            break;
        }
    }
    ((radius - r).abs() > 1e-3 * r && radius.is_finite()).then_some(radius)
}

/// One spot with every point moved by `carry` (none when a point cannot be).
fn carry_spot(item: &Value, carry: &impl Fn(f64, f64) -> Option<(f64, f64)>) -> Option<Value> {
    let mut out = item.clone();
    let put = |value: &mut Value, kx: &str, ky: &str| -> Option<()> {
        let (x, y) = (value.get(kx)?.as_f64()?, value.get(ky)?.as_f64()?);
        let (x, y) = carry(x, y)?;
        value[kx] = serde_json::json!(x);
        value[ky] = serde_json::json!(y);
        Some(())
    };
    put(&mut out, "x", "y")?;
    put(&mut out, "sourceX", "sourceY")?;
    if let Some(points) = out.get_mut("points").and_then(Value::as_array_mut) {
        for point in points {
            put(point, "x", "y")?;
        }
    }
    Some(out)
}

/// Working space for healing: square root of the (linear) values, so the
/// interpolated difference behaves perceptually and never goes negative.
fn encode(v: f32) -> f32 {
    v.max(0.0).sqrt()
}
fn decode(v: f32) -> f32 {
    v.max(0.0) * v.max(0.0)
}

fn sample(image: &Rgb32FImage, x: f64, y: f64) -> [f32; 3] {
    let (w, h) = image.dimensions();
    let x = x.clamp(0.0, w as f64 - 1.0);
    let y = y.clamp(0.0, h as f64 - 1.0);
    let (x0, y0) = (x.floor() as u32, y.floor() as u32);
    let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
    let (fx, fy) = ((x - x0 as f64) as f32, (y - y0 as f64) as f32);
    let p = |xx, yy| image.get_pixel(xx, yy).0;
    let (a, b, c, d) = (p(x0, y0), p(x1, y0), p(x0, y1), p(x1, y1));
    std::array::from_fn(|i| {
        (a[i] * (1.0 - fx) + b[i] * fx) * (1.0 - fy) + (c[i] * (1.0 - fx) + d[i] * fx) * fy
    })
}

/// Coverage of a pixel at `distance` from the centre: full inside the
/// feathered edge, a smoothstep to zero at the radius.
pub(crate) fn coverage(distance: f64, radius: f64, feather: f64) -> f32 {
    let inner = radius * (1.0 - feather.clamp(0.0, 1.0));
    if distance <= inner {
        return 1.0;
    }
    if distance >= radius {
        return 0.0;
    }
    let t = ((radius - distance) / (radius - inner).max(1e-6)) as f32;
    t * t * (3.0 - 2.0 * t)
}

/// Heals or clones one spot in base-image pixels (`centre`, `radius`,
/// `offset` from target to source).
fn apply_spot(
    image: &mut Rgb32FImage,
    centre: (f64, f64),
    radius: f64,
    offset: (f64, f64),
    heal: bool,
    feather: f64,
    opacity: f32,
) {
    let (w, h) = image.dimensions();
    let (cx, cy) = centre;
    let x0 = (cx - radius).floor().max(0.0) as u32;
    let y0 = (cy - radius).floor().max(0.0) as u32;
    let x1 = ((cx + radius).ceil() as i64).clamp(0, w as i64 - 1) as u32;
    let y1 = ((cy + radius).ceil() as i64).clamp(0, h as i64 - 1) as u32;
    if x0 > x1 || y0 > y1 {
        return;
    }

    // Target − source along the circle (working space), averaged over a
    // thin band and smoothed along the circle so that grain and single
    // texture pixels do not print into the healed area.
    let boundary: Vec<[f32; 3]> = if heal {
        let count = ((std::f64::consts::TAU * radius / 1.5).round() as usize).clamp(24, 720);
        let raw: Vec<[f32; 3]> = (0..count)
            .map(|k| {
                let phi = std::f64::consts::TAU * k as f64 / count as f64;
                let (c, s) = (phi.cos(), phi.sin());
                let mut acc = [0.0f32; 3];
                for band in [-1.0, 0.0, 1.0] {
                    let r = (radius + band).max(0.5);
                    let t = sample(image, cx + r * c, cy + r * s);
                    let src = sample(image, cx + offset.0 + r * c, cy + offset.1 + r * s);
                    for i in 0..3 {
                        acc[i] += (encode(t[i]) - encode(src[i])) / 3.0;
                    }
                }
                acc
            })
            .collect();
        let reach = (count / 48).max(1);
        (0..count)
            .map(|k| {
                let mut acc = [0.0f32; 3];
                for j in 0..=2 * reach {
                    let v = raw[(k + count + j - reach) % count];
                    for i in 0..3 {
                        acc[i] += v[i];
                    }
                }
                acc.map(|v| v / (2 * reach + 1) as f32)
            })
            .collect()
    } else {
        Vec::new()
    };
    let angles: Vec<(f64, f64)> = (0..boundary.len())
        .map(|k| {
            let phi = std::f64::consts::TAU * k as f64 / boundary.len() as f64;
            (phi.cos(), phi.sin())
        })
        .collect();

    let width = (x1 - x0 + 1) as usize;
    let snapshot = &*image;
    let rows: Vec<(u32, Vec<Option<[f32; 3]>>)> = (y0..=y1)
        .into_par_iter()
        .map(|y| {
            let row = (0..width)
                .map(|i| {
                    let x = x0 + i as u32;
                    let (dx, dy) = (x as f64 - cx, y as f64 - cy);
                    let distance = dx.hypot(dy);
                    let alpha = coverage(distance, radius, feather) * opacity;
                    if alpha <= 0.0 {
                        return None;
                    }
                    let target = snapshot.get_pixel(x, y).0;
                    let source = sample(snapshot, x as f64 + offset.0, y as f64 + offset.1);
                    let replaced = if heal {
                        // Discrete Poisson integral of the disc.
                        let r2 = distance * distance;
                        let rr = radius * radius;
                        let mut weight_sum = 0.0f64;
                        let mut acc = [0.0f64; 3];
                        for (b, (c, s)) in boundary.iter().zip(&angles) {
                            let along = dx * c + dy * s;
                            let wgt =
                                ((rr - r2) / (rr + r2 - 2.0 * radius * along).max(1e-9)).max(0.0);
                            weight_sum += wgt;
                            for i in 0..3 {
                                acc[i] += wgt * b[i] as f64;
                            }
                        }
                        let m = acc.map(|v| (v / weight_sum.max(1e-12)) as f32);
                        std::array::from_fn(|i| decode(encode(source[i]) + m[i]))
                    } else {
                        source
                    };
                    Some(std::array::from_fn(|i| {
                        target[i] + (replaced[i] - target[i]) * alpha
                    }))
                })
                .collect();
            (y, row)
        })
        .collect();
    for (y, row) in rows {
        for (i, value) in row.into_iter().enumerate() {
            if let Some(v) = value {
                image.put_pixel(x0 + i as u32, y, image::Rgb(v));
            }
        }
    }
}

/// Distance from `p` to the polyline `path`.
fn distance_to_path(p: (f64, f64), path: &[(f64, f64)]) -> f64 {
    let mut best = f64::INFINITY;
    for pair in path.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let (vx, vy) = (b.0 - a.0, b.1 - a.1);
        let length2 = vx * vx + vy * vy;
        let t = if length2 > 0.0 {
            (((p.0 - a.0) * vx + (p.1 - a.1) * vy) / length2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        best = best.min((p.0 - a.0 - t * vx).hypot(p.1 - a.1 - t * vy));
    }
    best
}

/// Solves Laplace's equation for `u` where `free` is set, with the other
/// cells as fixed (Dirichlet) values: the membrane that Poisson cloning adds
/// to the source. Cascadic multigrid: the problem is solved on a grid of half
/// the size, carried up as the starting value and smoothed with red-black
/// Gauss-Seidel sweeps; cells beyond the grid's edge are left out (Neumann).
fn solve_laplace(u: &mut [[f32; 3]], free: &[bool], width: usize, height: usize) {
    // Over-relaxation of the sweeps.
    const OMEGA: f32 = 1.6;
    if !free.iter().any(|&f| f) {
        return;
    }
    let sweeps = if width.max(height) <= 16 {
        // The coarsest grid: converge outright.
        400
    } else {
        let (cw, ch) = (width.div_ceil(2), height.div_ceil(2));
        let mut coarse = vec![[0.0f32; 3]; cw * ch];
        let mut coarse_free = vec![true; cw * ch];
        for cy in 0..ch {
            for cx in 0..cw {
                // A coarse cell is fixed when any of its cells is, at their mean.
                let mut sum = [0.0f32; 3];
                let mut fixed = 0;
                for (x, y) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let (fx, fy) = (2 * cx + x, 2 * cy + y);
                    if fx < width && fy < height && !free[fy * width + fx] {
                        let v = u[fy * width + fx];
                        for i in 0..3 {
                            sum[i] += v[i];
                        }
                        fixed += 1;
                    }
                }
                if fixed > 0 {
                    coarse[cy * cw + cx] = sum.map(|v| v / fixed as f32);
                    coarse_free[cy * cw + cx] = false;
                }
            }
        }
        solve_laplace(&mut coarse, &coarse_free, cw, ch);
        for y in 0..height {
            for x in 0..width {
                if free[y * width + x] {
                    u[y * width + x] = coarse[(y / 2) * cw + x / 2];
                }
            }
        }
        60
    };
    // Free cells of each colour; same-coloured cells never neighbour, so a
    // colour can be updated in place or in parallel.
    let colours: [Vec<usize>; 2] = std::array::from_fn(|colour| {
        (0..width * height)
            .filter(|&i| free[i] && (i % width + i / width) % 2 == colour)
            .collect()
    });
    let relaxed = |u: &[[f32; 3]], at: usize| -> [f32; 3] {
        let (x, y) = (at % width, at / width);
        let mut sum = [0.0f32; 3];
        let mut n = 0.0f32;
        let mut add = |i: usize| {
            for c in 0..3 {
                sum[c] += u[i][c];
            }
            n += 1.0;
        };
        if x > 0 {
            add(at - 1);
        }
        if x + 1 < width {
            add(at + 1);
        }
        if y > 0 {
            add(at - width);
        }
        if y + 1 < height {
            add(at + width);
        }
        let old = u[at];
        if n == 0.0 {
            return old;
        }
        std::array::from_fn(|c| old[c] + OMEGA * (sum[c] / n - old[c]))
    };
    let mut buffer = Vec::new();
    for _ in 0..sweeps {
        for cells in &colours {
            if cells.len() < 32_768 {
                for &at in cells {
                    u[at] = relaxed(u, at);
                }
            } else {
                let snapshot = &*u;
                cells
                    .par_iter()
                    .map(|&at| relaxed(snapshot, at))
                    .collect_into_vec(&mut buffer);
                for (&at, v) in cells.iter().zip(&buffer) {
                    u[at] = *v;
                }
            }
        }
    }
}

/// Heals or clones a brush stroke in base-image pixels: the area within
/// `radius` of `path`, copied from `offset` (whole pixels). Heal solves for
/// the smooth membrane that joins the copy to the target along the stroke's
/// edge (Poisson cloning for any shape; on a disc it is the Poisson integral
/// `apply_spot` uses), in the same square-root working space.
fn apply_stroke(
    image: &mut Rgb32FImage,
    path: &[(f64, f64)],
    radius: f64,
    offset: (f64, f64),
    heal: bool,
    feather: f64,
    opacity: f32,
) {
    let (w, h) = image.dimensions();
    // Smoothing of the edge difference, as along the disc's rim (about an
    // eighth of the radius each side), so grain does not print in.
    let reach = ((radius * 0.13).round() as usize).max(1);
    let margin = radius + reach as f64 + 2.0;
    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for p in path {
        x0 = x0.min(p.0 - margin);
        y0 = y0.min(p.1 - margin);
        x1 = x1.max(p.0 + margin);
        y1 = y1.max(p.1 + margin);
    }
    let x0 = x0.floor().max(0.0) as u32;
    let y0 = y0.floor().max(0.0) as u32;
    let x1 = (x1.ceil() as i64).clamp(0, w as i64 - 1) as u32;
    let y1 = (y1.ceil() as i64).clamp(0, h as i64 - 1) as u32;
    if x0 > x1 || y0 > y1 {
        return;
    }
    let (gw, gh) = ((x1 - x0 + 1) as usize, (y1 - y0 + 1) as usize);
    let source_at = |x: u32, y: u32| sample(image, x as f64 + offset.0, y as f64 + offset.1);

    let alpha: Vec<f32> = (0..gw * gh)
        .into_par_iter()
        .map(|i| {
            let p = ((x0 as usize + i % gw) as f64, (y0 as usize + i / gw) as f64);
            coverage(distance_to_path(p, path), radius, feather) * opacity
        })
        .collect();

    let membrane: Vec<[f32; 3]> = if heal {
        // Target − source over the grid; inside the stroke it is solved for.
        let difference: Vec<[f32; 3]> = (0..gw * gh)
            .into_par_iter()
            .map(|i| {
                let (x, y) = (x0 + (i % gw) as u32, y0 + (i / gw) as u32);
                let t = image.get_pixel(x, y).0;
                let s = source_at(x, y);
                std::array::from_fn(|c| encode(t[c]) - encode(s[c]))
            })
            .collect();
        let free: Vec<bool> = alpha.iter().map(|&a| a > 0.0).collect();
        // Edge values: the mean difference of the outside cells within
        // `reach` (summed-area tables of the masked difference).
        let stride = gw + 1;
        let mut sums = vec![[0.0f64; 4]; stride * (gh + 1)];
        for y in 0..gh {
            for x in 0..gw {
                let i = y * gw + x;
                let mut v = [0.0f64; 4];
                if !free[i] {
                    for c in 0..3 {
                        v[c] = difference[i][c] as f64;
                    }
                    v[3] = 1.0;
                }
                let (up, left, diag) = (
                    sums[y * stride + x + 1],
                    sums[(y + 1) * stride + x],
                    sums[y * stride + x],
                );
                sums[(y + 1) * stride + x + 1] =
                    std::array::from_fn(|c| v[c] + up[c] + left[c] - diag[c]);
            }
        }
        let mut u: Vec<[f32; 3]> = (0..gw * gh)
            .into_par_iter()
            .map(|i| {
                if free[i] {
                    return [0.0; 3];
                }
                let (x, y) = (i % gw, i / gw);
                let (ax, ay) = (x.saturating_sub(reach), y.saturating_sub(reach));
                let (bx, by) = ((x + reach + 1).min(gw), (y + reach + 1).min(gh));
                let s: [f64; 4] = std::array::from_fn(|c| {
                    sums[by * stride + bx][c]
                        - sums[ay * stride + bx][c]
                        - sums[by * stride + ax][c]
                        + sums[ay * stride + ax][c]
                });
                std::array::from_fn(|c| (s[c] / s[3].max(1.0)) as f32)
            })
            .collect();
        solve_laplace(&mut u, &free, gw, gh);
        u
    } else {
        Vec::new()
    };

    let snapshot = &*image;
    let updates: Vec<(u32, u32, [f32; 3])> = (0..gw * gh)
        .into_par_iter()
        .filter_map(|i| {
            let a = alpha[i];
            if a <= 0.0 {
                return None;
            }
            let (x, y) = (x0 + (i % gw) as u32, y0 + (i / gw) as u32);
            let target = snapshot.get_pixel(x, y).0;
            let source = source_at(x, y);
            let replaced: [f32; 3] = if heal {
                std::array::from_fn(|c| decode(encode(source[c]) + membrane[i][c]))
            } else {
                source
            };
            Some((
                x,
                y,
                std::array::from_fn(|c| target[c] + (replaced[c] - target[c]) * a),
            ))
        })
        .collect();
    for (x, y, v) in updates {
        image.put_pixel(x, y, image::Rgb(v));
    }
}

/// The base image with the recipe's spots applied (float RGB), or `None`
/// without visible spots.
///
/// Lightroom's imported spots not yet placed (`lightroom_retouch`) apply
/// where they stand in the list, placed on this base image exactly as the
/// editor will place them (`placed_spot`), so opening the photo changes no
/// pixel; one the geometry cannot show is applied at its base pixels.
pub fn apply_spots(base: &DynamicImage, adjustments: &Value) -> Option<DynamicImage> {
    let (width, height) = (base.width(), base.height());
    let spots: Vec<(Spot, BaseSpot)> = adjustments
        .get("spots")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let placed = if item.get(crate::lightroom_retouch::PENDING).is_some() {
                match crate::lightroom_retouch::placed_spot(item, adjustments, width, height, None)
                {
                    Some(placed) => placed,
                    None => return unplaceable(item, width, height),
                }
            } else {
                item.clone()
            };
            let adjustments = &spot_geometry(&placed, adjustments);
            let frame = mask_frame(adjustments, width, height);
            let spot = serde_json::from_value::<Spot>(placed).ok()?;
            let centre = to_base(adjustments, frame, spot.x, spot.y);
            let edge = to_base(adjustments, frame, spot.x + spot.radius, spot.y);
            let base = BaseSpot {
                centre,
                radius: (edge.0 - centre.0).hypot(edge.1 - centre.1),
                source: to_base(adjustments, frame, spot.source_x, spot.source_y),
                path: if spot.points.len() >= 2 {
                    spot.points
                        .iter()
                        .map(|p| to_base(adjustments, frame, p.x, p.y))
                        .collect()
                } else {
                    Vec::new()
                },
            };
            Some((spot, base))
        })
        .filter(|(s, _)| s.visible && s.radius > 0.5 && s.opacity > 0.0)
        .collect();
    if spots.is_empty() {
        return None;
    }
    let mut image = base.to_rgb32f();
    for (spot, base) in &spots {
        let BaseSpot { centre, source, .. } = *base;
        let radius = base.radius.max(0.5);
        if base.path.len() >= 2 {
            let path = &base.path;
            // The offset is taken at the first point, which `x`/`y` holds.
            let first = path[0];
            apply_stroke(
                &mut image,
                path,
                radius,
                ((source.0 - first.0).round(), (source.1 - first.1).round()),
                spot.mode != "clone",
                spot.feather / 100.0,
                (spot.opacity / 100.0).clamp(0.0, 1.0) as f32,
            );
            continue;
        }
        apply_spot(
            &mut image,
            centre,
            radius,
            // Whole pixels: a fractional offset would resample (blur) the
            // copied texture; Camera Raw's heals keep full grain.
            ((source.0 - centre.0).round(), (source.1 - centre.1).round()),
            spot.mode != "clone",
            spot.feather / 100.0,
            (spot.opacity / 100.0).clamp(0.0, 1.0) as f32,
        );
    }
    Some(DynamicImage::ImageRgb32F(image))
}

/// A pending Lightroom spot the geometry cannot show in the mask frame, at
/// its base pixels (`apply_spots`).
fn unplaceable(item: &Value, width: u32, height: u32) -> Option<(Spot, BaseSpot)> {
    let base =
        crate::lightroom_retouch::base_spot(item, f64::from(width), f64::from(height), None)?;
    // Its settings with the base geometry, for the visibility filter.
    let mut settings = item.clone();
    settings["x"] = base.centre.0.into();
    settings["y"] = base.centre.1.into();
    settings["radius"] = base.radius.into();
    settings["sourceX"] = base.source.0.into();
    settings["sourceY"] = base.source.1.into();
    settings["points"] = Value::Array(Vec::new());
    Some((serde_json::from_value::<Spot>(settings).ok()?, base))
}

/// Mean squared difference (working space) between the surroundings of a
/// target circle and of a candidate source circle: rings at 1.1–1.7 radii.
fn surround_difference(
    image: &Rgb32FImage,
    target: (f64, f64),
    source: (f64, f64),
    radius: f64,
) -> f64 {
    let mut sum = 0.0;
    let mut count = 0usize;
    for ring in [1.1, 1.35, 1.7] {
        let samples = 48;
        for k in 0..samples {
            let phi = std::f64::consts::TAU * k as f64 / samples as f64;
            let (c, s) = (phi.cos() * ring * radius, phi.sin() * ring * radius);
            let a = sample(image, target.0 + c, target.1 + s);
            let b = sample(image, source.0 + c, source.1 + s);
            for i in 0..3 {
                let d = (encode(a[i]) - encode(b[i])) as f64;
                sum += d * d;
            }
            count += 3;
        }
    }
    sum / count.max(1) as f64
}

/// Mean and standard deviation per channel (working space) of samples on
/// rings at the given multiples of `radius` around `centre`.
fn ring_statistics(
    image: &Rgb32FImage,
    centre: (f64, f64),
    radius: f64,
    rings: &[f64],
) -> ([f64; 3], [f64; 3]) {
    let mut sum = [0.0f64; 3];
    let mut sq = [0.0f64; 3];
    let mut n = 0.0;
    for ring in rings {
        let samples = if *ring == 0.0 { 1 } else { 40 };
        for k in 0..samples {
            let phi = std::f64::consts::TAU * k as f64 / samples as f64;
            let v = sample(
                image,
                centre.0 + ring * radius * phi.cos(),
                centre.1 + ring * radius * phi.sin(),
            );
            for i in 0..3 {
                let e = encode(v[i]) as f64;
                sum[i] += e;
                sq[i] += e * e;
            }
            n += 1.0;
        }
    }
    let mean = sum.map(|v| v / n);
    let std = std::array::from_fn(|i| (sq[i] / n - mean[i] * mean[i]).max(0.0).sqrt());
    (mean, std)
}

/// The best source centre (base pixels) for a target circle: the candidate
/// whose surroundings match the target's best, at 2.5–5 radii, whole
/// circle and surroundings inside the photo; slightly prefers near ones.
pub(crate) fn best_source(
    image: &Rgb32FImage,
    target: (f64, f64),
    radius: f64,
) -> Option<(f64, f64)> {
    best_source_with(image, target, radius, &[], 0.0)
}

/// Mean squared deviation (working space, per channel) of a circle's
/// inside from the plane through its rim: what a heal copies on top of
/// the smooth fill its boundary gives (a speck, a cloud's edge, a
/// curved gradient), which a flat source does not add.
fn uneven_inside(image: &Rgb32FImage, centre: (f64, f64), radius: f64) -> f64 {
    // The plane through the rim, from its first harmonics.
    let samples = 32;
    let mut c = [[0.0f64; 3]; 3];
    for k in 0..samples {
        let phi = std::f64::consts::TAU * k as f64 / samples as f64;
        let (cs, sn) = (phi.cos(), phi.sin());
        let v = sample(image, centre.0 + radius * cs, centre.1 + radius * sn);
        for i in 0..3 {
            let e = encode(v[i]) as f64;
            c[i][0] += e / samples as f64;
            c[i][1] += 2.0 * e * cs / samples as f64;
            c[i][2] += 2.0 * e * sn / samples as f64;
        }
    }
    let mut sum = 0.0;
    let mut count = 0usize;
    for ring in [0.0, 0.25, 0.5, 0.75] {
        let n = if ring == 0.0 { 1 } else { 24 };
        for k in 0..n {
            let phi = std::f64::consts::TAU * k as f64 / n as f64;
            let (cs, sn) = (phi.cos() * ring, phi.sin() * ring);
            let v = sample(image, centre.0 + radius * cs, centre.1 + radius * sn);
            for i in 0..3 {
                let d = encode(v[i]) as f64 - (c[i][0] + c[i][1] * cs + c[i][2] * sn);
                sum += d * d;
            }
            count += 3;
        }
    }
    sum / count as f64
}

/// `best_source`, leaving out sources whose circle reaches any of `avoid`
/// (centre, radius: other dust) and adding `uneven` × the source's uneven
/// inside (`uneven_inside`) to each candidate's score.
pub(crate) fn best_source_with(
    image: &Rgb32FImage,
    target: (f64, f64),
    radius: f64,
    avoid: &[((f64, f64), f64)],
    uneven: f64,
) -> Option<(f64, f64)> {
    best_source_excluding(image, target, radius, avoid, uneven, &[])
}

/// Whether `path` (a stroke's points, one for a circle) and the circle at
/// `centre` of `radius` overlap: a point of the path inside it, or a path
/// segment crossing its rim.
pub(crate) fn path_reaches(path: &[(f64, f64)], centre: (f64, f64), radius: f64) -> bool {
    let distance = |p: (f64, f64)| (p.0 - centre.0).hypot(p.1 - centre.1);
    if path.iter().any(|p| distance(*p) < radius) {
        return true;
    }
    if path.len() < 2 {
        return false;
    }
    let mut best = f64::INFINITY;
    for pair in path.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let (vx, vy) = (b.0 - a.0, b.1 - a.1);
        let length2 = vx * vx + vy * vy;
        let t = if length2 > 0.0 {
            (((centre.0 - a.0) * vx + (centre.1 - a.1) * vy) / length2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        best = best.min(distance((a.0 + t * vx, a.1 + t * vy)));
    }
    best < radius
}

/// `best_source_with` that also leaves out every source within one spot
/// radius (`radius`) of any excluded centre: where the spot copied from
/// before, and the sources earlier "Find another source" presses turned
/// down. Same inputs give the same result (the candidates and their order
/// do not depend on what was tried first), and `None` when nothing else
/// fits, so the current source stays instead of moving somewhere worse.
pub(crate) fn best_source_excluding(
    image: &Rgb32FImage,
    target: (f64, f64),
    radius: f64,
    avoid: &[((f64, f64), f64)],
    uneven: f64,
    excluded: &[(f64, f64)],
) -> Option<(f64, f64)> {
    let (w, h) = (image.width() as f64, image.height() as f64);
    let margin = radius * 1.8;
    let clear = |p: (f64, f64)| {
        excluded
            .iter()
            .all(|c| (c.0 - p.0).hypot(c.1 - p.1) > radius)
            && avoid
                .iter()
                .all(|(c, r)| (c.0 - p.0).hypot(c.1 - p.1) >= radius * 1.1 + r)
    };
    let inside = |p: (f64, f64)| {
        p.0 - margin >= 0.0
            && p.1 - margin >= 0.0
            && p.0 + margin < w
            && p.1 + margin < h
            && clear(p)
    };
    // The target's surroundings, as statistics a good source interior
    // should share (a tussock or a branch inside the source would be copied).
    let surround = ring_statistics(image, target, radius, &[1.15, 1.4, 1.7]);
    let score = |p: (f64, f64), distance: f64| {
        let inside = ring_statistics(image, p, radius, &[0.0, 0.3, 0.55, 0.8]);
        // An object inside the source (a tussock, a twig) differs from the
        // source's own rim even when it shares the surroundings' colour.
        let core = ring_statistics(image, p, radius, &[0.0, 0.25, 0.5]);
        let rim = ring_statistics(image, p, radius, &[0.95, 1.1]);
        let content: f64 = (0..3)
            .map(|i| {
                let mean = inside.0[i] - surround.0[i];
                let spread = inside.1[i] - surround.1[i];
                let object = core.0[i] - rim.0[i];
                mean * mean + spread * spread + 4.0 * object * object
            })
            .sum::<f64>()
            / 3.0;
        let flatness = if uneven > 0.0 {
            uneven * uneven_inside(image, p, radius)
        } else {
            0.0
        };
        (surround_difference(image, target, p, radius) + content + flatness)
            * (1.0 + 0.04 * distance / radius)
    };
    let mut best: Option<((f64, f64), f64)> = None;
    for distance in [2.5, 3.2, 4.0, 5.0].map(|d| d * radius) {
        for k in 0..32 {
            let phi = std::f64::consts::TAU * k as f64 / 32.0;
            let p = (
                target.0 + distance * phi.cos(),
                target.1 + distance * phi.sin(),
            );
            if !inside(p) {
                continue;
            }
            let s = score(p, distance);
            if best.is_none_or(|(_, b)| s < b) {
                best = Some((p, s));
            }
        }
    }
    // Refine around the best candidate.
    let (mut point, mut value) = best?;
    let mut step = radius * 0.5;
    while step >= 1.0 {
        let mut improved = false;
        for (dx, dy) in [(step, 0.0), (-step, 0.0), (0.0, step), (0.0, -step)] {
            let p = (point.0 + dx, point.1 + dy);
            let distance = (p.0 - target.0).hypot(p.1 - target.1);
            if !inside(p) || distance < 2.2 * radius {
                continue;
            }
            let s = score(p, distance);
            if s < value {
                (point, value) = (p, s);
                improved = true;
            }
        }
        if !improved {
            step /= 2.0;
        }
    }
    Some(point)
}

/// The automatic source for a new spot at mask-frame (`x`, `y`) with
/// `radius`, in mask-frame coordinates: searched on the base image (with
/// the recipe's patches and spots) and carried back through the local
/// derivative of the geometry.
pub fn find_source(
    base: &DynamicImage,
    adjustments: &Value,
    x: f64,
    y: f64,
    radius: f64,
) -> Option<(f64, f64)> {
    let image = base.to_rgb32f();
    let frame = mask_frame(adjustments, image.width(), image.height());
    let centre = to_base(adjustments, frame, x, y);
    let ex = to_base(adjustments, frame, x + 1.0, y);
    let base_radius = radius * (ex.0 - centre.0).hypot(ex.1 - centre.1);
    let source = best_source(&image, centre, base_radius.max(1.0))?;
    to_mask_point(
        adjustments,
        frame,
        (x, y),
        (source.0 - centre.0, source.1 - centre.1),
    )
}

/// The mask-frame source centre `spot` copies from now (`sourceX`,
/// `sourceY`), when it is a heal or clone spot in `adjustments`.
pub fn spot_source(adjustments: &Value, spot_id: &str) -> Option<(f64, f64)> {
    adjustments
        .get("spots")
        .and_then(Value::as_array)?
        .iter()
        .find(|item| item.get("id").and_then(Value::as_str) == Some(spot_id))
        .and_then(|item| serde_json::from_value::<Spot>(item.clone()).ok())
        .map(|spot| (spot.source_x, spot.source_y))
}

/// "Find another source" (Lightroom's `/`): a fresh automatic source for the
/// existing spot `spot_id`, never the one it has nor any of `excluded`
/// (mask-frame centres this spot's earlier presses turned down), found on the
/// photo as the recipe's *other* spots leave it (`adjustments` without
/// `spot_id`). `None` when the spot is gone or no other source fits, so the
/// editor keeps the current one. Same inputs give the same answer.
pub fn find_another_source(
    base: &DynamicImage,
    adjustments: &Value,
    spot_id: &str,
    excluded: &[(f64, f64)],
) -> Option<(f64, f64)> {
    let item = adjustments
        .get("spots")
        .and_then(Value::as_array)?
        .iter()
        .find(|item| item.get("id").and_then(Value::as_str) == Some(spot_id))?;
    let without = spot_geometry(item, adjustments);
    let spot = serde_json::from_value::<Spot>(item.clone()).ok()?;
    if spot.radius <= 0.0 {
        return None;
    }
    let mut skip = excluded.to_vec();
    skip.push((spot.source_x, spot.source_y));
    if spot.points.len() >= 2 {
        find_stroke_source_excluding(base, &without, &spot.points, spot.radius, &skip)
    } else {
        find_source_excluding(base, &without, spot.x, spot.y, spot.radius, &skip)
    }
}

/// `adjustments` with only the spots that come before `spot_id` in the list
/// (patches stay): `apply_spots` heals one spot after the other, so the
/// photo a spot copies its source from holds the earlier spots' repairs and
/// neither its own nor later ones. What "Find another source" searches on.
pub fn spots_before(adjustments: &Value, spot_id: &str) -> Value {
    let mut before = adjustments.clone();
    if let Some(spots) = before.get_mut("spots").and_then(Value::as_array_mut) {
        let own = spots
            .iter()
            .position(|item| item.get("id").and_then(Value::as_str) == Some(spot_id));
        if let Some(own) = own {
            spots.truncate(own);
        }
    }
    before
}

/// Mask-frame `excluded` centres in base pixels.
fn excluded_in_base(
    adjustments: &Value,
    frame: (f64, f64),
    excluded: &[(f64, f64)],
) -> Vec<(f64, f64)> {
    excluded
        .iter()
        .map(|c| to_base(adjustments, frame, c.0, c.1))
        .collect()
}

/// `find_source` that never chooses a source within one spot radius of any
/// of `excluded` (mask-frame centres).
pub fn find_source_excluding(
    base: &DynamicImage,
    adjustments: &Value,
    x: f64,
    y: f64,
    radius: f64,
    excluded: &[(f64, f64)],
) -> Option<(f64, f64)> {
    let image = base.to_rgb32f();
    let frame = mask_frame(adjustments, image.width(), image.height());
    let centre = to_base(adjustments, frame, x, y);
    let ex = to_base(adjustments, frame, x + 1.0, y);
    let base_radius = radius * (ex.0 - centre.0).hypot(ex.1 - centre.1);
    let excluded = &excluded_in_base(adjustments, frame, excluded);
    let source = best_source_excluding(&image, centre, base_radius.max(1.0), &[], 0.0, excluded)?;
    to_mask_point(
        adjustments,
        frame,
        (x, y),
        (source.0 - centre.0, source.1 - centre.1),
    )
}

/// The mask-frame point that lies `offset` base pixels from mask-frame
/// `point`, through the inverse of the geometry's local derivative.
pub(crate) fn to_mask_point(
    adjustments: &Value,
    frame: (f64, f64),
    point: (f64, f64),
    offset: (f64, f64),
) -> Option<(f64, f64)> {
    let (x, y) = point;
    let centre = to_base(adjustments, frame, x, y);
    if let Some(exact) = crate::red_eye::to_mask(
        adjustments,
        frame,
        (centre.0 + offset.0, centre.1 + offset.1),
    ) {
        return Some(exact);
    }
    let ex = to_base(adjustments, frame, x + 1.0, y);
    let ey = to_base(adjustments, frame, x, y + 1.0);
    let (a, b) = (ex.0 - centre.0, ey.0 - centre.0);
    let (c, d) = (ex.1 - centre.1, ey.1 - centre.1);
    let det = a * d - b * c;
    if det.abs() < 1e-9 {
        return None;
    }
    let (ox, oy) = offset;
    Some((x + (d * ox - b * oy) / det, y + (-c * ox + a * oy) / det))
}

/// Sample points of a stroke's neighbourhood in base pixels, on a grid of
/// about `radius / 3` (coarser for long strokes), sorted by their distance
/// from the path in units of `radius`: (point, distance / radius).
fn stroke_samples(path: &[(f64, f64)], radius: f64, reach: f64) -> Vec<((f64, f64), f64)> {
    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for p in path {
        x0 = x0.min(p.0);
        y0 = y0.min(p.1);
        x1 = x1.max(p.0);
        y1 = y1.max(p.1);
    }
    let span = reach * radius;
    let area = (x1 - x0 + 2.0 * span) * (y1 - y0 + 2.0 * span);
    // At most about 4000 grid points.
    let step = (radius / 3.0).max((area / 4000.0).sqrt()).max(1.0);
    let mut samples = Vec::new();
    let mut y = y0 - span;
    while y <= y1 + span {
        let mut x = x0 - span;
        while x <= x1 + span {
            let d = distance_to_path((x, y), path) / radius;
            if d <= reach {
                samples.push(((x, y), d));
            }
            x += step;
        }
        y += step;
    }
    samples
}

/// Mean and standard deviation per channel (working space) at `points`
/// shifted by `offset`.
fn point_statistics(
    image: &Rgb32FImage,
    points: &[(f64, f64)],
    offset: (f64, f64),
) -> ([f64; 3], [f64; 3]) {
    let mut sum = [0.0f64; 3];
    let mut sq = [0.0f64; 3];
    for p in points {
        let v = sample(image, p.0 + offset.0, p.1 + offset.1);
        for i in 0..3 {
            let e = encode(v[i]) as f64;
            sum[i] += e;
            sq[i] += e * e;
        }
    }
    let n = points.len().max(1) as f64;
    let mean = sum.map(|v| v / n);
    let std = std::array::from_fn(|i| (sq[i] / n - mean[i] * mean[i]).max(0.0).sqrt());
    (mean, std)
}

/// The best source offset (base pixels) for a brush stroke: scored like a
/// circle's source (`best_source`) on the stroke's own surroundings and
/// interior, among offsets that keep the copy clear of the stroke and inside
/// the photo, and whose copied area lies more than one brush radius from any
/// `excluded` point: the sources earlier "Find another source" presses turned
/// down (see `best_source_excluding`).
fn best_stroke_offset_excluding(
    image: &Rgb32FImage,
    path: &[(f64, f64)],
    radius: f64,
    excluded: &[(f64, f64)],
) -> Option<(f64, f64)> {
    let (w, h) = (image.width() as f64, image.height() as f64);
    let samples = stroke_samples(path, radius, 1.7);
    let pick = |lo: f64, hi: f64| -> Vec<(f64, f64)> {
        samples
            .iter()
            .filter(|(_, d)| *d >= lo && *d <= hi)
            .map(|(p, _)| *p)
            .collect()
    };
    let (surround, interior) = (pick(1.1, 1.7), pick(0.0, 0.8));
    let (core, rim) = (pick(0.0, 0.5), pick(0.95, 1.1));
    if surround.is_empty() || interior.is_empty() {
        return None;
    }
    let reference = point_statistics(image, &surround, (0.0, 0.0));
    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for p in path {
        x0 = x0.min(p.0);
        y0 = y0.min(p.1);
        x1 = x1.max(p.0);
        y1 = y1.max(p.1);
    }
    let margin = radius * 1.8;
    let allowed = |o: (f64, f64)| {
        x0 + o.0 - margin >= 0.0
            && y0 + o.1 - margin >= 0.0
            && x1 + o.0 + margin < w
            && y1 + o.1 + margin < h
            // The copied area must not overlap the stroke itself.
            && interior
                .iter()
                .chain(&rim)
                .all(|p| distance_to_path((p.0 + o.0, p.1 + o.1), path) > 1.15 * radius)
            && excluded
                .iter()
                .all(|c| !path_reaches(path, (c.0 - o.0, c.1 - o.1), radius))
    };
    let score = |o: (f64, f64)| {
        let mut difference = 0.0;
        for p in &surround {
            let a = sample(image, p.0, p.1);
            let b = sample(image, p.0 + o.0, p.1 + o.1);
            for i in 0..3 {
                let d = (encode(a[i]) - encode(b[i])) as f64;
                difference += d * d;
            }
        }
        difference /= (3 * surround.len()) as f64;
        let inside = point_statistics(image, &interior, o);
        let core = point_statistics(image, &core, o);
        let rim = point_statistics(image, &rim, o);
        let content: f64 = (0..3)
            .map(|i| {
                let mean = inside.0[i] - reference.0[i];
                let spread = inside.1[i] - reference.1[i];
                let object = core.0[i] - rim.0[i];
                mean * mean + spread * spread + 4.0 * object * object
            })
            .sum::<f64>()
            / 3.0;
        (difference + content) * (1.0 + 0.04 * o.0.hypot(o.1) / radius)
    };
    // Offsets of a few brush widths, and of the stroke's extent for strokes
    // that leave no room beside them.
    let extent = (x1 - x0).hypot(y1 - y0);
    let mut distances: Vec<f64> = [2.5, 3.2, 4.0, 5.0].map(|d| d * radius).to_vec();
    distances.extend([1.0, 1.3].map(|d| d * extent + 2.5 * radius));
    let mut best: Option<((f64, f64), f64)> = None;
    for distance in distances {
        for k in 0..32 {
            let phi = std::f64::consts::TAU * k as f64 / 32.0;
            let o = (distance * phi.cos(), distance * phi.sin());
            if !allowed(o) {
                continue;
            }
            let s = score(o);
            if best.is_none_or(|(_, b)| s < b) {
                best = Some((o, s));
            }
        }
    }
    let (mut offset, mut value) = best?;
    let mut step = radius * 0.5;
    while step >= 1.0 {
        let mut improved = false;
        for (dx, dy) in [(step, 0.0), (-step, 0.0), (0.0, step), (0.0, -step)] {
            let o = (offset.0 + dx, offset.1 + dy);
            if !allowed(o) {
                continue;
            }
            let s = score(o);
            if s < value {
                (offset, value) = (o, s);
                improved = true;
            }
        }
        if !improved {
            step /= 2.0;
        }
    }
    Some(offset)
}

/// The automatic source for a new brush stroke along mask-frame `points`
/// with `radius`: where its first point copies from, in mask-frame
/// coordinates (see `find_source`).
pub fn find_stroke_source(
    base: &DynamicImage,
    adjustments: &Value,
    points: &[StrokePoint],
    radius: f64,
) -> Option<(f64, f64)> {
    find_stroke_source_excluding(base, adjustments, points, radius, &[])
}

/// `find_stroke_source` that never chooses a source whose copied area lies
/// within one brush radius of any of `excluded` (mask-frame centres).
pub fn find_stroke_source_excluding(
    base: &DynamicImage,
    adjustments: &Value,
    points: &[StrokePoint],
    radius: f64,
    excluded: &[(f64, f64)],
) -> Option<(f64, f64)> {
    let first = points.first()?;
    let image = base.to_rgb32f();
    let frame = mask_frame(adjustments, image.width(), image.height());
    let excluded = &excluded_in_base(adjustments, frame, excluded);
    let path: Vec<(f64, f64)> = points
        .iter()
        .map(|p| to_base(adjustments, frame, p.x, p.y))
        .collect();
    let ex = to_base(adjustments, frame, first.x + 1.0, first.y);
    let base_radius = radius * (ex.0 - path[0].0).hypot(ex.1 - path[0].1);
    let offset = best_stroke_offset_excluding(&image, &path, base_radius.max(1.0), excluded)?;
    to_mask_point(adjustments, frame, (first.x, first.y), offset)
}

/// Above this ratio the edges around a new heal spot (`edge_ratio`) are
/// strong enough that Remove's fill replaces it better than a heal: a heal
/// copies one offset of the photo, which carries the neighbouring object
/// across a corner or breaks an edge it crosses, while the fill continues
/// the edge (heal 0.067 vs fill 0.035 LPIPS at junctions; on flat sky
/// heal keeps grain and gradient better). Fitted on half of HS's photos
/// and checked on the other half (notes:
/// benchmark-results/rf2-fill-default-2026-11-02/REPORT.md).
pub const FILL_EDGE_RATIO: f64 = 3.0;

/// How strongly edges stand out in a spot's surroundings: the 98th
/// percentile of the gradient magnitude over its median, in the ring 1.1–1.6
/// radii from the circle or stroke (base pixels), on luminance in the
/// working space after a [1 2 1] smoothing. Noise, grain and smooth
/// gradients give about 2.4 whatever their strength; an edge entering the
/// spot raises the tail. Every ring pixel of a spot or short stroke counts;
/// a long stroke's ring is sampled on a grid of at most about
/// `RING_SAMPLES` points, so the cost stays bounded. `None` when fewer than
/// 16 ring pixels lie in the photo.
pub fn edge_ratio(image: &Rgb32FImage, path: &[(f64, f64)], radius: f64) -> Option<f64> {
    const RING_SAMPLES: f64 = 40_000.0;
    if path.is_empty() || radius <= 0.0 {
        return None;
    }
    let (w, h) = (image.width() as i64, image.height() as i64);
    let reach = 1.6 * radius;
    // The path with points closer than half a radius to the last one kept
    // left out (a pointer samples every few pixels; the chord differs from
    // the path by a fraction of a pixel there), so the segments' boxes
    // overlap little and the work follows the ring's area.
    let mut kept = vec![path[0]];
    for (i, &p) in path.iter().enumerate().skip(1) {
        let last = kept[kept.len() - 1];
        if (p.0 - last.0).hypot(p.1 - last.1) >= 0.5 * radius || i == path.len() - 1 {
            kept.push(p);
        }
    }
    // Segments (a circle is one of zero length), a long one split into
    // pieces of at most a radius so that each piece's box stays near the
    // ring, bucketed in cells of `reach`: every segment within `reach` of a
    // point is in its cell.
    let segments: Vec<((f64, f64), (f64, f64))> = if kept.len() >= 2 {
        kept.windows(2)
            .flat_map(|p| {
                let (a, b) = (p[0], p[1]);
                let pieces = ((b.0 - a.0).hypot(b.1 - a.1) / radius).ceil().max(1.0) as usize;
                let at = move |k: usize| {
                    let t = k as f64 / pieces as f64;
                    (a.0 + t * (b.0 - a.0), a.1 + t * (b.1 - a.1))
                };
                (0..pieces).map(move |k| (at(k), at(k + 1)))
            })
            .collect()
    } else {
        vec![(kept[0], kept[0])]
    };
    let length: f64 = segments
        .iter()
        .map(|(a, b)| (b.0 - a.0).hypot(b.1 - a.1))
        .sum();
    let ring_area = length * radius
        + std::f64::consts::PI * (1.6f64.powi(2) - 1.1f64.powi(2)) * radius * radius;
    let step = (ring_area / RING_SAMPLES).sqrt().max(1.0).floor() as i64;
    let cell_of = |v: f64| (v / reach).floor() as i64;
    let mut cells: std::collections::HashMap<(i64, i64), Vec<usize>> = Default::default();
    let bounds = |(a, b): ((f64, f64), (f64, f64))| {
        (
            a.0.min(b.0) - reach,
            a.1.min(b.1) - reach,
            a.0.max(b.0) + reach,
            a.1.max(b.1) + reach,
        )
    };
    for (i, segment) in segments.iter().enumerate() {
        let (x0, y0, x1, y1) = bounds(*segment);
        for cy in cell_of(y0)..=cell_of(y1) {
            for cx in cell_of(x0)..=cell_of(x1) {
                cells.entry((cx, cy)).or_default().push(i);
            }
        }
    }
    let distance = |p: (f64, f64)| {
        cells
            .get(&(cell_of(p.0), cell_of(p.1)))
            .into_iter()
            .flatten()
            .map(|&i| {
                let (a, b) = segments[i];
                let (vx, vy) = (b.0 - a.0, b.1 - a.1);
                let length2 = vx * vx + vy * vy;
                let t = if length2 > 0.0 {
                    (((p.0 - a.0) * vx + (p.1 - a.1) * vy) / length2).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                (p.0 - a.0 - t * vx).hypot(p.1 - a.1 - t * vy)
            })
            .fold(f64::INFINITY, f64::min)
    };
    // Luminance in the working space, the photo's edge repeated.
    let luma = |x: i64, y: i64| {
        let p = image
            .get_pixel(x.clamp(0, w - 1) as u32, y.clamp(0, h - 1) as u32)
            .0;
        encode(0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2])
    };
    // [1 2 1] / 4 along rows and columns.
    let smoothed = |x: i64, y: i64| {
        let mut sum = 0.0;
        for (dy, wy) in [(-1, 0.25), (0, 0.5), (1, 0.25)] {
            for (dx, wx) in [(-1, 0.25), (0, 0.5), (1, 0.25)] {
                sum += wx * wy * luma(x + dx, y + dy);
            }
        }
        sum
    };
    let mut seen = std::collections::HashSet::new();
    let mut ring = Vec::new();
    for segment in &segments {
        let (x0, y0, x1, y1) = bounds(*segment);
        // On the grid of `step` pixels, within the photo.
        let first =
            |v: f64, size: i64| (v.floor() as i64).clamp(0, size - 1).div_euclid(step) * step;
        let (gx0, gy0) = (first(x0, w), first(y0, h));
        let (gx1, gy1) = ((x1.ceil() as i64).min(w - 1), (y1.ceil() as i64).min(h - 1));
        let mut y = gy0;
        while y <= gy1 {
            let mut x = gx0;
            while x <= gx1 {
                if seen.insert((x, y)) {
                    let d = distance((x as f64, y as f64)) / radius;
                    if (1.1..=1.6).contains(&d) {
                        let gx = (smoothed(x + 1, y) - smoothed(x - 1, y)) / 2.0;
                        let gy = (smoothed(x, y + 1) - smoothed(x, y - 1)) / 2.0;
                        ring.push(gx.hypot(gy));
                    }
                }
                x += step;
            }
            y += step;
        }
    }
    if ring.len() < 16 {
        return None;
    }
    let mut quantile = |q: f64| {
        let k = ((ring.len() - 1) as f64 * q).round() as usize;
        *ring.select_nth_unstable_by(k, f32::total_cmp).1 as f64
    };
    let median = quantile(0.5);
    let tail = quantile(0.98);
    Some(if median > 0.0 {
        tail / median
    } else if tail > 0.0 {
        // A flat ring that an edge crosses.
        f64::INFINITY
    } else {
        1.0
    })
}

/// Whether a new heal spot at mask-frame (`x`, `y`) with `radius` (a
/// stroke along `points` when there are two or more) crosses edges
/// strong enough that Remove's fill should replace it (`FILL_EDGE_RATIO`).
pub fn crosses_edges(
    base: &DynamicImage,
    adjustments: &Value,
    x: f64,
    y: f64,
    radius: f64,
    points: &[StrokePoint],
) -> bool {
    // The base image is float already in the app: no copy of it.
    let converted;
    let image = match base {
        DynamicImage::ImageRgb32F(image) => image,
        other => {
            converted = other.to_rgb32f();
            &converted
        }
    };
    let frame = mask_frame(adjustments, image.width(), image.height());
    let path: Vec<(f64, f64)> = if points.len() >= 2 {
        points
            .iter()
            .map(|p| to_base(adjustments, frame, p.x, p.y))
            .collect()
    } else {
        vec![to_base(adjustments, frame, x, y)]
    };
    let ex = to_base(adjustments, frame, x + 1.0, y);
    let centre = to_base(adjustments, frame, x, y);
    let base_radius = radius * (ex.0 - centre.0).hypot(ex.1 - centre.1);
    edge_ratio(image, &path, base_radius.max(1.0)).is_some_and(|r| r > FILL_EDGE_RATIO)
}

/// Running box blur of a single-channel image (rows, then columns),
/// `radius` pixels each side; three passes approximate a Gaussian.
fn box_blur(values: &[f32], width: usize, height: usize, radius: usize) -> Vec<f32> {
    let blur_rows = |src: &[f32], w: usize, h: usize| -> Vec<f32> {
        let mut out = vec![0.0f32; w * h];
        out.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
            let line = &src[y * w..(y + 1) * w];
            let mut sum = 0.0f32;
            let at = |i: isize| line[i.clamp(0, w as isize - 1) as usize];
            for i in -(radius as isize)..=(radius as isize) {
                sum += at(i);
            }
            let n = (2 * radius + 1) as f32;
            for (x, value) in row.iter_mut().enumerate() {
                *value = sum / n;
                sum += at(x as isize + radius as isize + 1) - at(x as isize - radius as isize);
            }
        });
        out
    };
    let transpose = |src: &[f32], w: usize, h: usize| -> Vec<f32> {
        let mut out = vec![0.0f32; w * h];
        out.par_chunks_mut(h).enumerate().for_each(|(x, col)| {
            for (y, value) in col.iter_mut().enumerate() {
                *value = src[y * w + x];
            }
        });
        out
    };
    let mut v = values.to_vec();
    for _ in 0..3 {
        v = blur_rows(&v, width, height);
    }
    let mut t = transpose(&v, width, height);
    for _ in 0..3 {
        t = blur_rows(&t, height, width);
    }
    transpose(&t, height, width)
}

/// Band-pass of the photo's luminance for Visualize Spots (Lightroom): the
/// difference between a fine and a coarse blur of the square-root
/// luminance, where dust and small blemishes stand out from smooth areas,
/// reduced by a maximum filter to at most `max_edge` pixels on the long
/// side (so a few-pixel spot survives), with its median for scaling.
pub fn spot_band_pass(
    image: &DynamicImage,
    max_edge: u32,
) -> (image::ImageBuffer<image::Luma<f32>, Vec<f32>>, f32) {
    let rgb = image.to_rgb32f();
    let (w, h) = (rgb.width() as usize, rgb.height() as usize);
    let luma: Vec<f32> = rgb
        .pixels()
        .map(|p| {
            (0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2])
                .max(0.0)
                .sqrt()
        })
        .collect();
    // Scales relative to the photo, so a dust spot of a given share of the
    // frame looks alike on every sensor.
    let long = w.max(h) as f32;
    let fine = ((long / 6000.0).round() as usize).max(1);
    let coarse = ((long / 600.0).round() as usize).max(fine + 2);
    let a = box_blur(&luma, w, h, fine);
    let b = box_blur(&luma, w, h, coarse);
    let block = (w.max(h) as u32).div_ceil(max_edge.max(64)) as usize;
    let (ow, oh) = (w.div_ceil(block), h.div_ceil(block));
    let pooled: Vec<f32> = (0..oh)
        .into_par_iter()
        .flat_map_iter(|oy| {
            let (a, b) = (&a, &b);
            (0..ow).map(move |ox| {
                let mut m = 0.0f32;
                for y in oy * block..((oy + 1) * block).min(h) {
                    for x in ox * block..((ox + 1) * block).min(w) {
                        m = m.max((a[y * w + x] - b[y * w + x]).abs());
                    }
                }
                m
            })
        })
        .collect();
    let mut sorted = pooled.clone();
    sorted.sort_by(f32::total_cmp);
    let median = sorted[sorted.len() / 2].max(1e-6);
    (
        image::ImageBuffer::from_raw(ow as u32, oh as u32, pooled).expect("pooled size"),
        median,
    )
}

/// How much a spot must stand out at `sensitivity` (0–100, more shows
/// more), as a multiple of a reference level: Visualize Spots' threshold
/// over the band-pass median, and Find Dust's (`dust::min_contrast`), so the
/// one slider means the same in both.
pub fn sensitivity_factor(sensitivity: f64) -> f32 {
    6.0 - 4.5 * (sensitivity.clamp(0.0, 100.0) / 100.0) as f32
}

/// The Visualize Spots view at `sensitivity` (0–100, more shows more):
/// white where the band-pass exceeds a multiple of its median.
pub fn visualize(
    band: &image::ImageBuffer<image::Luma<f32>, Vec<f32>>,
    median: f32,
    sensitivity: f64,
) -> image::GrayImage {
    let threshold = median * sensitivity_factor(sensitivity);
    image::GrayImage::from_fn(band.width(), band.height(), |x, y| {
        let v = band.get_pixel(x, y)[0];
        let t = ((v - threshold) / threshold).clamp(0.0, 1.0);
        image::Luma([(t.sqrt() * 255.0) as u8])
    })
}

pub type BandCache = std::sync::Mutex<
    Option<(
        u64,
        std::sync::Arc<(image::ImageBuffer<image::Luma<f32>, Vec<f32>>, f32)>,
    )>,
>;

pub fn band_cache() -> &'static BandCache {
    static CACHE: std::sync::OnceLock<BandCache> = std::sync::OnceLock::new();
    CACHE.get_or_init(Default::default)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Grain-like noise, deterministic (a 64-bit LCG), about ±`amount`.
    fn grain(seed: u64, amount: f32) -> impl FnMut() -> f32 {
        let mut state = seed;
        move || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            ((state >> 40) as f32 / (1u64 << 24) as f32 - 0.5) * 2.0 * amount
        }
    }

    /// A flat grey with grain of `amount`, a dark disc of radius 8 at (100,
    /// 100) (dust), and, when `edge`, a dark area right of x = 104 (a wall
    /// that the spot reaches across).
    fn edge_test_photo(amount: f32, edge: bool, seed: u64) -> DynamicImage {
        let mut noise = grain(seed, amount);
        DynamicImage::ImageRgb32F(Rgb32FImage::from_fn(200, 200, |x, y| {
            let mut v = if edge && x > 104 { 0.05 } else { 0.3 };
            if (x as f32 - 100.0).hypot(y as f32 - 100.0) < 8.0 {
                v *= 0.3;
            }
            let v = (v + noise()).max(0.0);
            image::Rgb([v, v, v])
        }))
    }

    #[test]
    fn heal_spots_that_cross_strong_edges_are_filled_and_dust_on_flat_areas_is_healed() {
        let none = serde_json::json!({});
        for (amount, seed) in [(0.002, 1), (0.03, 2), (0.08, 3)] {
            // Dust on a flat, grainy area, at any grain strength: a heal.
            let flat = edge_test_photo(amount, false, seed);
            assert!(
                !crosses_edges(&flat, &none, 100.0, 100.0, 12.0, &[]),
                "{amount}"
            );
            // A circle whose surroundings an edge crosses: a fill.
            let wall = edge_test_photo(amount, true, seed);
            assert!(
                crosses_edges(&wall, &none, 100.0, 100.0, 12.0, &[]),
                "{amount}"
            );
            // A stroke along the flat area beside the wall stays a heal; one
            // drawn across the wall is filled.
            let along = [
                StrokePoint { x: 60.0, y: 40.0 },
                StrokePoint { x: 60.0, y: 160.0 },
            ];
            let across = [
                StrokePoint { x: 70.0, y: 60.0 },
                StrokePoint { x: 140.0, y: 60.0 },
            ];
            assert!(
                !crosses_edges(&wall, &none, 60.0, 40.0, 10.0, &along),
                "{amount}"
            );
            assert!(
                crosses_edges(&wall, &none, 70.0, 60.0, 10.0, &across),
                "{amount}"
            );
        }
        // A densely sampled stroke (a pointer every pixel) decides as its
        // two-point form does.
        let wall = edge_test_photo(0.03, true, 5);
        let dense = |from: (f64, f64), to: (f64, f64)| -> Vec<StrokePoint> {
            (0..=100)
                .map(|i| {
                    let t = i as f64 / 100.0;
                    StrokePoint {
                        x: from.0 + t * (to.0 - from.0),
                        y: from.1 + t * (to.1 - from.1),
                    }
                })
                .collect()
        };
        let along = dense((60.0, 40.0), (60.0, 160.0));
        let across = dense((70.0, 60.0), (140.0, 60.0));
        assert!(!crosses_edges(&wall, &none, 60.0, 40.0, 10.0, &along));
        assert!(crosses_edges(&wall, &none, 70.0, 60.0, 10.0, &across));
        // A smooth gradient without grain (a clear sky) is no edge.
        let sky = DynamicImage::ImageRgb32F(Rgb32FImage::from_fn(200, 200, |x, y| {
            let v = 0.1 + 0.4 * (x + y) as f32 / 400.0;
            image::Rgb([v * 0.8, v * 0.9, v])
        }));
        assert!(!crosses_edges(&sky, &none, 100.0, 100.0, 12.0, &[]));
    }

    #[test]
    fn the_edge_ratio_needs_enough_of_the_surroundings_in_the_photo() {
        let flat = edge_test_photo(0.02, false, 4).to_rgb32f();
        assert!(edge_ratio(&flat, &[(100.0, 100.0)], 12.0).is_some());
        // A spot of one pixel has too few ring pixels to judge: a heal.
        assert_eq!(edge_ratio(&flat, &[(100.0, 100.0)], 1.0), None);
        assert_eq!(edge_ratio(&flat, &[], 12.0), None);
    }

    /// A smooth gradient with a dark dust spot and fine grain.
    fn photo_with_dust() -> Rgb32FImage {
        Rgb32FImage::from_fn(200, 120, |x, y| {
            let grain = (((x * 7919 + y * 104_729) % 97) as f32 / 97.0 - 0.5) * 0.01;
            let base = 0.1 + 0.3 * x as f32 / 200.0 + 0.1 * y as f32 / 120.0 + grain;
            let d = ((x as f32 - 100.0).powi(2) + (y as f32 - 60.0).powi(2)).sqrt();
            let dust = if d < 6.0 { 0.4 } else { 1.0 };
            image::Rgb([base * dust, base * 0.9 * dust, base * 0.8 * dust])
        })
    }

    fn mean_abs_deviation_from_clean(image: &Rgb32FImage) -> f32 {
        let clean = |x: u32, y: u32| 0.1 + 0.3 * x as f32 / 200.0 + 0.1 * y as f32 / 120.0;
        let mut sum = 0.0;
        let mut n = 0;
        for y in 50..70 {
            for x in 90..110 {
                sum += (image.get_pixel(x, y)[0] - clean(x, y)).abs();
                n += 1;
            }
        }
        sum / n as f32
    }

    #[test]
    fn spots_heal_a_reduced_copy_at_their_place() {
        let full = DynamicImage::ImageRgb32F(photo_with_dust());
        let half = full.resize_exact(100, 60, image::imageops::FilterType::Triangle);
        let adjustments = serde_json::json!({"rotation": 0.0, "spots": [
            {"x": 100.0, "y": 60.0, "radius": 10.0, "sourceX": 60.0, "sourceY": 60.0,
             "points": []}
        ]});
        let dust = |image: &Rgb32FImage| {
            // The darkest pixel around the dust's place at half size.
            (45..55)
                .flat_map(|x| (25..35).map(move |y| (x, y)))
                .map(|(x, y)| image.get_pixel(x, y)[0])
                .fold(f32::MAX, f32::min)
        };
        assert!(dust(&half.to_rgb32f()) < 0.12);
        let scaled = scaled_spots_recipe(&adjustments, 0.5);
        assert_eq!(scaled["spots"][0]["radius"], 5.0);
        assert_eq!(scaled["rotation"], 0.0);
        let healed = apply_spots(&half, &scaled).unwrap().to_rgb32f();
        assert!(dust(&healed) > 0.15, "{}", dust(&healed));
    }

    #[test]
    fn visualize_spots_shows_faint_dust_and_ignores_smooth_gradients() {
        // A faint dust spot (4 % darker, radius 8) on a smooth gradient with
        // mild grain: the band-pass marks the spot, not the gradient.
        let image = Rgb32FImage::from_fn(1200, 800, |x, y| {
            let grain = (((x * 7919 + y * 104_729) % 97) as f32 / 97.0 - 0.5) * 0.004;
            let base = 0.2 + 0.2 * x as f32 / 1200.0 + grain;
            let d = ((x as f32 - 600.0).powi(2) + (y as f32 - 400.0).powi(2)).sqrt();
            let v = if d < 8.0 { base * 0.96 } else { base };
            image::Rgb([v, v, v])
        });
        let (band, median) = spot_band_pass(&DynamicImage::ImageRgb32F(image), 600);
        assert_eq!((band.width(), band.height()), (600, 400));
        let view = visualize(&band, median, 50.0);
        let at_spot = (295..305)
            .flat_map(|x| (195..205).map(move |y| (x, y)))
            .map(|(x, y)| view.get_pixel(x, y)[0])
            .max()
            .unwrap();
        let elsewhere = view
            .enumerate_pixels()
            .filter(|(x, y, _)| (*x as i32 - 300).abs() > 40 || (*y as i32 - 200).abs() > 40)
            .filter(|(_, _, p)| p[0] > 128)
            .count();
        assert!(at_spot > 200, "spot {at_spot}");
        assert!(
            elsewhere < 600 * 400 / 200,
            "{elsewhere} bright pixels elsewhere"
        );
    }

    #[test]
    fn heal_removes_a_dust_spot_and_matches_the_gradient() {
        let mut image = photo_with_dust();
        let before = mean_abs_deviation_from_clean(&image);
        // Source 40 px to the left: darker part of the gradient, which a
        // plain clone would carry along.
        apply_spot(
            &mut image,
            (100.0, 60.0),
            10.0,
            (-40.0, 0.0),
            true,
            0.3,
            1.0,
        );
        let healed = mean_abs_deviation_from_clean(&image);
        let mut cloned = photo_with_dust();
        apply_spot(
            &mut cloned,
            (100.0, 60.0),
            10.0,
            (-40.0, 0.0),
            false,
            0.3,
            1.0,
        );
        let clone_error = mean_abs_deviation_from_clean(&cloned);
        assert!(before > 0.05, "{before}");
        assert!(healed < 0.01, "healed {healed}");
        assert!(
            clone_error > 3.0 * healed,
            "clone {clone_error} heal {healed}"
        );
        // Outside the circle nothing changes.
        assert_eq!(image.get_pixel(10, 10), photo_with_dust().get_pixel(10, 10));
    }

    #[test]
    fn spots_are_read_from_the_recipe_and_applied_through_the_geometry() {
        let base = DynamicImage::ImageRgb32F(photo_with_dust());
        let adjustments = serde_json::json!({"spots": [
            {"x": 100.0, "y": 60.0, "radius": 10.0, "sourceX": 60.0, "sourceY": 60.0},
            {"x": 20.0, "y": 20.0, "radius": 5.0, "sourceX": 40.0, "sourceY": 20.0, "visible": false}
        ]});
        assert_eq!(spots(&adjustments).len(), 1);
        let healed = apply_spots(&base, &adjustments).unwrap().to_rgb32f();
        assert!(mean_abs_deviation_from_clean(&healed) < 0.01);
        assert!(apply_spots(&base, &serde_json::json!({})).is_none());
        // Turned a quarter: the mask frame is 120 × 200, the dust spot at
        // (60, 100) there.
        let turned = serde_json::json!({"orientationSteps": 1, "spots": [
            {"x": 60.0, "y": 100.0, "radius": 10.0, "sourceX": 60.0, "sourceY": 140.0}
        ]});
        let healed = apply_spots(&base, &turned).unwrap().to_rgb32f();
        assert!(mean_abs_deviation_from_clean(&healed) < 0.01);
    }

    /// Dust at (150, 60) of a 200 × 120 photo, off the rotation centre
    /// (100, 60), and how far the base image is from clean around it.
    fn offcentre_dust() -> DynamicImage {
        DynamicImage::ImageRgb32F(Rgb32FImage::from_fn(200, 120, |x, y| {
            let base = 0.1 + 0.3 * x as f32 / 200.0 + 0.1 * y as f32 / 120.0;
            let d = ((x as f32 - 150.0).powi(2) + (y as f32 - 60.0).powi(2)).sqrt();
            let k = if d < 6.0 { 0.4 } else { 1.0 };
            image::Rgb([base * k, base * 0.9 * k, base * 0.8 * k])
        }))
    }

    fn dust_left(healed: &Rgb32FImage) -> f32 {
        let clean = |x: u32, y: u32| 0.1 + 0.3 * x as f32 / 200.0 + 0.1 * y as f32 / 120.0;
        let mut sum = 0.0;
        for y in 50..70 {
            for x in 140..160 {
                sum += (healed.get_pixel(x, y)[0] - clean(x, y)).abs();
            }
        }
        sum / 400.0
    }

    #[test]
    fn recorded_spots_repair_identical_pixels_after_geometry_changes() {
        use serde_json::json;
        for (w, h) in [(200, 120), (120, 200)] {
            let image = DynamicImage::ImageRgb32F(Rgb32FImage::from_fn(w, h, |x, y| {
                image::Rgb([((x * y) % 137) as f32 / 137.; 3])
            }));
            for mode in ["heal", "clone"] {
                for points in [json!([]), json!([{"x":40,"y":60},{"x":65,"y":73}])] {
                    let start = json!({"lensCorrectionMode":"manual","spots":[{"x":40,"y":60,"sourceX":80,"sourceY":40,"radius":6,"points":points,"mode":mode,"dust":{"x":0.2,"y":0.5}}]});
                    let reference = apply_spots(&image, &start).unwrap().to_rgb32f();
                    assert_ne!(reference, image.to_rgb32f());
                    for mut edit in [
                        json!({"guidedPerspective":{"enabled":true,"upright":"auto","lines":[],"importedMatrix":[1.166578437,-0.001313514,-0.029109896,0.063860704,1.107176198,-0.059596128,0.063710896,0.045122592,1.0]}}),
                        json!({"guidedPerspective":{"enabled":true,"upright":"vertical","lines":[
                  {"id":"1","type":"vertical","p1":{"x":0.2,"y":0.1},"p2":{"x":0.1,"y":0.9}},
                  {"id":"2","type":"vertical","p1":{"x":0.8,"y":0.1},"p2":{"x":0.9,"y":0.9}}]}}),
                        json!({"transformVertical":40}),
                        json!({"transformVertical":40,"transformHorizontal":-20,"perspectiveFocalLength":200}),
                        json!({"lensDistortionEnabled":true,"lensDistortionAmount":100,"lensDistortionParams":{"model":0,"k1":-0.15,"k2":0,"k3":0}}),
                        json!({"rotation":12,"orientationSteps":1}),
                    ] {
                        edit["spots"] = start["spots"].clone();
                        crate::mask_generation::keep_drawn_masks_on_photo(
                            &start,
                            &mut edit,
                            Some((w as f64, h as f64)),
                        );
                        assert!(
                            apply_spots(&image, &edit).unwrap().to_rgb32f() == reference,
                            "{edit}"
                        );
                        assert_eq!(
                            crate::dust::sync_items(&start, w, h, 1),
                            crate::dust::sync_items(&edit, w, h, 1)
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn displayed_stroke_source_is_a_translation_only_in_the_photo() {
        use serde_json::json;
        let spot = json!({"frame":{"warp":{}},"x":120,"y":80,"sourceX":230,"sourceY":150,"radius":12,
            "points":[{"x":120,"y":80},{"x":350,"y":230}]});
        let now = json!({"transformVertical":40,"rotation":9});
        let shown = shown_spot(&spot, &now, 600, 400).unwrap();
        for (i, (x, y)) in [(120., 80.), (350., 230.)].into_iter().enumerate() {
            for (key, dx, dy) in [("points", 0., 0.), ("sourcePoints", 110., 70.)] {
                let p = &shown[key][i];
                let (a, b) = to_base(
                    &now,
                    (600., 400.),
                    p["x"].as_f64().unwrap(),
                    p["y"].as_f64().unwrap(),
                );
                assert!((a - x - dx).hypot(b - y - dy) < 0.01, "{shown}");
            }
        }
    }

    #[test]
    fn size_conversion_scales_recorded_points_only_once() {
        let mut recipe = serde_json::json!({"orientationSteps":1,"spots":dust_spot()});
        recipe["spots"][0]["frame"] = serde_json::json!({"width":200,"height":120,"warp":{}});
        crate::recipe_frame::scale_geometry(&mut recipe, (200, 120), (400, 240));
        let shown = shown_spot(&recipe["spots"][0], &recipe, 400, 240).unwrap();
        assert_eq!(shown["y"], 300.0);
        assert_eq!(shown["radius"], 20.0);
        let reduced = scaled_spots_recipe(&recipe, 0.5);
        assert_eq!(
            shown_spot(&reduced["spots"][0], &reduced, 200, 120).unwrap()["y"],
            150.0
        );
    }

    fn dust_spot() -> Value {
        serde_json::json!([
            {"x": 150.0, "y": 60.0, "radius": 10.0, "sourceX": 110.0, "sourceY": 60.0}
        ])
    }

    /// The dust left after `previous` became `next_geometry` and the photo's
    /// own spots were carried (`keep_drawn_masks_on_photo`, as pasted or
    /// synced settings and the editor do), and the same without carrying.
    fn dust_after(next_geometry: Value, size: Option<(f64, f64)>) -> (f32, f32) {
        let base = offcentre_dust();
        let previous = serde_json::json!({"spots": dust_spot()});
        let mut next = previous.clone();
        for (key, value) in next_geometry.as_object().unwrap() {
            next[key] = value.clone();
        }
        let uncarried = dust_left(&apply_spots(&base, &next).unwrap().to_rgb32f());
        crate::mask_generation::keep_drawn_masks_on_photo(&previous, &mut next, size);
        (
            uncarried,
            dust_left(&apply_spots(&base, &next).unwrap().to_rgb32f()),
        )
    }

    #[test]
    fn a_spot_stays_on_its_dust_when_the_photo_is_straightened() {
        // BETA3a probe: without carrying, the 20° straighten left the dust
        // (0.061) and healed clean content.
        let (uncarried, carried) =
            dust_after(serde_json::json!({"rotation": 20.0}), Some((200.0, 120.0)));
        assert!(
            uncarried > 0.03,
            "the probe no longer fails without it: {uncarried}"
        );
        assert!(carried < 0.01, "{carried}");
    }

    #[test]
    fn a_spot_stays_on_its_dust_when_the_photo_is_turned_or_flipped() {
        let size = Some((200.0, 120.0));
        for geometry in [
            serde_json::json!({"orientationSteps": 1}),
            serde_json::json!({"orientationSteps": 2}),
            serde_json::json!({"orientationSteps": 3}),
            serde_json::json!({"flipHorizontal": true}),
            serde_json::json!({"flipVertical": true}),
            serde_json::json!({"orientationSteps": 1, "flipHorizontal": true, "rotation": -7.5}),
        ] {
            let (uncarried, carried) = dust_after(geometry.clone(), size);
            // The dust sits on the horizontal middle line: a vertical flip
            // alone leaves it where it was.
            if geometry["flipVertical"] != true {
                assert!(uncarried > 0.03, "{geometry}: {uncarried}");
            }
            assert!(carried < 0.01, "{geometry}: {carried}");
        }
    }

    #[test]
    fn carrying_a_spot_is_undone_by_going_back_and_leaves_other_spots_alone() {
        let size = Some((200.0, 120.0));
        let start = serde_json::json!({"spots": dust_spot()});
        let mut turned = start.clone();
        turned["rotation"] = serde_json::json!(20.0);
        turned["flipHorizontal"] = serde_json::json!(true);
        assert!(crate::mask_generation::keep_drawn_masks_on_photo(
            &start,
            &mut turned,
            size
        ));
        let mut back = turned.clone();
        back["rotation"] = serde_json::json!(0.0);
        back["flipHorizontal"] = serde_json::json!(false);
        crate::mask_generation::keep_drawn_masks_on_photo(&turned, &mut back, size);
        let (a, b) = (&back["spots"][0], &start["spots"][0]);
        for key in ["x", "y", "sourceX", "sourceY"] {
            assert!(
                (a[key].as_f64().unwrap() - b[key].as_f64().unwrap()).abs() < 0.02,
                "{key}"
            );
        }
        // A spot the edit brings along was not on this photo before: it
        // stays; no geometry change or no size: nothing moves.
        let mut pasted = serde_json::json!({"rotation": 20.0, "spots": [
            {"x": 30.0, "y": 30.0, "radius": 5.0, "sourceX": 60.0, "sourceY": 30.0}
        ]});
        assert!(!crate::mask_generation::keep_drawn_masks_on_photo(
            &start,
            &mut pasted,
            size
        ));
        let mut same = start.clone();
        assert!(
            !crate::mask_generation::keep_drawn_masks_on_photo(&start, &mut same, size)
                && same == start
        );
        let mut sizeless = serde_json::json!({"rotation": 20.0, "spots": dust_spot()});
        assert!(crate::mask_generation::keep_drawn_masks_on_photo(
            &start,
            &mut sizeless,
            None
        ));
    }

    #[test]
    fn a_turn_on_a_stretched_photo_keeps_the_spots_width_in_the_photo() {
        // With Aspect the frame's x axis is stretched; after a quarter turn
        // the photo's other axis is on it, so the radius must change for
        // the heal to cover the same pixels.
        let size = Some((200.0, 120.0));
        let start = serde_json::json!({"transformAspect": 50.0, "spots": dust_spot()});
        let mut turned = start.clone();
        turned["orientationSteps"] = serde_json::json!(1);
        assert!(crate::mask_generation::keep_drawn_masks_on_photo(
            &start,
            &mut turned,
            size
        ));

        turned["spots"][0] = shown_spot(&turned["spots"][0], &turned, 200, 120).unwrap();
        let reach = |recipe: &Value| {
            let spot = &recipe["spots"][0];
            let (x, y, r) = (
                spot["x"].as_f64().unwrap(),
                spot["y"].as_f64().unwrap(),
                spot["radius"].as_f64().unwrap(),
            );
            let frame = mask_frame(recipe, 200, 120);
            let (cx, cy) = to_base(recipe, frame, x, y);
            let (ex, ey) = to_base(recipe, frame, x + r, y);
            (ex - cx).hypot(ey - cy)
        };
        let (was, now) = (reach(&start), reach(&turned));
        assert!((was - now).abs() < 0.01 * was, "{was} vs {now}");
        assert!(
            (turned["spots"][0]["radius"].as_f64().unwrap() - 10.0).abs() > 0.3,
            "the radius did not need to change: {turned}"
        );
    }

    /// The radius is fitted over its whole distance, not from the scale of
    /// one pixel: under strong perspective the scale changes along a large
    /// heal (G50SP2).
    #[test]
    fn a_large_heal_under_strong_perspective_keeps_its_width_in_the_photo() {
        let size = Some((2000.0, 1200.0));
        let spot = serde_json::json!([
            {"x": 1500.0, "y": 300.0, "radius": 120.0, "sourceX": 1300.0, "sourceY": 300.0}
        ]);
        let start = serde_json::json!({"transformVertical": -80.0, "spots": spot});
        let mut turned = start.clone();
        turned["orientationSteps"] = serde_json::json!(1);
        assert!(crate::mask_generation::keep_drawn_masks_on_photo(
            &start,
            &mut turned,
            size
        ));

        turned["spots"][0] = shown_spot(&turned["spots"][0], &turned, 2000, 1200).unwrap();
        let reach = |recipe: &Value| {
            let spot = &recipe["spots"][0];
            let (x, y, r) = (
                spot["x"].as_f64().unwrap(),
                spot["y"].as_f64().unwrap(),
                spot["radius"].as_f64().unwrap(),
            );
            let frame = mask_frame(recipe, 2000, 1200);
            let (cx, cy) = to_base(recipe, frame, x, y);
            let (ex, ey) = to_base(recipe, frame, x + r, y);
            (ex - cx).hypot(ey - cy)
        };
        let (was, now) = (reach(&start), reach(&turned));
        assert!((was - now).abs() < 0.002 * was, "{was} vs {now}");
    }

    #[test]
    fn a_stroke_follows_the_photo_through_a_turn() {
        let size = Some((200.0, 120.0));
        let stroke = serde_json::json!([{"x": 40.0, "y": 60.0, "radius": 4.0, "sourceX": 40.0, "sourceY": 90.0,
            "points": [{"x": 40.0, "y": 60.0}, {"x": 160.0, "y": 60.0}]}]);
        let start = serde_json::json!({"spots": stroke});
        let mut turned = start.clone();
        turned["orientationSteps"] = serde_json::json!(1);
        assert!(crate::mask_generation::keep_drawn_masks_on_photo(
            &start,
            &mut turned,
            size
        ));

        turned["spots"][0] = shown_spot(&turned["spots"][0], &turned, 200, 120).unwrap();
        // Turned a quarter the frame is 120 × 200: x 40 of the old frame is
        // y 40 there, and the old y 60 is x 120 − 60.
        let p = &turned["spots"][0]["points"];
        let near = |v: &Value, want: f64| (v.as_f64().unwrap() - want).abs() < 0.02;
        assert!(near(&p[0]["x"], 60.0) && near(&p[0]["y"], 40.0), "{p}");
        assert!(near(&p[1]["x"], 60.0) && near(&p[1]["y"], 160.0), "{p}");
    }

    /// A smooth gradient with grain and a dark scratch along y = 60 from
    /// x = 40 to 160, 3 px wide.
    fn photo_with_scratch() -> Rgb32FImage {
        Rgb32FImage::from_fn(200, 120, |x, y| {
            let grain = (((x * 7919 + y * 104_729) % 97) as f32 / 97.0 - 0.5) * 0.01;
            let base = 0.1 + 0.3 * x as f32 / 200.0 + 0.1 * y as f32 / 120.0 + grain;
            let scratch = (40..=160).contains(&x) && (59..=61).contains(&y);
            let k = if scratch { 0.4 } else { 1.0 };
            image::Rgb([base * k, base * 0.9 * k, base * 0.8 * k])
        })
    }

    #[test]
    fn the_membrane_solver_reproduces_harmonic_functions_on_a_disc() {
        // x and r² cos 2φ are harmonic: given on the rim, the solver must
        // return them inside.
        let (w, h, r) = (161usize, 161usize, 70.0f64);
        let (cx, cy) = (80.0, 80.0);
        let exact = |x: f64, y: f64| -> [f32; 3] {
            let (dx, dy) = (x - cx, y - cy);
            [
                (dx / r) as f32,
                ((dx * dx - dy * dy) / (r * r)) as f32,
                0.25,
            ]
        };
        let free: Vec<bool> = (0..w * h)
            .map(|i| ((i % w) as f64 - cx).hypot((i / w) as f64 - cy) < r)
            .collect();
        let mut u: Vec<[f32; 3]> = (0..w * h)
            .map(|i| {
                if free[i] {
                    [0.0; 3]
                } else {
                    exact((i % w) as f64, (i / w) as f64)
                }
            })
            .collect();
        solve_laplace(&mut u, &free, w, h);
        let worst = (0..w * h)
            .filter(|&i| free[i])
            .map(|i| {
                let e = exact((i % w) as f64, (i / w) as f64);
                (0..3)
                    .map(|c| (u[i][c] - e[c]).abs())
                    .fold(0.0f32, f32::max)
            })
            .fold(0.0f32, f32::max);
        assert!(worst < 0.01, "worst error {worst}");
    }

    #[test]
    fn a_heal_stroke_removes_a_scratch_and_matches_the_gradient() {
        let path = [(40.0, 60.0), (100.0, 60.0), (160.0, 60.0)];
        let error = |image: &Rgb32FImage| {
            let clean = |x: u32, y: u32| 0.1 + 0.3 * x as f32 / 200.0 + 0.1 * y as f32 / 120.0;
            let mut sum = 0.0;
            let mut n = 0;
            for y in 56..65 {
                for x in 40..161 {
                    sum += (image.get_pixel(x, y)[0] - clean(x, y)).abs();
                    n += 1;
                }
            }
            sum / n as f32
        };
        let before = error(&photo_with_scratch());
        // Source 30 px lower: a brighter part of the gradient.
        let mut healed = photo_with_scratch();
        apply_stroke(&mut healed, &path, 6.0, (0.0, 30.0), true, 0.0, 1.0);
        let mut cloned = photo_with_scratch();
        apply_stroke(&mut cloned, &path, 6.0, (0.0, 30.0), false, 0.0, 1.0);
        let (healed_error, clone_error) = (error(&healed), error(&cloned));
        assert!(before > 0.02, "{before}");
        assert!(healed_error < 0.006, "healed {healed_error}");
        assert!(
            clone_error > 2.0 * healed_error,
            "clone {clone_error} heal {healed_error}"
        );
        // Pixels beyond the brush are untouched.
        assert_eq!(
            healed.get_pixel(100, 70),
            photo_with_scratch().get_pixel(100, 70)
        );
        assert_eq!(
            healed.get_pixel(30, 60),
            photo_with_scratch().get_pixel(30, 60)
        );
    }

    #[test]
    fn a_dot_shaped_stroke_heals_like_the_circle() {
        // A stroke of two coincident points is a disc: the membrane must
        // agree with the disc's Poisson integral.
        let mut circle = photo_with_dust();
        apply_spot(
            &mut circle,
            (100.0, 60.0),
            12.0,
            (-40.0, 0.0),
            true,
            0.0,
            1.0,
        );
        let mut stroke = photo_with_dust();
        apply_stroke(
            &mut stroke,
            &[(100.0, 60.0), (100.0, 60.0)],
            12.0,
            (-40.0, 0.0),
            true,
            0.0,
            1.0,
        );
        let mut worst = 0.0f32;
        for y in 48..73 {
            for x in 88..113 {
                // On the rim itself (distance exactly 12) the disc's
                // Poisson weights vanish and the circle copies unhealed.
                if (x as f64 - 100.0).hypot(y as f64 - 60.0) > 11.5 {
                    continue;
                }
                for c in 0..3 {
                    worst =
                        worst.max((circle.get_pixel(x, y)[c] - stroke.get_pixel(x, y)[c]).abs());
                }
            }
        }
        // The rim difference is smoothed differently (along the circle vs a
        // square neighbourhood): within grain amplitude.
        assert!(worst < 0.01, "worst {worst}");
    }

    #[test]
    fn strokes_are_read_from_the_recipe_and_applied_through_the_geometry() {
        let base = DynamicImage::ImageRgb32F(photo_with_scratch());
        let adjustments = serde_json::json!({"spots": [{
            "x": 40.0, "y": 60.0, "radius": 6.0, "sourceX": 40.0, "sourceY": 90.0,
            "points": [{"x": 40.0, "y": 60.0}, {"x": 160.0, "y": 60.0}]
        }]});
        let healed = apply_spots(&base, &adjustments).unwrap().to_rgb32f();
        let mut direct = photo_with_scratch();
        apply_stroke(
            &mut direct,
            &[(40.0, 60.0), (160.0, 60.0)],
            6.0,
            (0.0, 30.0),
            true,
            0.0,
            1.0,
        );
        assert_eq!(healed, direct);
        // Turned a quarter: the mask frame is 120 × 200 and the scratch runs
        // along x = 60 there.
        let turned = serde_json::json!({"orientationSteps": 1, "spots": [{
            "x": 60.0, "y": 40.0, "radius": 6.0, "sourceX": 30.0, "sourceY": 40.0,
            "points": [{"x": 60.0, "y": 40.0}, {"x": 60.0, "y": 160.0}]
        }]});
        let turned = apply_spots(&base, &turned).unwrap().to_rgb32f();
        let dark = (40..=160)
            .filter(|&x| turned.get_pixel(x, 60)[0] < 0.08)
            .count();
        assert_eq!(dark, 0, "scratch pixels left");
    }

    #[test]
    fn the_automatic_stroke_source_stays_clear_of_the_stroke() {
        // Bright top, dark bottom; a stroke in the bright half along its
        // length should copy from the bright half and not from itself.
        let image = Rgb32FImage::from_fn(400, 240, |_, y| {
            let v = if y < 120 { 0.6 } else { 0.05 };
            image::Rgb([v, v, v])
        });
        let base = DynamicImage::ImageRgb32F(image);
        let points = [
            StrokePoint { x: 100.0, y: 80.0 },
            StrokePoint { x: 300.0, y: 80.0 },
        ];
        let (sx, sy) = find_stroke_source(&base, &serde_json::json!({}), &points, 8.0).unwrap();
        let (ox, oy) = (sx - 100.0, sy - 80.0);
        // The copied stroke lies wholly in the bright half, clear of itself.
        assert!(
            sy + 1.7 * 8.0 < 120.0,
            "source {sx} {sy} reaches the dark half"
        );
        let path = [(100.0, 80.0), (300.0, 80.0)];
        for p in path {
            assert!(
                distance_to_path((p.0 + ox, p.1 + oy), &path) > 1.15 * 8.0,
                "{ox} {oy}"
            );
        }
    }

    #[test]
    fn automatic_source_avoids_the_spot_and_matches_the_surroundings() {
        // Left half bright, right half dark; a spot near the boundary on the
        // bright side should take its source from the bright side.
        let image = Rgb32FImage::from_fn(300, 200, |x, _| {
            let v = if x < 150 { 0.6 } else { 0.05 };
            image::Rgb([v, v, v])
        });
        let base = DynamicImage::ImageRgb32F(image);
        let (sx, sy) = find_source(&base, &serde_json::json!({}), 100.0, 100.0, 12.0).unwrap();
        let distance = (sx - 100.0).hypot(sy - 100.0);
        assert!(distance >= 2.2 * 12.0, "{sx} {sy}");
        assert!(sx + 1.7 * 12.0 < 150.0, "source {sx} reaches the dark side");
    }

    /// A sky-like photo: a smooth gradient with fine grain, so many
    /// sources match about equally and the choice is up to the search.
    fn grainy_sky() -> DynamicImage {
        let mut state = 0x2545_f491_4f6c_dd1du64;
        let mut noise = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 40) as f32 / 16_777_216.0 - 0.5
        };
        DynamicImage::ImageRgb32F(Rgb32FImage::from_fn(600, 480, |x, y| {
            let v = 0.55 + 0.0004 * x as f32 + 0.0002 * y as f32 + 0.02 * noise();
            image::Rgb([v, v * 0.98, v * 0.95])
        }))
    }

    fn spot_recipe(id: &str, x: f64, y: f64, source: (f64, f64)) -> Value {
        serde_json::json!({
            "spots": [{
                "id": id,
                "mode": "heal",
                "x": x,
                "y": y,
                "radius": 10.0,
                "sourceX": source.0,
                "sourceY": source.1,
                "feather": 0.0,
                "opacity": 100.0,
                "visible": true
            }]
        })
    }

    #[test]
    fn another_source_skips_the_current_one_and_the_rejected_ones() {
        let base = grainy_sky();
        let (x, y) = (200.0, 200.0);
        let current = find_source(&base, &serde_json::json!({}), x, y, 10.0).unwrap();
        let recipe = spot_recipe("s", x, y, current);
        assert_eq!(spot_source(&recipe, "s"), Some(current));

        // Press 1: never the source the spot has now.
        let first = find_another_source(&base, &recipe, "s", &[]).unwrap();
        let offset = (first.0 - x).hypot(first.1 - y);
        assert!(
            (first.0 - current.0).hypot(first.1 - current.1) > 10.0,
            "{first:?} vs {current:?}"
        );
        // Still a real source: whole spot and surroundings inside, away
        // from the spot.
        assert!(
            first.0 > 18.0 && first.1 > 18.0 && first.0 < 582.0 && first.1 < 462.0,
            "{first:?}"
        );
        assert!(offset >= 2.2 * 10.0, "{offset}");

        // Press 2 turns down press 1's source: a third one, clear of both.
        let second = find_another_source(&base, &recipe, "s", &[first]).unwrap();
        for taken in [current, first] {
            assert!(
                (second.0 - taken.0).hypot(second.1 - taken.1) > 10.0,
                "{second:?} reuses {taken:?}"
            );
        }
        // Same inputs, same answer: a re-press after Undo lands where the
        // first press did.
        assert_eq!(find_another_source(&base, &recipe, "s", &[]), Some(first));
        assert_eq!(
            find_another_source(&base, &recipe, "s", &[first]),
            Some(second)
        );

        // Every other match turned down: no answer, so the spot keeps its
        // source instead of moving somewhere worse.
        let mut all = vec![current, first];
        for _ in 0..200 {
            match find_another_source(&base, &recipe, "s", &all) {
                Some(next) => all.push(next),
                None => break,
            }
        }
        assert!(all.len() > 3, "only {} sources found", all.len());
        assert_eq!(find_another_source(&base, &recipe, "s", &all), None);
        assert!(find_another_source(&base, &serde_json::json!({}), "s", &[]).is_none());
    }

    #[test]
    fn another_source_skips_every_source_within_one_spot_radius() {
        let base = grainy_sky();
        let (x, y) = (200.0, 200.0);
        let current = find_source(&base, &serde_json::json!({}), x, y, 10.0).unwrap();
        let recipe = spot_recipe("s", x, y, current);
        // A rejected centre one radius away still rules its whole circle out.
        let near = (current.0 + 10.0, current.1);
        let next = find_another_source(&base, &recipe, "s", &[near]).unwrap();
        assert!(
            (next.0 - near.0).hypot(next.1 - near.1) > 10.0,
            "{next:?} is within a radius of {near:?}"
        );
    }

    #[test]
    fn another_source_never_copies_the_spot_itself() {
        // The spot sits on a dark scratch; its source must not copy the
        // scratch (a source at the spot's own healed pixels would).
        let image = Rgb32FImage::from_fn(400, 300, |x, y| {
            let dark = (180..=220).contains(&x) && (80..=120).contains(&y);
            let v = if dark { 0.05 } else { 0.6 };
            image::Rgb([v, v, v])
        });
        let base = DynamicImage::ImageRgb32F(image);
        let recipe = spot_recipe("s", 200.0, 100.0, (300.0, 100.0));
        let next = find_another_source(&base, &recipe, "s", &[]).unwrap();
        assert!((next.0 - 300.0).hypot(next.1 - 100.0) > 10.0, "{next:?}");
        assert!(
            !((180.0..=220.0).contains(&next.0) && (80.0..=120.0).contains(&next.1)),
            "{next:?} copies the scratch"
        );
    }

    #[test]
    fn another_source_for_a_stroke_skips_the_current_offset() {
        let base = grainy_sky();
        let points = [
            StrokePoint { x: 150.0, y: 120.0 },
            StrokePoint { x: 330.0, y: 120.0 },
        ];
        let current = find_stroke_source(&base, &serde_json::json!({}), &points, 8.0).unwrap();
        let mut recipe = spot_recipe("s", 150.0, 120.0, current);
        recipe["spots"][0]["points"] = serde_json::json!([
            {"x": points[0].x, "y": points[0].y},
            {"x": points[1].x, "y": points[1].y}
        ]);
        let next = find_another_source(&base, &recipe, "s", &[]).unwrap();
        // Where the stroke copies from now, as a path of its own: the new
        // source must not lie within one brush radius of it.
        let offset_of = |at: (f64, f64)| -> (f64, f64) { (at.0 - 150.0, at.1 - 120.0) };
        let copied = offset_of(current);
        let copied_path: Vec<(f64, f64)> = points
            .iter()
            .map(|p| (p.x + copied.0, p.y + copied.1))
            .collect();
        let next_path: Vec<(f64, f64)> = {
            let o = offset_of(next);
            points.iter().map(|p| (p.x + o.0, p.y + o.1)).collect()
        };
        assert!(
            !copied_path
                .iter()
                .any(|p| path_reaches(&next_path, *p, 8.0)),
            "{next:?} copies where the stroke copies from now ({current:?})"
        );
        // A source this press turned down is not offered again.
        let third = find_another_source(&base, &recipe, "s", &[next]).unwrap();
        let third_offset = offset_of(third);
        assert!(
            third_offset.0.hypot(third_offset.1 - copied.1) > 8.0
                && (third_offset.0 - offset_of(next).0).hypot(third_offset.1 - offset_of(next).1)
                    > 8.0,
            "{third:?} reuses a turned-down source"
        );
    }

    #[test]
    fn an_excluded_source_is_never_chosen_for_a_new_spot() {
        let base = grainy_sky();
        let (x, y) = (300.0, 240.0);
        let plain = find_source(&base, &serde_json::json!({}), x, y, 10.0).unwrap();
        let elsewhere =
            find_source_excluding(&base, &serde_json::json!({}), x, y, 10.0, &[plain]).unwrap();
        assert!((elsewhere.0 - plain.0).hypot(elsewhere.1 - plain.1) > 10.0);
    }
}
