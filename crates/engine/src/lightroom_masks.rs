//! Lightroom's mask geometry (linear and radial gradients, brush strokes,
//! colour range samples) as imported, kept as Lightroom stores it
//! (`lrNormalized`: normalised in the unrotated raw) until it is placed in
//! a photo's pixels, and rendered from that form wherever the photo's full
//! decoded size is known.
//!
//! As for spots (`lightroom_retouch`), an import knows the photo's EXIF
//! orientation but not its decoded size. The catalog import records the
//! orientation in each pending component (`orientation` inside
//! `lrNormalized`, [`set_orientation`]); a render that knows the full
//! decode's size (`PhotoGeometry::with_decoded_size`) then places such a
//! layer with [`placed_parameters`] before drawing it, so a photo exported
//! (app, batch, CLI) before it is ever opened renders its masks as the
//! editor does once it places them (`place`): both run the same placement
//! on the same size. The recorded orientation is also what gates this:
//! components imported before it was recorded render as they always did
//! (left out) until the editor places them, or until the catalog is
//! imported again. Select Subject and Select Sky need a model and keep
//! waiting for the open photo.

use nalgebra::{Matrix3, Vector2};
use rawtonic_recipe::geometry;
use rawtonic_recipe::masks;
use serde_json::{Value, json};

use crate::lightroom_retouch::{ORIENTATION, PENDING, orient_direction, orient_point};
use crate::masks::MaskDefinition;

/// Lightroom's brush flow as the coverage of one dab: Camera Raw renders a
/// single hard dab at Flow 0.5 with 0.105 and at 0.9 with 0.53, which
/// `f / (8.12 − 7.12 f)` matches within 0.004 over 0.05–1.
fn dab_coverage(flow: f64) -> f64 {
    let f = flow.clamp(0.0, 1.0);
    f / (8.12 - 7.12 * f)
}

/// The orientation recorded in a pending component's `parameters`.
fn orientation_of(parameters: &Value) -> Option<u16> {
    parameters[PENDING][ORIENTATION]
        .as_u64()
        .and_then(|o| u16::try_from(o).ok())
        .filter(|o| (1..=8).contains(o))
}

/// The `parameters` of the recipe's mask components still in Lightroom's
/// form.
fn pending_parameters_mut(adjustments: &mut Value) -> impl Iterator<Item = &mut Value> {
    adjustments
        .get_mut(masks::MASKS.name())
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
        .filter_map(|m| {
            m.get_mut(masks::SUB_MASKS.name())
                .and_then(Value::as_array_mut)
        })
        .flatten()
        .filter_map(|sub| sub.get_mut(masks::PARAMETERS.name()))
        .filter(|p| p.get(PENDING).is_some_and(Value::is_object))
}

/// Whether a pending mask component of the recipe lacks its photo's
/// orientation.
pub fn needs_orientation(adjustments: &Value) -> bool {
    adjustments
        .get(masks::MASKS.name())
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|m| m.get(masks::SUB_MASKS.name()).and_then(Value::as_array))
        .flatten()
        .map(|sub| &sub[masks::PARAMETERS.name()])
        .any(|p| p.get(PENDING).is_some_and(Value::is_object) && orientation_of(p).is_none())
}

/// Records `orientation` (the photo's, `image_loader::source_orientation`)
/// in the pending mask components that lack one: done by the catalog
/// import, which makes renders place them (see the module comment).
pub fn set_orientation(adjustments: &mut Value, orientation: u16) {
    for parameters in pending_parameters_mut(adjustments) {
        if orientation_of(parameters).is_none() {
            parameters[PENDING][ORIENTATION] = json!(orientation);
        }
    }
}

/// A placed gradient keeps the falloff version its import recorded in the
/// pending geometry (none before 2026-11-15: the straight ramp, as such a
/// component rendered when it was imported).
trait WithGradientVersion {
    fn with_gradient_version(self, g: &Value) -> Self;
}

impl WithGradientVersion for Value {
    fn with_gradient_version(mut self, g: &Value) -> Self {
        let key = crate::recipe_versions::gradient::KEY;
        if let Some(version) = g.get(key) {
            self[key] = version.clone();
        }
        self
    }
}

