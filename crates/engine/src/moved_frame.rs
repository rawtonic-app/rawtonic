//! While a perspective slider is dragged, the last developed frame is drawn
//! where the slider's newest value puts it, until the exact frame of that
//! value is developed (GEOWARP1). What is shown always stands at the newest
//! value asked for: an exact frame that comes late is moved on to it too.
use crate::image_processing::{self as ip, GeometryParams};
use nalgebra::Matrix3;
use rawtonic_recipe::{StoredRef, detail, effects, geometry, masks};
use serde_json::Value;

/// How a frame of the Crop panel was warped and oriented.
#[derive(Clone, Debug, PartialEq)]
pub struct FrameGeometry {
    params: GeometryParams,
    orientation_steps: u8,
    flip: [bool; 2],
}

/// What the exact frame shows outside the photograph.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Outside {
    /// The photograph's nearest edge pixels (a warp with lateral CA).
    Edge,
    Black,
}

/// A frame moved to another perspective, in the frame's own 0–1 positions.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Moved {
    /// From a position on screen to the photograph before its perspective.
    pub to_photo: [[f32; 3]; 3],
    /// From there to the frame that is drawn.
    pub to_frame: [[f32; 3]; 3],
    /// None: a lens correction bends the photograph's edges.
    pub outside: Option<Outside>,
}

/// Whether everything the recipe draws moves with the photograph. Effects
/// placed in the frame, and masks or retouches that do not say in which
/// warp they were made, stay where they are while the photograph moves.
fn moves_with_photo(adjustments: &Value) -> bool {
    let stored = StoredRef::new(adjustments);
    let fixed = [
        effects::VIGNETTE_AMOUNT,
        effects::GRAIN_AMOUNT,
        effects::FLARE_AMOUNT,
        detail::CHROMATIC_ABERRATION_RED_CYAN,
        detail::CHROMATIC_ABERRATION_BLUE_YELLOW,
    ];
    let drawn = |container: &Value| {
        list(container, masks::SUB_MASKS.name()).all(|sub| {
            let p = &sub[masks::PARAMETERS.name()];
            let framed = |shape: &Value| shape["frame"]["warp"].is_object();
            let placed = match sub[masks::TYPE.name()].as_str().unwrap_or_default() {
                "radial" | "linear" => framed(p),
                kind if kind.starts_with("ai-") => p[masks::WARP.name()].is_object(),
                _ => true,
            };
            placed && list(p, masks::LINES.name()).all(framed)
        })
    };
    fixed.iter().all(|key| stored.get_or_default(key) == 0.0)
        && !crate::lens_blur::may_apply(adjustments)
        && list(adjustments, "relightLights").next().is_none()
        && list(adjustments, "spots").all(|spot| {
            spot["frame"]["warp"].is_object()
                && spot.get(crate::lightroom_retouch::PENDING).is_none()
        })
        && list(adjustments, "aiPatches").all(drawn)
        && list(adjustments, masks::MASKS.name()).all(|layer| {
            drawn(layer)
                && StoredRef::new(&layer["adjustments"]).get_or_default(&effects::FLARE_AMOUNT)
                    == 0.0
        })
}

fn list<'a>(value: &'a Value, key: &str) -> std::slice::Iter<'a, Value> {
    value[key]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
}

impl FrameGeometry {
    /// None: a frame of this recipe cannot stand for another perspective.
    pub fn of(adjustments: &Value) -> Option<Self> {
        let geometry = geometry::resolve(StoredRef::new(adjustments));
        moves_with_photo(adjustments).then(|| Self {
            params: ip::get_geometry_params_from_json(adjustments),
            orientation_steps: geometry.orientation_steps.get() as u8 % 4,
            flip: [geometry.flip_horizontal, geometry.flip_vertical],
        })
    }

    /// What of the warp the perspective sliders do not change.
    fn without_sliders(&self) -> Self {
        let mut rest = self.clone();
        let p = &mut rest.params;
        (p.vertical, p.horizontal, p.rotate) = (0.0, 0.0, 0.0);
        (p.aspect, p.scale, p.x_offset, p.y_offset) = (0.0, 100.0, 0.0, 0.0);
        rest
    }

