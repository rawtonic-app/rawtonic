//! A native frame's existing asynchronous scope counters can reveal a bad
//! display variant even when the driver reported success. Never wait for
//! those counters on the render thread. A thumbnail already has CPU pixels.
use super::*;
use serde_json::Value;
use std::cell::Cell;
use std::collections::HashMap;

fn jumped(before: f64, now: f64) -> bool {
    now >= 0.20 && now - before >= 0.15
}

struct Frame {
    path: String,
    recipe: Arc<Value>,
    exposure: f32,
    features: usize,
    // Normalised bounds. A settled native region includes a pan margin
    // around the drag's visible rectangle and may use a different scale.
    region: Option<[f64; 4]>,
}

impl Frame {
    fn new(path: &str, recipe: Arc<Value>, adjustments: &AllAdjustments) -> Self {
        Self {
            path: path.into(),
            recipe,
            exposure: adjustments.global.exposure,
            features: preview_features(adjustments),
            region: None,
        }
    }

    // Compare only on a jump. A change to any other control (including
    // Blacks, a curve, a layer or the crop) could explain the new shadows.
    fn comparable(&self, old: &Self) -> bool {
        if self.path != old.path || self.exposure < old.exposure {
            return false;
        }
        let contains =
            |a: [f64; 4], b: [f64; 4]| a[0] <= b[0] && a[1] <= b[1] && a[2] >= b[2] && a[3] >= b[3];
        match (self.region, old.region) {
            (None, None) => {}
            (Some(a), Some(b)) if contains(a, b) || contains(b, a) => {}
            _ => return false,
        }
        let (Some(a), Some(b)) = (self.recipe.as_object(), old.recipe.as_object()) else {
            return false;
        };
        // Develop adds these two view flags to the saved recipe. Neither
        // overlay goes into the scope counters or the thumbnail.
        let edit = |(key, _): &(&String, &Value)| {
            !matches!(key.as_str(), "exposure" | "showClipping" | "colorRangeShow")
        };
        a.iter().filter(edit).eq(b.iter().filter(edit))
    }
}

#[derive(Clone, Copy)]
enum Decision {
    Checking { before: f64, suspect: f64 },
    General,
}

#[derive(Default)]
struct Watch {
    // Key by requested feature set, even when a precompiled superset
    // served the request. The exact pipeline can change during startup.
    decisions: HashMap<String, HashMap<usize, Decision>>,
    last: Option<(Frame, f64)>,
    thumbnail: Option<(Frame, f64)>,
    generation: u64,
}

impl Watch {
    fn decision(&self, frame: &Frame) -> Option<Decision> {
        self.decisions
            .get(&frame.path)?
            .get(&frame.features)
            .copied()
    }

    fn set(&mut self, frame: &Frame, decision: Decision) {
        self.decisions
            .entry(frame.path.clone())
            .or_default()
            .insert(frame.features, decision);
    }

    fn general(&self, frame: &Frame) -> bool {
        self.decision(frame).is_some()
    }

    fn suspect(&self, frame: &Frame, now: f64, thumbnail: bool) -> Option<f64> {
        // Prefer the thumbnail's own baseline. After both shaders agreed
        // on a dark result, an earlier bright display can still be in flight.
        if thumbnail
            && jumped(0., now)
            && let Some((old, before)) = &self.thumbnail
            && frame.comparable(old)
        {
            return jumped(*before, now).then_some(*before);
        }
        let (old, before) = self.last.as_ref()?;
        (jumped(*before, now) && frame.comparable(old)).then_some(*before)
    }

    fn resolved(&mut self, frame: &Frame, before: f64, suspect: f64, now: f64, kind: &str) {
        let normal = !jumped(before, now);
        log::info!(
            "Preview frame check: {kind} variant {:#x}, luma code 0 {:.0}% -> {:.0}%, general retry {:.0}%, normal={normal}",
            frame.features,
            before * 100.,
            suspect * 100.,
            now * 100.
        );
        if normal {
            self.set(frame, Decision::General);
        } else if let Some(decisions) = self.decisions.get_mut(&frame.path) {
            // A curve can make a higher exposure darker. Trust the
            // general result and leave future jumps eligible for recovery.
            decisions.remove(&frame.features);
        }
    }

