//! A zoom animation the native display draws by itself.
//!
//! The webview sends where a click zoom ends and how long it takes; the
//! display places the photograph for each refresh of the screen in between.
//! Placed by the webview, each frame waited for its animation timer (60 Hz
//! in WebKit, also on a 120 Hz screen), its React render and a round trip,
//! so frames came 5 to 25 ms apart (ZOOMEND1).

use std::time::{Duration, Instant};

use crate::gpu_processing::DisplayGeometry;

/// A zoom from one placement to another.
#[derive(Clone, Debug)]
pub struct ZoomMotion {
    from: DisplayGeometry,
    to: DisplayGeometry,
    started: Instant,
    duration: Duration,
    /// The viewer's area when the zoom ends at fit
    /// (`WgpuDisplay::viewport`), which holds only once it is there.
    pub viewport: Option<[f32; 4]>,
    /// The photograph's width on screen from which its pixels are drawn
    /// sharp-edged (`drawsSharpPixels` in the webview).
    sharp_width: f32,
}

impl ZoomMotion {
    pub fn new(
        from: DisplayGeometry,
        to: DisplayGeometry,
        started: Instant,
        duration: Duration,
        viewport: Option<[f32; 4]>,
        sharp_width: f32,
    ) -> Self {
        Self {
            from,
            to,
            started,
            duration,
            viewport,
            sharp_width,
        }
    }

    pub fn end(&self) -> Instant {
        self.started + self.duration
    }

    /// Whether the photograph's pixels are drawn sharp-edged at `geometry`
    /// of this zoom (never at fit).
    pub fn draws_sharp_pixels(&self, geometry: &DisplayGeometry) -> bool {
        let at_fit = self.viewport.is_some() && geometry.rect == self.to.rect;
        geometry.rect[2] >= self.sharp_width - 1.0 && !at_fit
    }

    /// The placement at `now`, and whether the zoom has ended there. The
    /// same path as the webview's own frames take (`animateTransform` and
    /// `interpolateZoomTransform`): the magnification eases out by a fixed
    /// factor per step, and the position follows it, which keeps the point
    /// under the pointer in place on every frame.
    pub fn at(&self, now: Instant) -> (DisplayGeometry, bool) {
        let elapsed = now.saturating_duration_since(self.started);
        if elapsed >= self.duration {
            return (self.to, true);
        }
        let progress = elapsed.as_secs_f64() / self.duration.as_secs_f64();
        let eased = 1.0 - (1.0 - progress).powi(3);
        let between = |from: [f32; 4], to: [f32; 4]| zoomed_rect(from, to, eased);
        let geometry = DisplayGeometry {
            rect: between(self.from.rect, self.to.rect),
            crop_rect: between(self.from.crop_rect, self.to.crop_rect),
            ..self.to
        };
        (geometry, false)
    }
}

fn zoomed_rect(from: [f32; 4], to: [f32; 4], eased: f64) -> [f32; 4] {
    let (from, to) = (from.map(f64::from), to.map(f64::from));
    let grows = to[2] - from[2];
    // How far the size is along; without a change of size, the time.
    let along = if from[2] > 0.0 && to[2] > 0.0 && grows.abs() > 1e-6 {
        (from[2] * (to[2] / from[2]).powf(eased) - from[2]) / grows
    } else {
        eased
    };
    std::array::from_fn(|i| (from[i] + (to[i] - from[i]) * along) as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn geometry(rect: [f32; 4]) -> DisplayGeometry {
        DisplayGeometry {
            rect,
            crop_rect: rect,
            crop_rotation: 0.0,
            crop_selection: None,
        }
    }

    const FIT: [f32; 4] = [746.65, 160.0, 2066.7, 1382.0];
    const FULL: [f32; 4] = [-28.81, -400.78, 3936.0, 2632.0];

    fn motion(from: [f32; 4], to: [f32; 4]) -> (ZoomMotion, Instant) {
        let start = Instant::now();
        let length = Duration::from_millis(250);
        let (from, to) = (geometry(from), geometry(to));
        (
            ZoomMotion::new(from, to, start, length, None, f32::MAX),
            start,
        )
    }

    #[test]
    fn a_zoom_starts_and_ends_at_its_placements() {
        let (motion, start) = motion(FIT, FULL);
        let (first, ended) = motion.at(start);
        assert!(!ended);
        for (a, b) in first.rect.iter().zip(FIT) {
            assert!((a - b).abs() < 1e-3, "{a} {b}");
        }
        let (last, ended) = motion.at(start + Duration::from_millis(250));
        assert!(ended);
        assert_eq!(last.rect, FULL);
        // No jump into the end: the frame a 120 Hz refresh before it lies
        // within a device pixel.
        let (before, _) = motion.at(start + Duration::from_micros(241_600));
        for (a, b) in before.rect.iter().zip(FULL) {
            assert!((a - b).abs() < 1.0, "{a} {b}");
        }
    }

    #[test]
    fn a_zoom_keeps_the_point_under_the_pointer_and_never_turns_back() {
        for (from, to) in [(FIT, FULL), (FULL, FIT)] {
            let (motion, start) = motion(from, to);
            // The screen point both placements show the same detail at.
            let anchor: [f32; 2] = std::array::from_fn(|i| {
                let share = (from[i] - to[i]) / (to[i + 2] - from[i + 2]);
                from[i] + share * from[i + 2]
            });
            let share: [f32; 2] = std::array::from_fn(|i| (anchor[i] - from[i]) / from[i + 2]);
            let mut width = from[2];
            for step in 1..=30 {
                let (now, _) = motion.at(start + Duration::from_micros(8333 * step));
                for i in 0..2 {
                    let at = now.rect[i] + share[i] * now.rect[i + 2];
                    assert!((at - anchor[i]).abs() < 0.01, "step {step}: {at}");
                }
                assert!((now.rect[2] - width) * (to[2] - from[2]) >= 0.0);
                width = now.rect[2];
            }
        }
    }
}