/// Lightroom's geometry `g` of a component of kind `kind` placed in a photo
/// of `width` × `height` coordinate pixels (as decoded, EXIF orientation
/// applied) whose orientation is `orientation`: Rawtonic's parameters for
/// it, on the photo's own frame. Lightroom keeps its geometry in the
/// unrotated raw (Camera Raw puts a dab at raw (0.3, 0.5) of an
/// orientation-8 photo at (0.5, 0.7)). None when it has no shape there.
pub fn placed_parameters(
    kind: &str,
    g: &Value,
    width: f64,
    height: f64,
    orientation: u16,
) -> Option<Value> {
    if !(width > 0.0 && height > 0.0) {
        return None;
    }
    let round = |v: f64| (v * 100.0).round() / 100.0;
    let pixel = |x: f64, y: f64| {
        let (u, v) = orient_point(orientation, x, y);
        (u * width, v * height)
    };
    let n = |k: &str| g[k].as_f64().unwrap_or(0.0);
    // Lightroom's geometry belongs to the photo, not to how it is shown: the
    // placed shapes record the photo's own frame (`mask_generation`'s
    // `ShapeFrame`), so they are drawn on the same spot of the photo however
    // it is turned, flipped or straightened.
    let frame = json!({
        masks::WIDTH.name(): width,
        masks::HEIGHT.name(): height,
        geometry::ROTATION.name(): 0.0,
        geometry::FLIP_HORIZONTAL.name(): false,
        geometry::FLIP_VERTICAL.name(): false,
        geometry::ORIENTATION_STEPS.name(): 0,
    });
    Some(match kind {
        "linear" => {
            let (zx, zy) = pixel(n("zeroX"), n("zeroY"));
            let (fx, fy) = pixel(n("fullX"), n("fullY"));
            let (dx, dy) = (fx - zx, fy - zy);
            let length = dx.hypot(dy);
            if length <= 1.0 {
                return None;
            }
            let (mx, my) = ((zx + fx) / 2.0, (zy + fy) / 2.0);
            let (lx, ly) = (-dy / 2.0, dx / 2.0);
            json!({
                masks::START_X.name(): round(mx - lx),
                masks::START_Y.name(): round(my - ly),
                masks::END_X.name(): round(mx + lx),
                masks::END_Y.name(): round(my + ly),
                masks::RANGE.name(): round(length / 2.0),
                masks::FRAME.name(): frame,
            })
            .with_gradient_version(g)
        }
        "radial" => {
            // Top/Left and Bottom/Right are opposite corners of the
            // ellipse's rectangle turned by Angle (clockwise): the
            // semi-axes are the diagonal's projections on its axes
            // (Camera Raw at 15°/30°/45° matches this in pixels).
            let (x1, y1) = pixel(n("left"), n("top"));
            let (x2, y2) = pixel(n("right"), n("bottom"));
            let angle = g["angle"].as_f64().unwrap_or(0.0).to_radians();
            let (ux, uy) = orient_direction(orientation, angle.cos(), angle.sin());
            let (dx, dy) = (x2 - x1, y2 - y1);
            json!({
                masks::CENTER_X.name(): round((x1 + x2) / 2.0),
                masks::CENTER_Y.name(): round((y1 + y2) / 2.0),
                masks::RADIUS_X.name(): round((dx * ux + dy * uy).abs() / 2.0),
                masks::RADIUS_Y.name(): round((-dx * uy + dy * ux).abs() / 2.0),
                "rotation": round(uy.atan2(ux).to_degrees()),
                masks::FEATHER.name():
                    (g[masks::FEATHER.name()].as_f64().unwrap_or(50.0) / 100.0).clamp(0.0, 1.0),
                masks::FRAME.name(): frame,
            })
            .with_gradient_version(g)
        }
        "brush" => {
            // The radius is a share of the long side (Camera Raw: 0.05 →
            // 60 px on a 1200 px long side, in either orientation).
            let long = width.max(height);
            let lines: Vec<Value> = g["strokes"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default()
                .iter()
                .filter_map(|stroke| {
                    let points: Vec<Value> = stroke["dabs"]
                        .as_array()?
                        .iter()
                        .filter_map(|d| {
                            let (x, y) = pixel(d[0].as_f64()?, d[1].as_f64()?);
                            let mut point =
                                json!({masks::X.name(): round(x), masks::Y.name(): round(y)});
                            if let Some(share) = d[2].as_f64() {
                                point["p"] = json!(share);
                            }
                            Some(point)
                        })
                        .collect();
                    let sized = points.iter().any(|point| point.get("p").is_some());
                    let radius = stroke["radius"].as_f64()? * long;
                    (!points.is_empty() && radius > 0.0).then(|| {
                        let mut line = json!({
                            masks::TOOL.name(): if stroke["eraser"].as_bool() == Some(true) {
                                "eraser"
                            } else {
                                "brush"
                            },
                            masks::BRUSH_SIZE.name(): round(2.0 * radius),
                            masks::POINTS.name(): points,
                            masks::FEATHER.name(): 0.5,
                            masks::FLOW.name(): round(
                                dab_coverage(stroke[masks::FLOW.name()].as_f64().unwrap_or(1.0))
                                    * 100.0,
                            ),
                            masks::LR_CENTER_WEIGHT.name():
                                stroke["centerWeight"].as_f64().unwrap_or(0.0).clamp(0.0, 1.0),
                            masks::AUTO_MASK.name():
                                stroke[masks::AUTO_MASK.name()].as_bool().unwrap_or(false),
                            masks::FRAME.name(): frame,
                        });
                        // Dabs an Upright changed in size (`apply_perspective`).
                        if sized {
                            line[masks::PRESSURE_SIZE.name()] = json!(true);
                        }
                        // A stroke painted below value 1 (Lightroom's `MaskValue`).
                        if let Some(opacity) = stroke[masks::OPACITY.name()].as_f64() {
                            line[masks::OPACITY.name()] = json!(round(opacity));
                        }
                        line
                    })
                })
                .collect();
            json!({masks::LINES.name(): lines})
        }
        "color" => {
            let mut samples: Vec<Value> = g[masks::POINTS.name()]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default()
                .iter()
                .filter_map(|p| {
                    let (x, y) = pixel(p[0].as_f64()?, p[1].as_f64()?);
                    Some(json!({masks::X.name(): round(x), masks::Y.name(): round(y)}))
                })
                .collect();
            for corners in g["areas"].as_array().map(Vec::as_slice).unwrap_or_default() {
                let placed: Vec<(f64, f64)> = (0..4)
                    .filter_map(|i| {
                        Some(pixel(
                            corners[2 * i].as_f64()?,
                            corners[2 * i + 1].as_f64()?,
                        ))
                    })
                    .collect();
                if placed.len() == 4 {
                    let (x0, x1) = placed
                        .iter()
                        .fold((f64::MAX, f64::MIN), |(a, b), p| (a.min(p.0), b.max(p.0)));
                    let (y0, y1) = placed
                        .iter()
                        .fold((f64::MAX, f64::MIN), |(a, b), p| (a.min(p.1), b.max(p.1)));
                    samples.push(
                        json!({masks::X.name(): round(x0), masks::Y.name(): round(y0),
                        masks::WIDTH.name(): round(x1 - x0), masks::HEIGHT.name(): round(y1 - y0)}),
                    );
                }
            }
            samples.truncate(5);
            let first = samples.first().cloned()?;
            let center = |s: &Value, k: &str, size: &str| {
                s[k].as_f64().unwrap_or(0.0) + s[size].as_f64().unwrap_or(0.0) / 2.0
            };
            json!({
                masks::TARGET_X.name():
                    round(center(&first, masks::X.name(), masks::WIDTH.name())),
                masks::TARGET_Y.name():
                    round(center(&first, masks::Y.name(), masks::HEIGHT.name())),
                masks::SAMPLES.name(): samples,
                masks::REFINE.name(): g[masks::REFINE.name()].as_f64().unwrap_or(50.0),
                masks::FEATHER.name(): 0.0,
            })
        }
        _ => return None,
    })
}

/// Places the recipe's pending mask components in a photo of `width` ×
/// `height` coordinate pixels (`orientation` for components that record
/// none); components without a shape there stay pending. Returns whether
/// any was placed.
pub fn place(adjustments: &mut Value, width: f64, height: f64, orientation: Option<u16>) -> bool {
    let mut placed = false;
    let Some(masks) = adjustments
        .get_mut(masks::MASKS.name())
        .and_then(Value::as_array_mut)
    else {
        return false;
    };
    for sub in masks
        .iter_mut()
        .filter_map(|m| {
            m.get_mut(masks::SUB_MASKS.name())
                .and_then(Value::as_array_mut)
        })
        .flatten()
    {
        let parameters = &sub[masks::PARAMETERS.name()];
        let Some(g) = parameters.get(PENDING) else {
            continue;
        };
        let Some(o) = orientation_of(parameters).or(orientation) else {
            continue;
        };
        if let Some(resolved) = sub[masks::TYPE.name()]
            .as_str()
            .and_then(|kind| placed_parameters(kind, g, width, height, o))
        {
            sub[masks::PARAMETERS.name()] = resolved;
            placed = true;
        }
    }
    placed
}

/// `def` with its pending components placed for a render of a photo whose
/// full decode is `width` × `height` (see the module comment); None when it
/// has none that can be placed (no orientation recorded, or no shape).
pub(crate) fn placed_layer(
    def: &MaskDefinition,
    (width, height): (f64, f64),
) -> Option<MaskDefinition> {
    let mut placed = None::<MaskDefinition>;
    for (i, sub) in def.sub_masks.iter().enumerate() {
        let Some(g) = sub.parameters.get(PENDING) else {
            continue;
        };
        let Some(parameters) = orientation_of(&sub.parameters)
            .and_then(|o| placed_parameters(&sub.mask_type, g, width, height, o))
        else {
            continue;
        };
        placed.get_or_insert_with(|| def.clone()).sub_masks[i].parameters = parameters;
    }
    placed
}

/// Moves the pending components through `matrix` (nine values by rows,
/// normalised to the unrotated raw of `width` x `height` pixels, as the
/// components are) the way Camera Raw 19.1 does under an Upright: a linear
/// gradient by its two points, a radial one and a dab by the centre, with
/// their shape and angle kept and one change of size.
pub(crate) fn apply_perspective(
    adjustments: &mut Value,
    matrix: &[f64; 9],
    (width, height): (f64, f64),
) {
    let map = Perspective {
        // From and to raw pixels.
        m: Matrix3::from_row_slice(&[width, 0.0, 0.0, 0.0, height, 0.0, 0.0, 0.0, 1.0])
            * Matrix3::from_row_slice(matrix)
            * Matrix3::from_row_slice(&[
                1.0 / width,
                0.0,
                0.0,
                0.0,
                1.0 / height,
                0.0,
                0.0,
                0.0,
                1.0,
            ]),
        size: Vector2::new(width, height),
    };
    for sub in adjustments
        .get_mut(masks::MASKS.name())
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
        .filter_map(|m| {
            m.get_mut(masks::SUB_MASKS.name())
                .and_then(Value::as_array_mut)
        })
        .flatten()
    {
        let kind = sub[masks::TYPE.name()].as_str().map(str::to_owned);
        let Some(g) = sub
            .get_mut(masks::PARAMETERS.name())
            .and_then(|p| p.get_mut(PENDING))
        else {
            continue;
        };
        // One the correction moves behind the horizon stays where it was.
        let _ = match kind.as_deref() {
            Some("linear") => map.linear(g),
            Some("radial") => map.radial(g),
            Some("brush") => map.brush(g),
            Some("color") => map.color(g),
            _ => None,
        };
    }
}

/// Mean magnification along the two image axes for radial shapes and dabs.
pub(crate) fn local_scale(horizontal: f64, vertical: f64) -> Option<f64> {
    let size = (horizontal + vertical) * 0.5;
    (size.is_finite() && size > 0.).then_some(size)
}

/// Represent a warped stroke by its largest radius and a relative
/// size per dab, independently of the pen pressure used to paint it.
pub(crate) fn normalize_dab_sizes(scales: &mut [f64]) -> Option<f64> {
    let largest = scales.iter().copied().fold(0., f64::max);
    if largest <= 0. {
        return None;
    }
    for size in scales {
        *size /= largest;
    }
    Some(largest)
}

/// A perspective on the pixels of the unrotated raw.
struct Perspective {
    m: Matrix3<f64>,
    size: Vector2<f64>,
}

impl Perspective {
    fn pixel(&self, p: Vector2<f64>) -> Option<Vector2<f64>> {
        let q = self.m * p.push(1.0);
        (q.z > 1e-6).then(|| q.xy() / q.z)
    }

    /// The change of size at `p`: the mean along the two image axes. Camera
    /// Raw's dabs have it within 0.4 %, its radial gradients within 2.5 %.
    fn scale(&self, p: Vector2<f64>) -> Option<f64> {
        let to = self.pixel(p)?;
        let w = (self.m * p.push(1.0)).z;
        let slope = (self.m.fixed_view::<2, 2>(0, 0) - to * self.m.fixed_view::<1, 2>(2, 0)) / w;
        local_scale(slope.column(0).norm(), slope.column(1).norm())
    }

    fn point(&self, g: &Value, x: &str, y: &str) -> Option<Vector2<f64>> {
        Some(Vector2::new(g[x].as_f64()?, g[y].as_f64()?).component_mul(&self.size))
    }

    fn set(&self, g: &mut Value, (x, y): (&str, &str), p: Vector2<f64>) {
        let p = p.component_div(&self.size);
        g[x] = json!(p.x);
        g[y] = json!(p.y);
    }

    fn linear(&self, g: &mut Value) -> Option<()> {
        let zero = self.pixel(self.point(g, "zeroX", "zeroY")?)?;
        let full = self.pixel(self.point(g, "fullX", "fullY")?)?;
        self.set(g, ("zeroX", "zeroY"), zero);
        self.set(g, ("fullX", "fullY"), full);
        Some(())
    }

    fn radial(&self, g: &mut Value) -> Option<()> {
        let a = self.point(g, "left", "top")?;
        let b = self.point(g, "right", "bottom")?;
        let centre = (a + b) / 2.0;
        let half = (b - a) / 2.0 * self.scale(centre)?;
        let centre = self.pixel(centre)?;
        self.set(g, ("left", "top"), centre - half);
        self.set(g, ("right", "bottom"), centre + half);
        Some(())
    }

    /// A list of [x, y, …] in place; None (unchanged) when one point is lost.
    fn list(&self, points: &mut Value) -> Option<Vec<Vector2<f64>>> {
        let values: Vec<f64> = points
            .as_array()?
            .iter()
            .map(Value::as_f64)
            .collect::<Option<_>>()?;
        let from: Vec<Vector2<f64>> = values
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&[x, y]| Vector2::new(x, y).component_mul(&self.size))
            .collect();
        let to: Vec<Vector2<f64>> = from.iter().map(|p| self.pixel(*p)).collect::<Option<_>>()?;
        for (i, p) in to.iter().enumerate() {
            points[2 * i] = json!(p.x / self.size.x);
            points[2 * i + 1] = json!(p.y / self.size.y);
        }
        Some(from)
    }

    /// Every dab changes its size by itself: its share of the stroke's
    /// largest goes beside its place, as a pen's pressure does.
    fn brush(&self, g: &mut Value) -> Option<()> {
        for stroke in g["strokes"].as_array_mut()? {
            let radius = stroke["radius"].as_f64()?;
            let dabs = stroke["dabs"].as_array_mut()?;
            let mut scales: Vec<f64> = dabs
                .iter_mut()
                .map(|dab| {
                    self.list(dab)
                        .and_then(|from| self.scale(*from.first()?))
                        .unwrap_or(1.0)
                })
                .collect();
            let Some(largest) = normalize_dab_sizes(&mut scales) else {
                continue;
            };
            for (dab, scale) in dabs.iter_mut().zip(scales) {
                if let Some(dab) = dab.as_array_mut() {
                    dab.truncate(2);
                    dab.push(json!((scale * 1e4).round() / 1e4));
                }
            }
            stroke["radius"] = json!(radius * largest);
        }
        Some(())
    }

    fn color(&self, g: &mut Value) -> Option<()> {
        for key in [masks::POINTS.name(), "areas"] {
            for points in g
                .get_mut(key)
                .and_then(Value::as_array_mut)
                .into_iter()
                .flatten()
            {
                self.list(points);
            }
        }
        Some(())
    }
}