    fn observe(
        &mut self,
        frame: Frame,
        generation: u64,
        specialised: bool,
        forced: bool,
        now: f64,
    ) -> bool {
        if generation <= self.generation {
            return false;
        }
        self.generation = generation;
        if let Some(Decision::Checking { before, suspect }) = self.decision(&frame) {
            // A specialised frame already in flight isn't the retry. Keep
            // the good baseline until a forced frame reaches the counters.
            if !forced {
                return specialised && self.suspect(&frame, now, false).is_some();
            }
            // A different edit can supersede the retry. Its pixels are
            // no evidence against the general shader.
            if self
                .last
                .as_ref()
                .is_some_and(|(old, _)| frame.comparable(old))
            {
                self.resolved(&frame, before, suspect, now, "display");
            } else if let Some(decisions) = self.decisions.get_mut(&frame.path) {
                decisions.remove(&frame.features);
            }
        } else if specialised && let Some(before) = self.suspect(&frame, now, false) {
            // The thumbnail may already have confirmed this variant
            // while the bad display frame was on its way to us.
            if matches!(self.decision(&frame), Some(Decision::General)) {
                return true;
            }
            self.set(
                &frame,
                Decision::Checking {
                    before,
                    suspect: now,
                },
            );
            return true;
        }
        self.last = Some((frame, now));
        false
    }
}

type Retry = Box<dyn FnOnce() + Send>;

pub(super) struct Observation {
    recovery: Arc<PreviewRecovery>,
    frame: Frame,
    generation: u64,
    specialised: bool,
    forced: bool,
    retry: Retry,
}

impl Observation {
    pub(super) fn region(&mut self, roi: Roi, width: u32, height: u32) {
        self.frame.region = Some([
            f64::from(roi.x) / f64::from(width),
            f64::from(roi.y) / f64::from(height),
            f64::from(roi.x + roi.width) / f64::from(width),
            f64::from(roi.y + roi.height) / f64::from(height),
        ]);
    }

    pub(super) fn finish(self, luma: &[u32; 256]) {
        let total: u64 = luma.iter().map(|&n| u64::from(n)).sum();
        if total == 0 {
            return;
        }
        let now = f64::from(luma[0]) / total as f64;
        let retry = self.recovery.watch().observe(
            self.frame,
            self.generation,
            self.specialised,
            self.forced,
            now,
        );
        if retry {
            (self.retry)();
        }
    }
}

/// One render's selection, never shared with an export or another render.
pub struct PreviewCheck {
    pub(super) general: bool,
    pub(super) specialised: Cell<bool>,
    observation: Cell<Option<Observation>>,
    #[cfg(test)]
    pub(super) inject: Cell<bool>,
}

impl PreviewCheck {
    pub(super) fn observation(&self, crop_edit: bool) -> Option<Observation> {
        // Crop mode shows the uncropped source. Its counts describe
        // neither the saved thumbnail nor the frame on leaving Crop.
        if crop_edit {
            return None;
        }
        let mut observation = self.observation.take()?;
        observation.specialised = self.specialised.get();
        Some(observation)
    }

    fn new(general: bool) -> Self {
        Self {
            general,
            specialised: Cell::new(false),
            observation: Cell::new(None),
            #[cfg(test)]
            inject: Cell::new(false),
        }
    }
}

impl std::fmt::Debug for PreviewCheck {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreviewCheck")
            .field("general", &self.general)
            .finish()
    }
}

impl PartialEq for PreviewCheck {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}
impl Eq for PreviewCheck {}

/// Session state survives processor replacement and switching photos.
#[derive(Default)]
pub struct PreviewRecovery(Mutex<Watch>);

impl PreviewRecovery {
    fn watch(&self) -> std::sync::MutexGuard<'_, Watch> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn display(
        self: &Arc<Self>,
        path: &str,
        recipe: Arc<Value>,
        adjustments: &AllAdjustments,
        generation: Option<u64>,
        retry: impl FnOnce() + Send + 'static,
    ) -> PreviewCheck {
        // Option-drag overlays need their dedicated display pipeline.
        // Never substitute the general shader or use their counts as a baseline.
        if uses_view_variant(adjustments.global.show_clipping)
            || (generation.is_none() && !self.watch().decisions.contains_key(path))
        {
            return PreviewCheck::new(false);
        }
        let frame = Frame::new(path, recipe, adjustments);
        let general = self.watch().general(&frame);
        let check = PreviewCheck::new(general);
        if let Some(generation) = generation {
            check.observation.set(Some(Observation {
                recovery: self.clone(),
                frame,
                generation,
                specialised: false,
                forced: general,
                retry: Box::new(retry),
            }));
        }
        check
    }

    /// Check before encoding or publishing. No GPU readback beyond the
    /// thumbnail's own. A dark general render is a valid result too.
    pub fn thumbnail(
        &self,
        path: &str,
        recipe: Arc<Value>,
        adjustments: &AllAdjustments,
        mut render: impl FnMut(&PreviewCheck) -> Result<DynamicImage, String>,
    ) -> Result<DynamicImage, String> {
        let frame = Frame::new(path, recipe, adjustments);
        let check = PreviewCheck::new(self.watch().general(&frame));
        let mut image = render(&check)?;
        let mut now = black_share(&image)?;
        let mut watch = self.watch();
        if check.specialised.get()
            && let Some(before) = watch.suspect(&frame, now, true)
        {
            drop(watch);
            image = render(&PreviewCheck::new(true))?;
            let retry = black_share(&image)?;
            watch = self.watch();
            // A concurrent display retry owns its own verdict and log.
            if watch.decision(&frame).is_none() {
                watch.resolved(&frame, before, now, retry, "thumbnail");
            }
            now = retry;
        }
        watch.thumbnail = Some((frame, now));
        Ok(image)
    }
}

