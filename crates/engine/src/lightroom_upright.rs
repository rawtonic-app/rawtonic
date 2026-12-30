//! Lightroom's and Camera Raw's Upright (`crs:PerspectiveUpright`) as
//! Rawtonic's guided perspective.
//!
//! Every mode keeps its solution as `crs:UprightTransform_N` (N: the mode),
//! nine values by rows from the lens-corrected photo to the corrected one,
//! both 0-1 from the top left corner in the raw's own, unoriented frame.
//! It is applied before the manual Transform sliders and the crop, and alone
//! gives Camera Raw 19.1's picture within 0.02 % of the long edge (notes:
//! benchmark-results/lrgeo3-2026-12-30). It is imported turned into the photo
//! as shown (`GuidedPerspective::imported_matrix`), with the guides of Guided
//! Upright beside it so the correction can be edited.
//!
//! Lightroom stores each guide as `crs:UprightFourSegments_N="x1,y1,x2,y2"`
//! (`UprightFourSegmentsCount` of them), normalised to Lightroom's whole
//! image in the raw's own, unoriented frame (a guide drawn on a photo shown
//! turned is stored unturned): the sensor image before the camera's aspect
//! crop, as its crop (a Panasonic 1:1 photo is a crop of the 4:3 image; a
//! Sony ARW set to another aspect ratio is not settled and left out). The
//! guides lie *before* the lens profile (`LensProfileEnable`,
//! an Adobe or the camera's "Camera Settings" profile): a guide drawn on the
//! corrected photo is stored at the uncorrected position of its ends.
//! Without a profile the stored ends are where they were drawn, on the photo
//! with only the corrections Lightroom applies to some cameras regardless
//! (Fujifilm, Panasonic), which Rawtonic's import keeps as the camera's
//! correction (`library_import::lightroom_lens`). Camera Raw 18.7, 24
//! photos: stored and drawn ends agree without a profile and differ by the
//! profile's distortion with one, up to 9 % of the radius (notes:
//! benchmark-results/guq1-2026-11-17). Rawtonic's guides lie on the
//! corrected photo, so with a profile each end goes through the photo's own
//! lens correction (`WarpPoints::to_output`). The guide's kind follows its
//! direction, as in Lightroom (which stores none).

use std::path::Path;

use serde_json::Value;

use rawtonic_recipe::KeyValue;
use rawtonic_recipe::geometry::GuidedPerspective;

use crate::guided_perspective::{
    GuideLine, GuideOrientation, GuidePoint, flatten_row_major, matmul,
};
use crate::image_processing::{GeometryParams, WarpPoints, get_geometry_params_from_json};

/// Lightroom's Guided Upright mode (`crs:PerspectiveUpright`).
pub const GUIDED: f64 = 5.0;