    /// This frame of a photograph of `size` (before its orientation) drawn
    /// where `newest` puts it. None: it stands there already, or more than
    /// the perspective sliders changed.
    pub fn moved_to(&self, newest: &Self, size: (u32, u32), outside: Outside) -> Option<Moved> {
        if self == newest || self.without_sliders() != newest.without_sliders() {
            return None;
        }
        let (w, h) = (f64::from(size.0), f64::from(size.1));
        // 0–1 positions to the warp's pixels about the frame's centre: pixel
        // x covers x to x + 1, its position is x (`WarpKernel::positions`).
        let pixels = Matrix3::new(
            w,
            0.0,
            -0.5 - w / 2.0,
            0.0,
            h,
            -0.5 - h / 2.0,
            0.0,
            0.0,
            1.0,
        );
        let perspective =
            |g: &Self| Matrix3::from_fn(|r, c| ip::perspective(&g.params, w, h)[r][c]);
        let oriented = self.orientation();
        let from_pixels = pixels.try_inverse()?;
        let to_photo =
            from_pixels * perspective(newest).try_inverse()? * pixels * oriented.try_inverse()?;
        let to_frame = oriented * from_pixels * perspective(self) * pixels;
        let p = &self.params;
        let bent = ip::corrects_lens_distortion(p) || p.distortion.abs() > 1e-5;
        let rows =
            |m: Matrix3<f64>| std::array::from_fn(|r| std::array::from_fn(|c| m[(r, c)] as f32));
        Some(Moved {
            to_photo: rows(to_photo),
            to_frame: rows(to_frame),
            outside: (!bent).then_some(outside),
        })
    }

    fn sliders(&self) -> [f32; 3] {
        let p = &self.params;
        [p.vertical, p.horizontal, p.rotate]
    }

    /// The quarter turns, then the flips, on 0–1 positions
    /// (`apply_coarse_rotation`, `apply_flip`).
    fn orientation(&self) -> Matrix3<f64> {
        let turn = match self.orientation_steps {
            1 => Matrix3::new(0.0, -1.0, 1.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0),
            2 => Matrix3::new(-1.0, 0.0, 1.0, 0.0, -1.0, 1.0, 0.0, 0.0, 1.0),
            3 => Matrix3::new(0.0, 1.0, 0.0, -1.0, 0.0, 1.0, 0.0, 0.0, 1.0),
            _ => Matrix3::identity(),
        };
        let axis = |flip: bool| if flip { (-1.0, 1.0) } else { (1.0, 0.0) };
        let ((x, x0), (y, y0)) = (axis(self.flip[0]), axis(self.flip[1]));
        Matrix3::new(x, 0.0, x0, 0.0, y, y0, 0.0, 0.0, 1.0) * turn
    }
}

/// A developed frame of the Crop panel.
#[derive(Clone, Debug)]
pub struct DevelopedFrame {
    pub path: String,
    /// None: it is never moved.
    pub geometry: Option<FrameGeometry>,
    /// The photograph's size before its orientation.
    pub size: (u32, u32),
    pub outside: Outside,
    /// Not a frame of a drag.
    pub settled: bool,
}

/// Which frame is shown and which value of the sliders it has to stand at.
#[derive(Debug, Default)]
pub struct Following {
    frame: Option<DevelopedFrame>,
    /// From a drag's first request until the settled frame is there.
    asked: Option<(String, FrameGeometry)>,
    newest: u64,
}

impl Following {
    pub const fn new() -> Self {
        Self {
            frame: None,
            asked: None,
            newest: 0,
        }
    }

    /// The editor asks for a frame of the photograph `path`. The release
    /// goes on with the drag: a drag's frame that is still on its way must
    /// not show its own, older value. Whether the drag has moved on.
    pub fn ask(
        &mut self,
        path: &str,
        sequence: Option<u64>,
        dragging: bool,
        geometry: impl FnOnce() -> Option<FrameGeometry>,
    ) -> bool {
        let sequence = sequence.unwrap_or(self.newest);
        if sequence < self.newest || !(dragging || self.asked.is_some()) {
            return false;
        }
        self.newest = sequence;
        self.asked = geometry().map(|geometry| (path.to_string(), geometry));
        self.asked.is_some()
    }

    /// `frame` is on the display from now on (None: another kind of frame).
    pub fn bind(&mut self, frame: Option<DevelopedFrame>) {
        self.frame = frame;
        if let (Some(frame), Some((path, asked))) = (&self.frame, &self.asked)
            && (*path != frame.path || frame.settled && frame.geometry.as_ref() == Some(asked))
        {
            self.asked = None;
        }
    }

    /// The photograph is left.
    pub fn stop(&mut self) {
        self.asked = None;
    }

    /// Where the frame shown is drawn (None: as it was developed).
    pub fn moved(&self) -> Option<Moved> {
        let frame = self.frame.as_ref()?;
        let (path, asked) = self.asked.as_ref()?;
        let geometry = frame.geometry.as_ref().filter(|_| *path == frame.path)?;
        geometry.moved_to(asked, frame.size, frame.outside)
    }

    /// Vertical, Horizontal and Rotate of the frame, for the profiling log.
    pub fn frame_sliders(&self) -> Option<[f32; 3]> {
        Some(self.frame.as_ref()?.geometry.as_ref()?.sliders())
    }

    /// The same as shown on screen.
    pub fn shown_sliders(&self) -> Option<[f32; 3]> {
        match (&self.asked, self.moved()) {
            (Some((_, asked)), Some(_)) => Some(asked.sliders()),
            _ => self.frame_sliders(),
        }
    }
}

#[cfg(test)]
#[path = "moved_frame_tests.rs"]
mod tests;