fn black_share(image: &DynamicImage) -> Result<f64, String> {
    let pixels = image
        .as_rgba8()
        .ok_or("Expected an RGBA thumbnail")?
        .as_raw();
    // A bounded sample of the CPU result. Use an odd stride to span
    // successive 8 x 4 blocks even for power-of-two thumbnail sizes.
    let stride = ((pixels.len() / 4 / 4096) | 1) * 4;
    let samples = pixels.chunks(stride);
    let count = samples.len();
    if count == 0 {
        return Err("Empty thumbnail".into());
    }
    let black = samples
        .filter(|p| 54 * u32::from(p[0]) + 183 * u32::from(p[1]) + 19 * u32::from(p[2]) < 128)
        .count();
    Ok(black as f64 / count as f64)
}

#[cfg(test)]
pub(super) fn inject_blocks(
    queue: &wgpu::Queue,
    targets: Option<&DisplayTargets>,
    rendered: &mut [RenderedPixels],
    width: u32,
    height: u32,
) {
    let blocks: Vec<u8> = (0..width * height)
        .flat_map(|i| {
            if ((i % width) / 8 + (i / width) / 4).is_multiple_of(20) {
                [190, 50, 100, 255]
            } else {
                [0, 0, 0, 255]
            }
        })
        .collect();
    if let Some(targets) = targets {
        for texture in [&targets.working_texture, &targets.analytics_texture] {
            queue.write_texture(
                texture.as_image_copy(),
                &blocks,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(width * 4),
                    rows_per_image: Some(height),
                },
                texture.size(),
            );
        }
    } else if let RenderedPixels::U8(bytes) = &mut rendered[0] {
        bytes.copy_from_slice(&blocks);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn frame(path: &str, recipe: Value) -> Frame {
        Frame {
            path: path.into(),
            exposure: recipe["exposure"].as_f64().unwrap_or_default() as f32,
            recipe: Arc::new(recipe),
            features: 7,
            region: None,
        }
    }

    #[test]
    fn dark_edits_and_different_photos_never_retry() {
        for recipe in [
            json!({"exposure": -5}),
            json!({"blacks": -100}),
            json!({"exposure": 2, "blacks": -10}),
            json!({"masks":[{"exposure":-5}]}),
        ] {
            let mut watch = Watch::default();
            assert!(!watch.observe(frame("a", json!({})), 1, true, false, 0.04));
            assert!(!watch.observe(frame("a", recipe), 2, true, false, 0.95));
            assert!(watch.decisions.is_empty());
        }
        let mut watch = Watch::default();
        let a = || frame("a", json!({}));
        assert!(!watch.observe(a(), 1, true, false, 0.0));
        assert!(!watch.observe(a(), 2, true, false, 0.19));
        assert!(!watch.observe(a(), 3, true, false, 0.29));
        assert!(!watch.observe(frame("b", json!({})), 4, true, false, 0.95));
        assert!(!watch.observe(a(), 5, true, false, 0.04));
        assert!(!watch.observe(a(), 6, false, false, 0.95));
        assert!(watch.decisions.is_empty());
    }

    #[test]
    fn retry_once_and_only_keep_a_confirmed_fallback() {
        for normal in [true, false] {
            let mut watch = Watch::default();
            let a = || frame("a", json!({"exposure": 2}));
            assert!(!watch.observe(frame("a", json!({})), 1, true, false, 0.04));
            assert!(watch.observe(a(), 2, true, false, 0.95));
            assert!(watch.general(&a()));
            assert!(!watch.observe(a(), 1, true, false, 0.0));
            assert!(!watch.observe(a(), 3, false, true, if normal { 0.03 } else { 0.95 }));
            assert!(!watch.observe(a(), 4, !normal, normal, 0.95));
            if !normal {
                assert!(watch.decision(&a()).is_none());
            }
            assert!(!watch.general(&frame("b", json!({}))));
            let mut other = a();
            other.features += 1;
            assert!(!watch.general(&other));
            assert_eq!(watch.general(&a()), normal);
        }
    }

    #[test]
    fn the_uncropped_view_cannot_make_a_dark_crop_look_corrupt() {
        let recovery = Arc::new(PreviewRecovery::default());
        let recipe = Arc::new(json!({"crop": {"x":0, "y":0, "width":64, "height":48}}));
        let settings = preview_tests::get_all_adjustments_from_json(&recipe, true, Some(3));
        let display = |generation, crop_edit, black| {
            let check = recovery.display("a", recipe.clone(), &settings, Some(generation), || {
                panic!("a change of framing must not trigger a retry")
            });
            check.specialised.set(true);
            if let Some(observation) = check.observation(crop_edit) {
                let mut counts = [0; 256];
                counts[0] = black;
                counts[128] = 100 - black;
                observation.finish(&counts);
            }
        };
        display(1, true, 4);
        recovery
            .thumbnail("a", recipe.clone(), &settings, |check| {
                assert!(!check.general, "the saved crop is genuinely dark");
                check.specialised.set(true);
                Ok(DynamicImage::new_rgba8(64, 48))
            })
            .unwrap();
        display(2, false, 100);
        assert!(recovery.watch().decisions.is_empty());
    }

    #[test]
    fn a_save_before_the_display_counts_does_not_leave_the_bad_frame_on_screen() {
        let mut watch = Watch::default();
        let display = |ev| {
            frame(
                "a",
                json!({"exposure":ev, "showClipping":0, "colorRangeShow":""}),
            )
        };
        assert!(!watch.observe(display(0), 1, true, false, 0.04));
        watch.thumbnail = Some((frame("a", json!({"blacks":-100})), 0.95));
        let saved = frame("a", json!({"exposure":2}));
        assert_eq!(watch.suspect(&saved, 0.95, true), Some(0.04));
        watch.resolved(&saved, 0.04, 0.95, 0.03, "thumbnail");
        assert!(watch.observe(display(2), 2, true, false, 0.95));
        assert!(!watch.observe(display(2), 3, false, true, 0.03));
        assert!(watch.general(&display(2)));
    }

    #[test]
    fn a_dark_edit_superseding_the_retry_cannot_decide_its_outcome() {
        let mut watch = Watch::default();
        let a = |ev| frame("a", json!({"exposure":ev}));
        assert!(!watch.observe(a(0), 1, true, false, 0.04));
        assert!(watch.observe(a(2), 2, true, false, 0.95));
        assert!(!watch.observe(a(-5), 3, false, true, 0.98));
        assert!(watch.decision(&a(0)).is_none());
    }

    #[test]
    fn a_pan_or_a_thumbnail_cannot_use_a_different_regions_counts() {
        let mut a = frame("a", json!({}));
        let mut b = frame("a", json!({}));
        a.region = Some([0., 0., 0.4, 0.4]);
        assert!(!a.comparable(&b) && !b.comparable(&a));
        b.region = Some([0.1, 0., 0.5, 0.4]);
        assert!(!a.comparable(&b));
    }

    #[test]
    #[ignore = "native GPU, visible region readback without whole-photo scopes"]
    fn black_blocks_in_drag_and_settled_native_regions_retry_once() {
        use std::sync::mpsc;
        let context = GpuContext::headless().unwrap();
        let (width, height) = (960, 640);
        let photo = DynamicImage::ImageRgba32F(ImageBuffer::from_pixel(
            width,
            height,
            Rgba([0.1, 0.2, 0.3, 1.]),
        ));
        let slot = ProcessorSlot::new(None);
        let cache = Mutex::new(None);
        let drag = Roi {
            x: 240,
            y: 160,
            width: 320,
            height: 240,
        };
        let settled = Roi {
            x: 200,
            y: 130,
            width: 400,
            height: 300,
        };
        for (baseline, affected) in [(settled, drag), (drag, settled)] {
            let recovery = Arc::new(PreviewRecovery::default());
            let render = |generation, roi, ev, inject| {
                let recipe = Arc::new(json!({"exposure":ev}));
                let mut adjustments =
                    preview_tests::get_all_adjustments_from_json(&recipe, true, Some(3));
                adjustments.photo_placement = Some(crate::image_processing::PhotoPlacement {
                    photo_width: width,
                    photo_height: height,
                    x: 0,
                    y: 0,
                });
                let (tx, rx) = mpsc::channel();
                let check = recovery.display(
                    "region.raw",
                    recipe,
                    &adjustments,
                    Some(generation),
                    move || {
                        tx.send(()).unwrap();
                    },
                );
                check.inject.set(inject);
                process_and_get_dynamic_image_inner(
                    &context,
                    &slot,
                    &cache,
                    RenderSource::Image {
                        image: &photo,
                        transform_hash: 1,
                    },
                    RenderRequest {
                        adjustments,
                        mask_bitmaps: &[],
                        lut: None,
                        roi: Some(roi),
                    },
                    "apply_adjustments",
                    RenderOutputPrecision::EightBit,
                    true,
                    None,
                    None,
                    ReadbackShader::Checked(&check),
                )
                .unwrap();
                let general = check.general;
                drop(check);
                // The observation owns the only sender until it completes.
                let retry = match rx.recv_timeout(std::time::Duration::from_secs(30)) {
                    Ok(()) => true,
                    Err(mpsc::RecvTimeoutError::Disconnected) => false,
                    Err(e) => panic!("region readback: {e}"),
                };
                assert_eq!(recovery.watch().generation, generation);
                (general, retry)
            };
            assert_eq!(render(1, baseline, 0., false), (false, false));
            preview_tests::prepare_preview_pipeline(
                &slot.lock().unwrap().as_ref().unwrap().processor,
                preview_features(&preview_tests::get_all_adjustments_from_json(
                    &json!({"exposure": 2}),
                    true,
                    Some(3),
                )),
            );
            assert_eq!(render(2, affected, 2., true), (false, true));
            assert_eq!(render(3, affected, 2., true), (true, false));
            let texture = slot
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .processor
                .test_working_texture();
            assert_eq!(
                (texture.width(), texture.height()),
                (affected.width, affected.height)
            );
            let pixels = read_texture_data_roi(
                &context.device,
                &context.queue,
                &texture,
                wgpu::Origin3d::ZERO,
                texture.size(),
                4,
            )
            .unwrap();
            assert!(
                pixels
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .all(|p| p[0] > 0 && p[1] > 0 && p[2] > 0)
            );
            assert_eq!(render(4, affected, 2.1, true), (true, false));
        }
    }

    #[test]
    fn recovery_leaves_option_drag_tool_views_on_their_own_pipeline() {
        let recovery = Arc::new(PreviewRecovery::default());
        let recipe = Arc::new(json!({}));
        let mut settings = preview_tests::get_all_adjustments_from_json(&recipe, true, Some(3));
        recovery.watch().set(
            &Frame::new("a", recipe.clone(), &settings),
            Decision::General,
        );
        for view in [
            SHARPEN_VIEW_MASK,
            crate::image_processing::CLIPPING_VIEW_HIGHLIGHTS,
        ] {
            settings.global.show_clipping = view;
            let check = recovery.display("a", recipe.clone(), &settings, Some(1), || panic!());
            assert!(!check.general);
            assert!(check.observation(false).is_none());
        }
        settings.global.show_clipping = 0;
        assert!(
            recovery
                .display("a", recipe, &settings, None, || panic!())
                .general
        );
    }

    #[test]
    fn a_dark_thumbnail_is_saved_when_both_pipelines_agree() {
        let recovery = PreviewRecovery::default();
        let recipe = Arc::new(json!({}));
        let settings = preview_tests::get_all_adjustments_from_json(&recipe, true, Some(3));
        let calls = Cell::new(0);
        let render = |dark| {
            recovery.thumbnail("a", recipe.clone(), &settings, |check| {
                calls.set(calls.get() + 1);
                check.specialised.set(!check.general);
                Ok(DynamicImage::ImageRgba8(ImageBuffer::from_pixel(
                    64,
                    48,
                    Rgba([if dark { 0 } else { 128 }; 4]),
                )))
            })
        };
        render(false).unwrap();
        assert_eq!(black_share(&render(true).unwrap()).unwrap(), 1.0);
        assert_eq!(calls.get(), 3);
        assert_eq!(black_share(&render(true).unwrap()).unwrap(), 1.0);
        assert_eq!(calls.get(), 4);
        assert!(recovery.watch().decisions.is_empty());
    }
}