/// Whether a pending brush component holds an Auto Mask stroke (its layer
/// needs the photo's pixels, as a placed one does).
pub(crate) fn has_auto_mask_stroke(parameters: &Value) -> bool {
    parameters[PENDING]["strokes"]
        .as_array()
        .is_some_and(|strokes| strokes.iter().any(|s| s[masks::AUTO_MASK.name()] == true))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mask_generation::{
        PhotoGeometry, generate_layer_mask, prepare_parametric_mask_source,
    };
    use image::{DynamicImage, Rgb32FImage};

    /// A catalog import's layers (as `preset_converter::lightroom_masks`
    /// writes them), the orientation recorded when `orientation` is given.
    fn imported(orientation: Option<u16>) -> Value {
        let sub = |kind: &str, mode: &str, mut g: Value| {
            if let Some(o) = orientation {
                g[ORIENTATION] = json!(o);
            }
            json!({"id": format!("lr-{kind}-{mode}"), "type": kind, "visible": true,
                "invert": false, "opacity": 100.0, "mode": mode,
                "parameters": {PENDING: g}})
        };
        let layer = |id: &str, version: Option<u32>, subs: Vec<Value>| {
            let mut layer = json!({"id": id, "name": id, "visible": true, "invert": false,
                "opacity": 100.0, "adjustments": {"exposure": 1.0}, "subMasks": subs});
            if let Some(v) = version {
                layer["maskVersion"] = json!(v);
            }
            layer
        };
        json!({"masks": [
            layer("gradients", None, vec![
                sub("linear", "additive", json!({"zeroX": 0.55, "zeroY": 0.4, "fullX": 0.5, "fullY": 0.1})),
                sub("radial", "subtractive", json!({"top": 0.2, "left": 0.3, "bottom": 0.6,
                    "right": 0.7, "angle": 15.0, "feather": 80.0})),
            ]),
            layer("precise", Some(2), vec![
                sub("radial", "additive", json!({"top": 0.1, "left": 0.1, "bottom": 0.5,
                    "right": 0.6, "angle": -30.0, "feather": 40.0})),
            ]),
            layer("brush", None, vec![
                sub("brush", "additive", json!({"strokes": [
                    {"dabs": [[0.3, 0.5], [0.35, 0.52], [0.4, 0.55]], "radius": 0.05,
                        "flow": 0.7, "centerWeight": 0.5, "autoMask": false},
                    {"dabs": [[0.6, 0.3], [0.62, 0.35]], "radius": 0.04,
                        "flow": 1.0, "centerWeight": 0.0, "autoMask": true}]})),
            ]),
            layer("color", None, vec![
                sub("color", "additive", json!({"points": [[0.25, 0.75]],
                    "areas": [[0.5, 0.5, 0.7, 0.5, 0.7, 0.6, 0.5, 0.6]], "refine": 40.0})),
            ]),
        ]})
    }

    /// Masks move with the photo's content as in Camera Raw: a linear gradient
    /// by its points, a radial one by its centre with its proportions and
    /// angle, dabs and colour samples.
    #[test]
    fn components_follow_a_perspective() {
        let (w, h) = (6000.0, 4000.0);
        let matrix = [1.2, 0.05, -0.1, 0.03, 1.1, -0.04, 0.35, -0.2, 1.0];
        let to = |x: f64, y: f64| {
            let at = |r: usize| matrix[r] * x + matrix[r + 1] * y + matrix[r + 2];
            (at(0) / at(6) * w, at(3) / at(6) * h)
        };
        let before = imported(None);
        let mut after = before.clone();
        apply_perspective(&mut after, &matrix, (w, h));
        let part = |recipe: &Value, layer: usize, sub: usize| {
            recipe["masks"][layer]["subMasks"][sub]["parameters"][PENDING].clone()
        };
        let n = |g: &Value, k: &str| g[k].as_f64().unwrap();

        let (a, b) = (part(&before, 0, 1), part(&after, 0, 1));
        let size = |g: &Value| {
            (
                (n(g, "right") - n(g, "left")) * w,
                (n(g, "bottom") - n(g, "top")) * h,
            )
        };
        let middle = |g: &Value| {
            (
                (n(g, "left") + n(g, "right")) / 2.0,
                (n(g, "top") + n(g, "bottom")) / 2.0,
            )
        };
        let (cx, cy) = middle(&a);
        let (x, y) = to(cx, cy);
        let (cx2, cy2) = middle(&b);
        assert!((cx2 * w - x).abs() < 1e-6 && (cy2 * h - y).abs() < 1e-6);
        let ((sx, sy), (sx2, sy2)) = (size(&a), size(&b));
        let step = 1e-3;
        let along = |dx: f64, dy: f64| {
            let (x1, y1) = to(cx + dx / w, cy + dy / h);
            (x1 - x).hypot(y1 - y) / step
        };
        let scale = (along(step, 0.0) + along(0.0, step)) / 2.0;
        assert!((sx2 / sx - scale).abs() < 1e-4, "{} {scale}", sx2 / sx);
        assert!((sy2 / sy - scale).abs() < 1e-4, "{} {scale}", sy2 / sy);
        assert_eq!(a["angle"], b["angle"]);

        let (a, b) = (part(&before, 0, 0), part(&after, 0, 0));
        for (kx, ky) in [("zeroX", "zeroY"), ("fullX", "fullY")] {
            let (x, y) = to(n(&a, kx), n(&a, ky));
            assert!((n(&b, kx) * w - x).abs() < 1e-6 && (n(&b, ky) * h - y).abs() < 1e-6);
        }

        let (a, b) = (part(&before, 2, 0), part(&after, 2, 0));
        let dab = &b["strokes"][0]["dabs"][0];
        let (x, y) = to(0.3, 0.5);
        assert!((dab[0].as_f64().unwrap() * w - x).abs() < 1e-6);
        assert!((dab[1].as_f64().unwrap() * h - y).abs() < 1e-6);
        // Each dab has its own change of size, also as drawn.
        let size_at = |x: f64, y: f64| {
            let (x0, y0) = to(x, y);
            let along = |dx: f64, dy: f64| {
                let (x1, y1) = to(x + dx / w, y + dy / h);
                (x1 - x0).hypot(y1 - y0) / 1e-3
            };
            (along(1e-3, 0.0) + along(0.0, 1e-3)) / 2.0
        };
        let line = &placed_parameters("brush", &b, w, h, 1).unwrap()["lines"][0];
        assert_eq!(line["pressureSize"], true);
        let radius = a["strokes"][0]["radius"].as_f64().unwrap() * w;
        let dabs = a["strokes"][0]["dabs"].as_array().unwrap();
        assert!(dabs.len() > 1);
        for (dab, point) in dabs.iter().zip(line["points"].as_array().unwrap()) {
            let expected = radius * size_at(dab[0].as_f64().unwrap(), dab[1].as_f64().unwrap());
            let drawn = line["brushSize"].as_f64().unwrap() / 2.0 * point["p"].as_f64().unwrap();
            assert!((drawn / expected - 1.0).abs() < 1e-3, "{drawn} {expected}");
        }
        let sample = &part(&after, 3, 0)["points"][0];
        let (x, y) = to(0.25, 0.75);
        assert!((sample[0].as_f64().unwrap() * w - x).abs() < 1e-6);
        assert!((sample[1].as_f64().unwrap() * h - y).abs() < 1e-6);

        // No correction, no change (but for rounding).
        let mut same = before.clone();
        apply_perspective(
            &mut same,
            &[1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
            (w, h),
        );
        for (layer, sub, kind) in [(0, 0, "linear"), (0, 1, "radial"), (1, 0, "radial")] {
            for o in [1, 6] {
                let place = |g: Value| placed_parameters(kind, &g, w, h, o).unwrap();
                assert_eq!(
                    place(part(&before, layer, sub)),
                    place(part(&same, layer, sub)),
                    "{kind} {o}"
                );
            }
        }
    }

    /// The photo as decoded: 300 × 200 with colours varying across it.
    fn photo() -> DynamicImage {
        DynamicImage::ImageRgb32F(Rgb32FImage::from_fn(300, 200, |x, y| {
            image::Rgb([
                x as f32 / 300.0,
                y as f32 / 200.0,
                ((x + y) % 37) as f32 / 37.0,
            ])
        }))
    }

    /// Each layer's mask of `adjustments` drawn as the editor's or an
    /// export's render draws it, at half size.
    fn render(adjustments: &Value, geometry: &PhotoGeometry) -> Vec<(Vec<u8>, Option<Vec<u16>>)> {
        let defs = crate::image_processing::mask_definitions_from_json(adjustments);
        let source = defs
            .iter()
            .any(MaskDefinition::requires_warped_image)
            .then(|| prepare_parametric_mask_source(&photo(), false, 1.0, adjustments).unwrap());
        let steps = adjustments["orientationSteps"].as_u64().unwrap_or(0);
        let (w, h) = if steps % 2 == 1 {
            (100, 150)
        } else {
            (150, 100)
        };
        defs.iter()
            .map(|def| {
                let mask =
                    generate_layer_mask(def, w, h, 0.5, (1.5, 2.0), geometry, source.as_ref())
                        .unwrap();
                (mask.as_raw().clone(), mask.wide().map(<[u16]>::to_vec))
            })
            .collect()
    }

    #[test]
    fn pending_masks_render_as_the_editor_places_them() {
        for (orientation, shown) in [
            (1, json!({})),
            (6, json!({})),
            (8, json!({"orientationSteps": 1, "rotation": 4.5})),
            (
                3,
                json!({"flipHorizontal": true, "orientationSteps": 3, "rotation": -2.0}),
            ),
        ] {
            let mut pending = imported(Some(orientation));
            for (k, v) in shown.as_object().unwrap() {
                pending[k] = v.clone();
            }
            let mut placed = pending.clone();
            assert!(place(&mut placed, 300.0, 200.0, None));
            assert!(!placed.to_string().contains(PENDING));
            let decoded = PhotoGeometry::from_adjustments(&pending).with_decoded_size(300, 200);
            let rendered = render(&placed, &decoded);
            assert!(
                rendered
                    .iter()
                    .all(|(bytes, _)| bytes.iter().any(|&v| v > 0))
            );
            assert_eq!(
                render(&pending, &decoded),
                rendered,
                "{orientation} {shown}"
            );
            // A reduced copy, which knows the photo's size only roughly,
            // leaves them out as before.
            let reduced = PhotoGeometry::from_adjustments(&pending).with_photo_size(300.0, 200.0);
            let left_out = render(&pending, &reduced);
            assert_ne!(left_out, rendered);
            assert_eq!(left_out, render(&imported(None), &reduced));
        }
    }

    #[test]
    fn placed_gradients_keep_the_falloff_version_of_their_import() {
        let key = crate::recipe_versions::gradient::KEY;
        let linear = json!({"zeroX": 0.5, "zeroY": 0.5, "fullX": 0.5, "fullY": 0.1});
        let radial = json!({"top": 0.2, "left": 0.2, "bottom": 0.8, "right": 0.8,
            "angle": 0.0, "feather": 50.0});
        for (kind, g) in [("linear", linear), ("radial", radial)] {
            // Imported before the key: the straight ramp, as it rendered.
            let old = placed_parameters(kind, &g, 300.0, 200.0, 1).unwrap();
            assert!(old.get(key).is_none(), "{kind}");
            let mut new = g.clone();
            new[key] = json!(2);
            let placed = placed_parameters(kind, &new, 300.0, 200.0, 1).unwrap();
            assert_eq!(placed[key], 2, "{kind}");
        }
    }

    #[test]
    fn masks_imported_without_their_photos_orientation_render_as_before() {
        // Imported before imports recorded it: left out as they always
        // were, whatever the render knows, until the editor places them.
        let mut recipe = imported(None);
        assert!(needs_orientation(&recipe));
        let decoded = PhotoGeometry::default().with_decoded_size(300, 200);
        let reduced = PhotoGeometry::default().with_photo_size(300.0, 200.0);
        assert_eq!(render(&recipe, &decoded), render(&recipe, &reduced));
        // Spots' orientation (recorded for every render of an older import)
        // leaves masks alone.
        crate::lightroom_retouch::set_orientation(&mut recipe, 6);
        assert!(needs_orientation(&recipe));
        assert_eq!(render(&recipe, &decoded), render(&recipe, &reduced));
        // The import records it.
        set_orientation(&mut recipe, 6);
        assert!(!needs_orientation(&recipe));
        assert_eq!(
            recipe["masks"][2]["subMasks"][0]["parameters"][PENDING][ORIENTATION],
            6
        );
        let mut placed = recipe.clone();
        assert!(place(&mut placed, 300.0, 200.0, None));
        assert_eq!(render(&recipe, &decoded), render(&placed, &decoded));
        assert_ne!(render(&recipe, &decoded), render(&recipe, &reduced));
    }

    #[test]
    fn a_pending_auto_mask_stroke_asks_for_the_photo() {
        let recipe = imported(Some(1));
        let defs = crate::image_processing::mask_definitions_from_json(&recipe);
        assert!(defs[2].requires_warped_image());
        assert!(!defs[0].requires_warped_image());
    }
}