/// `crs:key` of Lightroom's XMP, in its attribute or its element form.
fn value(xmp: &str, key: &str) -> Option<String> {
    let attribute = regex::Regex::new(&format!(r#"crs:{key}\s*=\s*"([^"]*)""#)).ok()?;
    let element = regex::Regex::new(&format!(r"<crs:{key}>([^<]*)</crs:{key}>")).ok()?;
    attribute
        .captures(xmp)
        .or_else(|| element.captures(xmp))
        .map(|c| c[1].trim().to_string())
}

fn number(xmp: &str, key: &str) -> Option<f64> {
    value(xmp, key).and_then(|v| v.trim_start_matches('+').parse::<f64>().ok())
}

/// The solution of the Upright mode in use: its name as in
/// `GuidedPerspective::upright` and its nine values, as stored. None without
/// Upright, for an unknown mode and for anything but nine numbers.
fn stored_solution(xmp: &str) -> Option<(&'static str, [f64; 9])> {
    let index = number(xmp, "PerspectiveUpright")?;
    let mode = [
        (1.0, "auto"),
        (2.0, "full"),
        (3.0, "level"),
        (4.0, "vertical"),
        (GUIDED, "guided"),
    ]
    .into_iter()
    .find_map(|(i, mode)| (i == index).then_some(mode))?;
    let values: Vec<f64> = value(xmp, &format!("UprightTransform_{index}"))?
        .split(',')
        .map(|v| v.trim().parse::<f64>().ok().filter(|v| v.is_finite()))
        .collect::<Option<_>>()?;
    Some((mode, values.try_into().ok()?))
}

/// A stored solution turned from the raw's own frame into the photo shown
/// with EXIF `orientation`.
fn oriented_matrix(matrix: &[f64; 9], orientation: u16) -> [f64; 9] {
    let turn = |orientation: u16| {
        let at = |x, y| crate::lightroom_retouch::orient_point(orientation, x, y);
        let (o, x, y) = (at(0.0, 0.0), at(1.0, 0.0), at(0.0, 1.0));
        [
            [x.0 - o.0, y.0 - o.0, o.0],
            [x.1 - o.1, y.1 - o.1, o.1],
            [0.0, 0.0, 1.0],
        ]
    };
    let m: [[f64; 3]; 3] = std::array::from_fn(|r| std::array::from_fn(|c| matrix[3 * r + c]));
    flatten_row_major(&matmul(
        &turn(orientation),
        &matmul(&m, &turn(undone(orientation))),
    ))
}

/// The orientation that undoes `orientation`: 6 and 8 undo each other, the
/// others themselves.
fn undone(orientation: u16) -> u16 {
    match orientation {
        6 => 8,
        8 => 6,
        o => o,
    }
}

/// A solved Upright of another editor's edit, ready for the recipe.
#[derive(Debug, Clone, PartialEq)]
pub struct Solution {
    /// `GuidedPerspective::upright`.
    pub mode: &'static str,
    /// `GuidedPerspective::imported_matrix`.
    pub matrix: [f64; 9],
    /// The photo's size as shown, and its EXIF orientation.
    size: (f64, f64),
    orientation: u16,
}

impl Solution {
    /// The photo's size before its EXIF orientation.
    fn raw_size(&self) -> (f64, f64) {
        let (w, h) = self.size;
        if (5..=8).contains(&self.orientation) {
            (h, w)
        } else {
            (w, h)
        }
    }
}

/// Moves the masks of a Lightroom edit (`lightroom_masks`, still in
/// Lightroom's form) with the perspective of its recipe `adjustments`, which
/// holds `solution`. Lightroom keeps them on the photo before Upright (Camera
/// Raw 19.1 draws a radial gradient where the correction takes its content),
/// Rawtonic draws its masks on the corrected photo.
pub fn move_masks(adjustments: &mut Value, solution: &Solution) {
    let (w, h) = solution.size;
    let params = get_geometry_params_from_json(adjustments);
    let centred = crate::image_processing::perspective(&params, w, h);
    let from_unit = [[w, 0.0, -w / 2.0], [0.0, h, -h / 2.0], [0.0, 0.0, 1.0]];
    let to_unit = [[1.0 / w, 0.0, 0.5], [0.0, 1.0 / h, 0.5], [0.0, 0.0, 1.0]];
    let shown = flatten_row_major(&matmul(&to_unit, &matmul(&centred, &from_unit)));
    let raw = oriented_matrix(&shown, undone(solution.orientation));
    crate::lightroom_masks::apply_perspective(adjustments, &raw, solution.raw_size());
}

/// The solution stored in `xmp` for a photo of `width` x `height` pixels (in
/// the raw's own frame) shown with EXIF `orientation`. None when there is
/// none or it is no correction (`guided_perspective::imported_homography`).
pub fn solution(xmp: &str, (width, height): (f64, f64), orientation: u16) -> Option<Solution> {
    let (mode, stored) = stored_solution(xmp)?;
    let matrix = oriented_matrix(&stored, orientation);
    let (width, height) = if (5..=8).contains(&orientation) {
        (height, width)
    } else {
        (width, height)
    };
    crate::guided_perspective::imported_homography(&matrix, width, height)?;
    Some(Solution {
        mode,
        matrix,
        size: (width, height),
        orientation,
    })
}

/// [`solution`] for the photo at `path`. None as well where Lightroom's
/// image is not the frame Rawtonic develops (an aspect ratio set in the
/// camera, a DNG's crop): the solution belongs to the whole sensor image.
pub fn solution_for_file(xmp: &str, path: &Path) -> Option<Solution> {
    stored_solution(xmp)?;
    if !crate::formats::is_raw_file(path) {
        let bytes = std::fs::read(path).ok()?;
        let orientation = crate::image_loader::source_orientation(&bytes, &path.to_string_lossy());
        let (w, h) = image::image_dimensions(path).ok()?;
        return solution(xmp, (f64::from(w), f64::from(h)), orientation);
    }
    let source = rawler::rawsource::RawSource::new(path).ok()?;
    let (frame, sensor) = rawtonic_rawdecode::source_frame::frame_and_sensor(
        &source,
        rawtonic_rawdecode::source_frame::VERSION,
    )?;
    if frame.rect != sensor
        || skips_unsettled_aspect_frame(path, sensor, || {
            rawtonic_rawdecode::source_frame::frame(&source, 1).map(|aspect| aspect.rect)
        })
    {
        return None;
    }
    let [_, _, w, h] = frame.rect;
    solution(xmp, (w as f64, h as f64), frame.orientation)
}

/// The guides of a Guided Upright edit, as stored (x1, y1, x2, y2,
/// normalised to the sensor image), from Lightroom's XMP; none for other
/// Upright modes, no Upright, or no guides. Reads both the attribute and the
/// element form of the keys.
pub fn segments(xmp: &str) -> Vec<[f64; 4]> {
    let value = |key: &str| value(xmp, key);
    let number = |key: &str| number(xmp, key);
    if number("PerspectiveUpright") != Some(GUIDED) {
        return Vec::new();
    }
    let count = number("UprightFourSegmentsCount").unwrap_or(0.0);
    if !(0.0..=16.0).contains(&count) {
        return Vec::new();
    }
    (0..count as usize)
        .filter_map(|i| {
            let text = value(&format!("UprightFourSegments_{i}"))?;
            let v: Vec<f64> = text
                .split(',')
                .filter_map(|n| n.trim().parse::<f64>().ok())
                .filter(|n| n.is_finite())
                .collect();
            (v.len() == 4).then(|| [v[0], v[1], v[2], v[3]])
        })
        .collect()
}

/// Rawtonic guide lines for Lightroom's `segments` normalised to `whole`, on
/// a photo whose developed frame is `frame` (both x, y, width, height in the
/// raw's unoriented buffer pixels) shown with EXIF `orientation`, through
/// `warp` (the photo's lens correction only, built for the oriented frame;
/// None: stored on the corrected photo). Rawtonic's guides are normalised to
/// the photo as decoded (oriented). Ends the correction cannot place drop
/// their guide.
pub fn guide_lines(
    segments: &[[f64; 4]],
    whole: [f64; 4],
    frame: [f64; 4],
    orientation: u16,
    warp: Option<&WarpPoints>,
) -> Vec<GuideLine> {
    let [sx, sy, sw, sh] = whole;
    let [fx, fy, fw, fh] = frame;
    if !(sw > 0.0 && sh > 0.0 && fw > 0.0 && fh > 0.0) {
        return Vec::new();
    }
    // The oriented frame's size.
    let (fw, fh) = if (5..=8).contains(&orientation) {
        (fh, fw)
    } else {
        (fw, fh)
    };
    let place = |x: f64, y: f64| -> Option<GuidePoint> {
        let (ux, uy) = ((sx + x * sw - fx) / frame[2], (sy + y * sh - fy) / frame[3]);
        let (nx, ny) = crate::lightroom_retouch::orient_point(orientation, ux, uy);
        let (px, py) = (nx * fw, ny * fh);
        let (ox, oy) = match warp {
            Some(warp) => warp
                .to_output(px as f32, py as f32)
                .map(|(x, y)| (f64::from(x), f64::from(y)))?,
            None => (px, py),
        };
        let point = GuidePoint {
            x: ox / fw,
            y: oy / fh,
        };
        (point.x.is_finite() && point.y.is_finite()).then_some(point)
    };
    segments
        .iter()
        .enumerate()
        .filter_map(|(i, s)| {
            let p1 = place(s[0], s[1])?;
            let p2 = place(s[2], s[3])?;
            let vertical = ((p2.y - p1.y) * fh).abs() >= ((p2.x - p1.x) * fw).abs();
            Some(GuideLine {
                id: format!("lightroom-{i}"),
                orientation: if vertical {
                    GuideOrientation::Vertical
                } else {
                    GuideOrientation::Horizontal
                },
                p1,
                p2,
            })
        })
        .collect()
}

/// The photo's lens correction alone (no transform, no guides) as the
/// recipe `adjustments` renders it: the stored lens choice, or for a recipe
/// without one the default a never-edited photo gets.
fn lens_warp(adjustments: &Value, path: &Path, width: u32, height: u32) -> WarpPoints {
    let mut probe = adjustments.clone();
    crate::embedded_lens::apply_default(&mut probe, path);
    let lens_only = GeometryParams {
        vertical: 0.0,
        horizontal: 0.0,
        rotate: 0.0,
        aspect: 0.0,
        scale: 100.0,
        x_offset: 0.0,
        y_offset: 0.0,
        guided_lines: Vec::new(),
        guided_perspective_enabled: false,
        guided_fill: false,
        guided_matrix: None,
        ..get_geometry_params_from_json(&probe)
    };
    WarpPoints::new(&lens_only, width, height)
}

/// Points another editor keeps on the photo before its lens correction
/// (normalised to the unrotated frame, as Capture One's gradients), moved
/// to where the lens correction of `warp` (built for the frame `size` shown
/// with EXIF `orientation`) shows that content, normalised the same way.
/// None for a point the correction cannot place.
pub fn through_lens(
    warp: &WarpPoints,
    orientation: u16,
    (width, height): (f64, f64),
) -> impl Fn(f64, f64) -> Option<(f64, f64)> + '_ {
    let back = undone(orientation);
    move |x, y| {
        let (nx, ny) = crate::lightroom_retouch::orient_point(orientation, x, y);
        let (ox, oy) = warp.to_output((nx * width) as f32, (ny * height) as f32)?;
        let (ux, uy) = crate::lightroom_retouch::orient_point(
            back,
            f64::from(ox) / width,
            f64::from(oy) / height,
        );
        (ux.is_finite() && uy.is_finite()).then_some((ux, uy))
    }
}

/// The lens correction `adjustments` gives the RAW at `path` (as
/// `lens_warp`), with the developed frame's EXIF orientation and its size as
/// shown, for `through_lens`; None when the RAW cannot be read.
pub fn lens_for_file(adjustments: &Value, path: &Path) -> Option<(WarpPoints, u16, (f64, f64))> {
    let source = rawler::rawsource::RawSource::new(path).ok()?;
    let (frame, _) = rawtonic_rawdecode::source_frame::frame_and_sensor(
        &source,
        rawtonic_rawdecode::source_frame::VERSION,
    )?;
    let [_, _, w, h] = frame.rect;
    let (w, h) = if (5..=8).contains(&frame.orientation) {
        (h, w)
    } else {
        (w, h)
    };
    let warp = lens_warp(adjustments, path, w as u32, h as u32);
    Some((warp, frame.orientation, (w as f64, h as f64)))
}

/// Lightroom's Guided Upright guides in `xmp` as Rawtonic guide lines for the
/// RAW at `path` whose translated recipe is `adjustments` (`profile`:
/// Lightroom's lens profile was on); none when the edit has no Guided
/// Upright, fewer than two guides or the RAW cannot be read.
pub fn lines_for_file(
    xmp: &str,
    path: &Path,
    adjustments: &Value,
    profile: bool,
) -> Vec<GuideLine> {
    let segments = segments(xmp);
    if segments.len() < 2 {
        return Vec::new();
    }
    let Ok(source) = rawler::rawsource::RawSource::new(path) else {
        return Vec::new();
    };
    let Some((frame, sensor)) = rawtonic_rawdecode::source_frame::frame_and_sensor(
        &source,
        rawtonic_rawdecode::source_frame::VERSION,
    ) else {
        return Vec::new();
    };
    // A Sony ARW set to another aspect ratio in the camera (16:9 on a 3:2
    // sensor): which image Lightroom's numbers refer to is not settled (on
    // B488 neither the sensor nor the camera's frame puts both guides on
    // their edges; notes: benchmark-results/guq1-2026-11-17), so its guides
    // are left out rather than placed on other edges.
    if skips_unsettled_aspect_frame(path, sensor, || {
        rawtonic_rawdecode::source_frame::frame(&source, 1).map(|aspect| aspect.rect)
    }) {
        return Vec::new();
    }
    let [_, _, w, h] = frame.rect;
    let (w, h) = if (5..=8).contains(&frame.orientation) {
        (h, w)
    } else {
        (w, h)
    };
    let warp = profile.then(|| lens_warp(adjustments, path, w as u32, h as u32));
    let f = |r: [usize; 4]| r.map(|v| v as f64);
    guide_lines(
        &segments,
        f(sensor),
        f(frame.rect),
        frame.orientation,
        warp.as_ref(),
    )
}

// Keep the metadata guard separate so its fail-closed case can be tested
// without a private RAW. Read the old aspect frame only for ARWs, as before.
fn skips_unsettled_aspect_frame(
    path: &Path,
    sensor: [usize; 4],
    aspect: impl FnOnce() -> Option<[usize; 4]>,
) -> bool {
    crate::source_frame::extension_of(&path.to_string_lossy()).eq_ignore_ascii_case("arw")
        && aspect().is_some_and(|rect| rect != sensor)
}

/// Sets `guidedPerspective` from Lightroom's Upright: its `solution`
/// (`solution_for_file`), the guides of Guided Upright, or both. Constrain
/// crop is Lightroom's own switch, on where the edit has none, and always off
/// when Lightroom's crop was imported (`has_crop`): it frames the corrected
/// photo as it is, not zoomed. False when there was nothing to import.
pub fn apply(
    adjustments: &mut Value,
    xmp: &str,
    path: &Path,
    solution: Option<&Solution>,
    profile: bool,
    has_crop: bool,
) -> bool {
    let lines = if crate::formats::is_raw_file(path) {
        lines_for_file(xmp, path, adjustments, profile)
    } else {
        solution.map_or_else(Vec::new, |s| {
            // Lightroom's image of a finished photo is the whole photo.
            let (w, h) = s.size;
            let warp = profile.then(|| lens_warp(adjustments, path, w as u32, h as u32));
            let (w, h) = s.raw_size();
            let whole = [0.0, 0.0, w, h];
            guide_lines(&segments(xmp), whole, whole, s.orientation, warp.as_ref())
        })
    };
    if solution.is_none() && lines.len() < 2 {
        return false;
    }
    let constrain = value(xmp, "CropConstrainToWarp").is_none_or(|v| v != "0" && v != "false");
    let Some(map) = adjustments.as_object_mut() else {
        return false;
    };
    let guided = GuidedPerspective {
        enabled: true,
        lines,
        upright: Some(solution.map_or("guided", |s| s.mode).to_owned()),
        auto_crop: Some(constrain && !has_crop),
        imported_matrix: solution.map(|s| s.matrix),
    };
    let key = rawtonic_recipe::geometry::GUIDED_PERSPECTIVE;
    map.insert(key.name().into(), guided.to_json());
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    const XMP: &str = r#"<rdf:Description crs:PerspectiveUpright="5"
        crs:UprightVersion="151388160" crs:UprightTransformCount="6"
        crs:UprightFourSegmentsCount="2"
        crs:UprightFourSegments_0="0.200000000,0.100000000,0.250000000,0.900000000"
        crs:UprightFourSegments_1="0.800000000,0.100000000,0.750000000,0.900000000"/>"#;

    /// Lightroom's solution for a real edit (raw frame, 3:2).
    const SOLVED: [f64; 9] = [
        1.166578437,
        -0.001313514,
        -0.029109896,
        0.063860704,
        1.107176198,
        -0.059596128,
        0.063710896,
        0.045122592,
        1.0,
    ];

    fn solved(mode: u32, matrix: &str) -> String {
        format!(
            r#"<rdf:Description crs:PerspectiveUpright="{mode}" crs:UprightTransformCount="6"
            crs:UprightTransform_{mode}="{matrix}"/>"#
        )
    }

    fn listed(matrix: &[f64; 9]) -> String {
        matrix.map(|v| format!("{v:.9}")).join(",")
    }

    fn project(m: &[f64; 9], (x, y): (f64, f64)) -> (f64, f64) {
        let w = m[6] * x + m[7] * y + m[8];
        (
            (m[0] * x + m[1] * y + m[2]) / w,
            (m[3] * x + m[4] * y + m[5]) / w,
        )
    }

    /// Whatever the photo's EXIF orientation, mirrored ones too, the solution
    /// moves the same content to the same place; as rendered as well, and in
    /// both forms of the XMP.
    #[test]
    fn a_solution_follows_the_photos_orientation() {
        use crate::lightroom_retouch::orient_point;
        let xmp = solved(1, &listed(&SOLVED));
        for orientation in 1..=8u16 {
            let found = solution(&xmp, (6000.0, 4000.0), orientation).unwrap();
            assert_eq!(found.mode, "auto");
            let (w, h) = if orientation >= 5 {
                (4000.0, 6000.0)
            } else {
                (6000.0, 4000.0)
            };
            let params = get_geometry_params_from_json(&serde_json::json!({
                "guidedPerspective": {"enabled": true, "lines": [], "upright": "auto",
                    "autoCrop": false, "importedMatrix": found.matrix}}));
            let warp = WarpPoints::new(&params, w as u32, h as u32);
            for point in [(0.1, 0.2), (0.9, 0.3), (0.5, 0.5), (0.35, 0.85)] {
                let to = project(&SOLVED, point);
                let from = orient_point(orientation, point.0, point.1);
                let to = orient_point(orientation, to.0, to.1);
                let turned = project(&found.matrix, from);
                assert!(
                    (turned.0 - to.0).abs() < 1e-8 && (turned.1 - to.1).abs() < 1e-8,
                    "{orientation}: {turned:?} {to:?}"
                );
                let shown = warp
                    .to_output((from.0 * w) as f32, (from.1 * h) as f32)
                    .unwrap();
                assert!(
                    (f64::from(shown.0) - to.0 * w).abs() < 0.05
                        && (f64::from(shown.1) - to.1 * h).abs() < 0.05,
                    "{orientation}: {shown:?} {to:?}"
                );
            }
        }
        let element = format!(
            "<crs:PerspectiveUpright>4</crs:PerspectiveUpright>\
             <crs:UprightTransform_1>1,0,0,0,1,0,0,0,1</crs:UprightTransform_1>\
             <crs:UprightTransform_4>{}</crs:UprightTransform_4>",
            listed(&SOLVED)
        );
        let found = solution(&element, (6000.0, 4000.0), 1).unwrap();
        assert_eq!(found.mode, "vertical");
        assert!((found.matrix[0] - SOLVED[0]).abs() < 1e-12);
    }

    /// The manual Transform sliders act on the corrected photo, as in
    /// Lightroom, and the solution wins over guides beside it.
    #[test]
    fn a_solution_comes_before_the_manual_sliders() {
        let (w, h) = (6000.0, 4000.0);
        let mut recipe = serde_json::json!({"transformVertical": 30.0, "transformHorizontal": -40.0,
            "transformRotate": 3.0, "transformScale": 110.0});
        let manual = get_geometry_params_from_json(&recipe);
        let manual = crate::image_processing::manual_transform(&manual, w, h);
        let manual = flatten_row_major(&manual);
        recipe["guidedPerspective"] = serde_json::json!({"enabled": true, "upright": "guided",
            "autoCrop": false, "importedMatrix": SOLVED,
            "lines": guide_lines(&segments(XMP), [0.0, 0.0, w, h], [0.0, 0.0, w, h], 1, None)});
        let warp = WarpPoints::new(&get_geometry_params_from_json(&recipe), w as u32, h as u32);
        for (x, y) in [(0.2, 0.2), (0.8, 0.3), (0.5, 0.5), (0.3, 0.8)] {
            let upright = project(&SOLVED, (x, y));
            let centred = ((upright.0 - 0.5) * w, (upright.1 - 0.5) * h);
            let (ex, ey) = project(&manual, centred);
            let (sx, sy) = warp.to_output((x * w) as f32, (y * h) as f32).unwrap();
            assert!(
                (f64::from(sx) - ex - w / 2.0).abs() < 0.1
                    && (f64::from(sy) - ey - h / 2.0).abs() < 0.1,
                "{sx},{sy} {ex},{ey}"
            );
            // A preview, a quarter of the size, shows the same frame, zoomed to
            // fill as well.
            for fill in [false, true] {
                recipe["guidedPerspective"]["autoCrop"] = fill.into();
                let params = get_geometry_params_from_json(&recipe);
                let at = |w: f64, h: f64| {
                    let warp = WarpPoints::new(&params, w as u32, h as u32);
                    let (px, py) = warp.to_output((x * w) as f32, (y * h) as f32).unwrap();
                    (f64::from(px) / w, f64::from(py) / h)
                };
                let (full, small) = (at(w, h), at(w / 4.0, h / 4.0));
                assert!(
                    (full.0 - small.0).abs() < 1e-4 && (full.1 - small.1).abs() < 1e-4,
                    "{full:?} {small:?}"
                );
            }
        }
    }

    /// Anything no editor solves is left alone, in the import and in a
    /// recipe, where the guides then render.
    #[test]
    fn broken_solutions_are_no_correction() {
        let size = (6000.0, 4000.0);
        assert!(solution(&solved(0, &listed(&SOLVED)), size, 1).is_none());
        assert!(solution(&solved(6, &listed(&SOLVED)), size, 1).is_none());
        assert!(solution(r#"<x crs:PerspectiveUpright="1"/>"#, size, 1).is_none());
        for text in [
            "",
            "1,0,0,0,1,0,0,0",
            "1,0,0,0,1,0,0,0,1,0",
            "1,0,0,0,x,0,0,0,1",
            "1,0,0,0,NaN,0,0,0,1",
            "1,0,0,0,1,0,0,0,inf",
        ] {
            assert!(solution(&solved(1, text), size, 1).is_none(), "{text}");
        }
        let lines = guide_lines(
            &segments(XMP),
            [0.0, 0.0, 6000.0, 4000.0],
            [0.0, 0.0, 6000.0, 4000.0],
            1,
            None,
        );
        let guided = crate::guided_perspective::guided_homography(&lines, 6000.0, 4000.0, false)
            .unwrap()
            .forward_h;
        for (why, matrix) in [
            ("zero", [0.0; 9]),
            ("singular", [1.0, 1.0, 0.0, 1.0, 1.0, 0.0, 0.0, 0.0, 1.0]),
            ("mirrored", [-1.0, 0.0, 1.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]),
            (
                "horizon in the photo",
                [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, -1.5, 0.0, 1.0],
            ),
            ("moved away", [1.0, 0.0, 3.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]),
            ("tiny", [0.1, 0.0, 0.45, 0.0, 0.1, 0.45, 0.0, 0.0, 1.0]),
            ("huge", [10.0, 0.0, -4.5, 0.0, 10.0, -4.5, 0.0, 0.0, 1.0]),
        ] {
            assert!(
                solution(&solved(1, &listed(&matrix)), size, 1).is_none(),
                "{why}"
            );
            let rendered = crate::guided_perspective::perspective_homography(
                Some(&matrix),
                &lines,
                6000.0,
                4000.0,
                false,
            );
            assert_eq!(rendered.unwrap().forward_h, guided, "{why}");
        }
        // The same solution at another overall factor is the same picture.
        let scaled = solution(&solved(1, &listed(&SOLVED.map(|v| v * -2.0))), size, 1).unwrap();
        let h = |m| crate::guided_perspective::imported_homography(m, 6000.0, 4000.0).unwrap();
        for (a, b) in flatten_row_major(&h(&scaled.matrix))
            .iter()
            .zip(flatten_row_major(&h(&SOLVED)))
        {
            assert!((a - b).abs() < 1e-5, "{a} {b}");
        }
    }

    /// Auto on a photo without straight lines saves the identity: nothing is
    /// warped (and resampled) for it.
    #[test]
    fn a_solution_that_changes_nothing_renders_nothing() {
        use crate::image_processing::is_geometry_identity;
        let params = |matrix: [f64; 9], enabled: bool| {
            get_geometry_params_from_json(&serde_json::json!({
                "guidedPerspective": {"enabled": enabled, "lines": [], "upright": "auto",
                    "importedMatrix": matrix}}))
        };
        let identity = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];
        assert!(is_geometry_identity(&params(identity, true)));
        assert!(!is_geometry_identity(&params(SOLVED, true)));
        assert!(is_geometry_identity(&params(SOLVED, false)));
    }

    /// Points kept before the lens correction land where the correction
    /// shows their content, in the unrotated frame whatever the photo's
    /// EXIF orientation; without a correction they stay.
    #[test]
    fn points_before_the_lens_go_through_it_in_any_orientation() {
        let barrel = GeometryParams {
            distortion: 40.0,
            ..GeometryParams::default()
        };
        for orientation in 1..=8u16 {
            let size = if orientation >= 5 {
                (400.0, 600.0)
            } else {
                (600.0, 400.0)
            };
            let warp_none =
                WarpPoints::new(&GeometryParams::default(), size.0 as u32, size.1 as u32);
            let same = through_lens(&warp_none, orientation, size);
            let (x, y) = same(0.2, 0.7).unwrap();
            assert!(
                (x - 0.2).abs() < 1e-5 && (y - 0.7).abs() < 1e-5,
                "{orientation}"
            );
            // The same content point, moved by the same radial correction:
            // as far from the centre in either orientation.
            let warp = WarpPoints::new(&barrel, size.0 as u32, size.1 as u32);
            let moved = through_lens(&warp, orientation, size);
            let (mx, my) = moved(0.1, 0.15).unwrap();
            let warp_upright = WarpPoints::new(&barrel, 600, 400);
            let upright = through_lens(&warp_upright, 1, (600.0, 400.0));
            let (ux, uy) = upright(0.1, 0.15).unwrap();
            assert!(
                (mx - ux).abs() < 1e-4 && (my - uy).abs() < 1e-4,
                "{orientation}: {mx},{my} vs {ux},{uy}"
            );
            assert!((mx - 0.1).abs() > 1e-3, "{orientation} did not move");
        }
    }

    /// B488 regression: until Lightroom's Sony aspect frame is settled,
    /// reject its guides rather than applying lines to the wrong edges.
    #[test]
    fn sony_aspect_metadata_keeps_guides_out_until_the_frame_is_settled() {
        // Synthetic metadata: 3:2 sensor, centred 16:9 in-camera frame.
        let sensor = [0, 0, 6000, 4000];
        let aspect = [0, 312, 6000, 3376];
        for extension in ["arw", "ARW", "ArW"] {
            let path = format!("synthetic.{extension}");
            assert!(skips_unsettled_aspect_frame(
                Path::new(&path),
                sensor,
                || Some(aspect)
            ));
            assert!(!skips_unsettled_aspect_frame(
                Path::new(&path),
                sensor,
                || Some(sensor)
            ));
            assert!(!skips_unsettled_aspect_frame(
                Path::new(&path),
                sensor,
                || None
            ));
        }
        // Equal dimensions with another origin still mean another frame.
        assert!(skips_unsettled_aspect_frame(
            Path::new("synthetic.arw"),
            sensor,
            || Some([12, 8, 6000, 4000])
        ));
        // Other formats keep their existing guide mapping and never read
        // Sony's old frame metadata, even when they have an aspect crop.
        assert!(!skips_unsettled_aspect_frame(
            Path::new("synthetic.raf"),
            sensor,
            || panic!("non-ARW must not read the old aspect frame")
        ));
    }

    #[test]
    fn reads_the_guides_of_guided_upright_only() {
        assert_eq!(
            segments(XMP),
            vec![[0.2, 0.1, 0.25, 0.9], [0.8, 0.1, 0.75, 0.9]]
        );
        // Element form (Lightroom's catalog through `lightroom_settings::to_xmp`
        // or a sidecar written so).
        let element = "<crs:PerspectiveUpright>5</crs:PerspectiveUpright>\
            <crs:UprightFourSegmentsCount>1</crs:UprightFourSegmentsCount>\
            <crs:UprightFourSegments_0>0.1, 0.2, 0.3, 0.4</crs:UprightFourSegments_0>";
        assert_eq!(segments(element), vec![[0.1, 0.2, 0.3, 0.4]]);
        // Other Upright modes keep no guides (Full = 2).
        assert!(
            segments(&XMP.replace(r#"PerspectiveUpright="5""#, r#"PerspectiveUpright="2""#))
                .is_empty()
        );
        assert!(segments(r#"<rdf:Description crs:Exposure2012="+0.5"/>"#).is_empty());
        // A malformed guide is skipped, the others kept.
        let broken = XMP.replace("0.800000000,0.100000000,", "0.8,x,");
        assert_eq!(segments(&broken), vec![[0.2, 0.1, 0.25, 0.9]]);
    }

    /// The lens correction of a file with non-square photosites is set
    /// up on the frame it develops in square pixels (a synthetic 2:1 DNG,
    /// DefaultScale 1, 2: 64 × 48 photosites, 96 × 64 turned).
    #[test]
    fn the_lens_of_non_square_photosites_works_on_the_stretched_frame() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("two-to-one.dng");
        std::fs::write(
            &path,
            rawtonic_rawdecode::fingerprint::synthetic::synthetic_dng_scaled([(1, 1), (2, 1)]),
        )
        .unwrap();
        let (_, orientation, size) = lens_for_file(&serde_json::json!({}), &path).unwrap();
        assert_eq!((orientation, size), (6, (96.0, 64.0)));
    }

    /// Without Lightroom's lens profile a guide keeps its place: the sensor's
    /// normalised position becomes the developed frame's (an aspect crop
    /// moves and scales it), and its kind follows its direction.
    #[test]
    fn guides_land_on_the_same_pixels_of_the_developed_frame() {
        let sensor = [0.0, 0.0, 4000.0, 3000.0];
        // A 3:2 aspect crop of the 4:3 sensor.
        let frame = [0.0, 167.0, 4000.0, 2666.0];
        let lines = guide_lines(&segments(XMP), sensor, frame, 1, None);
        assert_eq!(lines.len(), 2);
        let near = |a: f64, b: f64| (a - b).abs() < 1e-4;
        let l = &lines[0];
        assert_eq!(l.orientation, GuideOrientation::Vertical);
        assert!(
            near(l.p1.x, 0.2) && near(l.p1.y, (300.0 - 167.0) / 2666.0),
            "{l:?}"
        );
        assert!(
            near(l.p2.x, 0.25) && near(l.p2.y, (2700.0 - 167.0) / 2666.0),
            "{l:?}"
        );
        let flat = [[0.1, 0.5, 0.9, 0.52]];
        let lines = guide_lines(&flat, sensor, sensor, 1, None);
        assert_eq!(lines[0].orientation, GuideOrientation::Horizontal);
    }

    /// A photo shown turned (EXIF 6): Lightroom keeps the guide in the raw's
    /// unturned frame, Rawtonic in the photo as decoded, where a building's
    /// edge along the sensor's long side stands upright.
    #[test]
    fn guides_of_a_turned_photo_land_in_the_decoded_photo() {
        let sensor = [0.0, 0.0, 4000.0, 3000.0];
        let lines = guide_lines(&[[0.1, 0.5, 0.9, 0.52]], sensor, sensor, 6, None);
        let l = &lines[0];
        assert_eq!(l.orientation, GuideOrientation::Vertical, "{l:?}");
        let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
        assert!(near(l.p1.x, 0.5) && near(l.p1.y, 0.1), "{l:?}");
        assert!(near(l.p2.x, 0.48) && near(l.p2.y, 0.9), "{l:?}");
        // Turned the other way (EXIF 8).
        let l = &guide_lines(&[[0.1, 0.5, 0.9, 0.52]], sensor, sensor, 8, None)[0];
        assert!(near(l.p1.x, 0.5) && near(l.p1.y, 0.9), "{l:?}");
    }

    /// With the profile an end stored at its uncorrected place lands
    /// where the correction puts that point: the warp samples it back there.
    #[test]
    fn guides_follow_the_lens_correction() {
        let (w, h) = (6000u32, 4000u32);
        let recipe = serde_json::json!({
            "lensDistortionParams": {"k1": -0.08, "k2": 0.01, "k3": 0.0, "model": 1,
                "tca_vr": 1.0, "tca_vb": 1.0, "vig_k1": 0.0, "vig_k2": 0.0, "vig_k3": 0.0},
        });
        let params = get_geometry_params_from_json(&recipe);
        let warp = WarpPoints::new(&params, w, h);
        let sensor = [0.0, 0.0, f64::from(w), f64::from(h)];
        let lines = guide_lines(&[[0.1, 0.1, 0.12, 0.9]], sensor, sensor, 1, Some(&warp));
        assert_eq!(lines.len(), 1);
        for (p, (x, y)) in [(lines[0].p1, (0.1, 0.1)), (lines[0].p2, (0.12, 0.9))] {
            let (sx, sy) = warp
                .to_source((p.x * f64::from(w)) as f32, (p.y * f64::from(h)) as f32)
                .unwrap();
            assert!(
                (f64::from(sx) - x * f64::from(w)).abs() < 0.5
                    && (f64::from(sy) - y * f64::from(h)).abs() < 0.5,
                "{p:?} samples {sx} {sy}"
            );
        }
        // And the correction moved it (the test would pass without one).
        assert!((lines[0].p1.x - 0.1).abs() > 1e-3, "{:?}", lines[0].p1);
    }

    /// Measurement tool (notes: benchmark-results/guq1-2026-11-17): prints
    /// the guide lines for each `raw<TAB>xmp` line of the file `GUQ_PAIRS`
    /// as JSON (`{"<raw>": [lines]}`), with a new edit's lens correction.
    #[test]
    #[ignore]
    fn print_lightroom_guides() {
        let Ok(pairs) = std::env::var("GUQ_PAIRS") else {
            return;
        };
        if let Ok(dir) = std::env::var("RAWTONIC_LENSFUN_DB") {
            let db = crate::lens_correction::load_lensfun_dir(Path::new(&dir));
            crate::lens_correction::set_global_lens_db(std::sync::Arc::new(db));
        }
        let mut out = serde_json::Map::new();
        for line in std::fs::read_to_string(pairs).unwrap().lines() {
            let Some((raw, xmp)) = line.split_once('\t') else {
                continue;
            };
            let xmp = std::fs::read_to_string(xmp).unwrap();
            let profile = xmp.contains(r#"crs:LensProfileEnable="1""#);
            let lines = lines_for_file(&xmp, Path::new(raw), &serde_json::json!({}), profile);
            let source = rawler::rawsource::RawSource::new(Path::new(raw)).unwrap();
            let rects = rawtonic_rawdecode::source_frame::frame_and_sensor(
                &source,
                rawtonic_rawdecode::source_frame::VERSION,
            )
            .map(|(frame, sensor)| (frame.rect, sensor));
            out.insert(
                raw.to_string(),
                serde_json::json!({"lines": lines, "frame_sensor": rects}),
            );
        }
        println!("GUQ_LINES {}", Value::Object(out));
    }
}
