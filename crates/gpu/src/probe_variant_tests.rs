//! The tone proxy's probes under a compile limit (GUARDCAP1): they render
//! with the display variant their picture needs anyway
//! (`GpuProcessor::probe_variant`), never with an export variant of their own.

use super::*;
use crate::display_variant_ir::{DisplayShader, inlined_size};

/// New RAW edits whose tone sliders take the probes: tone version 29's
/// anchors (raised Whites, lowered Blacks), tone version 30's guard (lowered
/// Highlights with a raised Exposure), alone, together and with every other group
/// of tools the guard probe keeps.
fn probed_edits() -> Vec<(&'static str, serde_json::Value)> {
    let tones =
        json!({"exposure": 0.5, "highlights": -40, "shadows": 30, "whites": 30, "blacks": -20});
    let with = |extra: serde_json::Value| {
        let mut edit = tones.clone();
        edit.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        edit
    };
    vec![
        ("highlights", json!({"exposure": 0.5, "highlights": -40})),
        ("whites", json!({"whites": 30})),
        ("blacks", json!({"blacks": -20})),
        (
            "highlights, shadows",
            json!({"exposure": 0.5, "highlights": -40, "shadows": 30}),
        ),
        ("whites, blacks", json!({"whites": 30, "blacks": -20})),
        ("all four", tones.clone()),
        (
            "strong",
            json!({"exposure": 2.0, "highlights": -100, "shadows": 100, "whites": 30, "blacks": -20}),
        ),
        (
            "noise reduction",
            with(json!({"lumaNoiseReduction": 40, "colorNoiseReduction": 60})),
        ),
        (
            "no sharpening or noise reduction",
            with(json!({"sharpness": 0, "lumaNoiseReduction": 0, "colorNoiseReduction": 0})),
        ),
        ("curve", with(json!({"curves": custom_curve()}))),
        (
            "long curve",
            with(json!({"curves": {"luma": twenty_point_curve(), "version": 2}})),
        ),
        (
            "effects",
            with(json!({"glowAmount": 30, "halationAmount": 20, "grainAmount": 25})),
        ),
        ("dehaze", with(json!({"dehaze": 30}))),
        ("lowered dehaze", with(json!({"dehaze": -30}))),
        (
            "presence",
            with(json!({"clarity": 30, "structure": 20, "vibrance": 25, "contrast": 20})),
        ),
        (
            "mask",
            local_profile(json!({"exposure": 0.5, "shadows": 40, "highlights": -30, "whites": 20})),
        ),
    ]
}

/// A new RAW edit (every response at its newest) with `edit`.
fn new_edit(edit: &serde_json::Value) -> serde_json::Value {
    let mut recipe = json!({});
    crate::image_processing::start_new_edit(&mut recipe, true);
    recipe
        .as_object_mut()
        .unwrap()
        .extend(edit.as_object().unwrap().clone());
    recipe
}

fn adjustments_of(edit: &serde_json::Value) -> crate::image_processing::PreparedAdjustments {
    raw_look_adjustments(&new_edit(edit), (3, 2.0))
}

/// Without a GPU: the display source stores the probes as floats, every
/// probe reads only code its picture's variant holds, and that variant's
/// pieces stay far below what a compile limit's driver may get.
#[test]
fn probes_need_no_variant_over_the_ceiling() {
    let shader =
        DisplayShader::with_passes_and_probes(include_str!("shaders/shader.wgsl"), true, true);
    assert!(
        shader.probe_output() && shader.effect_passes() && shader.tone_split().is_some(),
        "the display source has no probe output"
    );
    // Elsewhere the display source stays as it was.
    assert!(!DisplayShader::with_passes(include_str!("shaders/shader.wgsl"), true).probe_output());
    let mut sizes = std::collections::HashMap::new();
    for (name, edit) in probed_edits() {
        let adjustments = adjustments_of(&edit);
        let u = &adjustments.uniforms;
        assert!(u.needs_tone_proxy(), "{name}: no probe");
        let own = preview_features(&adjustments);
        let mut probes = Vec::new();
        if u.needs_whites_blacks_anchors() {
            probes.push(crate::tone_proxy::build_proxy_adjustments(&adjustments));
        }
        if u.needs_highlights_shadows_guard() {
            for pass in [0, 1] {
                probes.push(crate::tone_proxy::build_guard_adjustments(
                    &adjustments,
                    pass,
                ));
            }
        }
        for probe in &probes {
            let missing = preview_features(probe) & !own;
            assert_eq!(
                missing, 0,
                "{name}: the picture's variant lacks {missing:#x}"
            );
        }
        let features = export_display_features(&adjustments);
        let pieces = *sizes.entry(features).or_insert_with(|| {
            let constants = [
                &variant_constants(features, true, true, false, false)[..],
                &display_effect_constants(features)[..],
                &effect_passes::MAIN_CONSTANTS[..],
            ]
            .concat();
            [
                &[("SPLIT_STORE1", 1.0)][..],
                &[("SPLIT_LOAD1", 1.0), ("SPLIT_STORE2", 1.0)],
                &[tone_split::MAIN_CONSTANT],
            ]
            .map(|piece| {
                inlined_size(
                    &shader
                        .variant_module(&[&constants[..], piece].concat())
                        .unwrap(),
                )
            })
        });
        println!("{name}: display variant {features}, pieces {pieces:?}");
        assert!(
            !pieces.iter().any(|&piece| refuses_export(piece)),
            "{name}: {pieces:?} inlined expressions"
        );
    }
}

/// Without a GPU: the first move of any tone slider renders and measures
/// with a variant the editor compiles in idle time for the unedited photo.
#[test]
fn tone_sliders_take_the_variant_the_editor_compiles() {
    let opened = adjustments_of(&json!({}));
    let (jobs, _) = idle_compiles::planned_jobs(preview_features(&opened), &opened);
    let mut edits = probed_edits()[..7].to_vec();
    // These two measure nothing without a raised Exposure.
    edits.push(("highlights alone", json!({"highlights": -40})));
    edits.push(("shadows alone", json!({"shadows": 30})));
    for (name, edit) in &edits {
        let features = export_display_features(&adjustments_of(edit));
        assert!(jobs.contains(&features), "{name}: {features} not planned");
    }
}

/// Runs test `name` in a process of its own: the compile limit it sets is
/// the whole process's. `false` in the process that only waited for it.
fn alone(name: &str) -> bool {
    const ALONE: &str = "RAWTONIC_TEST_ALONE";
    let test = format!("gpu_processing::preview_tests::probe_variant::{name}");
    if std::env::var(ALONE).is_ok_and(|alone| alone == test) {
        return true;
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &test, "--ignored", "--nocapture"])
        .env(ALONE, &test)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout) + String::from_utf8_lossy(&output.stderr);
    println!("{text}");
    assert!(
        output.status.success() && text.contains("1 passed"),
        "{test} in its own process: {}",
        output.status
    );
    false
}

const SIZE: (u32, u32) = (1500, 1000);

/// Scenes (linear, 1.0 the clip level) that move the anchors and the guard:
/// name and colour at (u, v) in 0..1 with a hash per pixel.
type Scene = (&'static str, fn(f32, f32, f32) -> [f32; 3]);

fn scenes() -> [Scene; 6] {
    [
        // Its bright and dark fields bring the guard to act (strong edits).
        ("checkerboard", |u, v, _| {
            let bright = ((u * 12.0) as u32 + (v * 8.0) as u32).is_multiple_of(2);
            let level = (2.0f32).powf(-6.0 + 8.0 * u) * if bright { 1.0 } else { 0.25 };
            [level, level * 0.9, level * 1.1]
        }),
        ("ramp", |u, v, _| {
            let level = (2.0f32).powf(-10.0 + 12.0 * u);
            [level, level * (0.7 + 0.3 * v), level * 0.8]
        }),
        ("window in a dark room", |u, v, n| {
            let window = (0.35..0.65).contains(&u) && (0.2..0.6).contains(&v);
            let level = if window { 1.4 } else { 0.012 };
            [level * (0.9 + 0.2 * n), level, level * 0.85]
        }),
        ("textured mid tones", |u, v, n| {
            let level = (2.0f32).powf(-5.0 + 3.0 * (u * 40.0).sin() * (v * 30.0).cos() + n);
            [level, level * 1.1, level * 0.7]
        }),
        ("saturated patches", |u, v, n| {
            let level = (2.0f32).powf(-6.0 + 6.0 * v) * (0.95 + 0.1 * n);
            match (u * 6.0) as u32 {
                0 => [level, level * 0.1, level * 0.1],
                1 => [level * 0.1, level, level * 0.1],
                2 => [level * 0.1, level * 0.1, level],
                3 => [level, level, level * 0.1],
                4 => [level, level * 0.1, level],
                _ => [level * 0.1, level, level],
            }
        }),
        ("noisy sky over ground", |_, v, n| {
            let level = if v < 0.5 { 0.6 + 0.35 * v } else { 0.03 };
            let noise = 1.0 + 0.3 * (n - 0.5);
            [level * 0.8 * noise, level * noise, level * 1.2 * noise]
        }),
    ]
}

fn scene_image(colour: fn(f32, f32, f32) -> [f32; 3]) -> DynamicImage {
    let (width, height) = SIZE;
    DynamicImage::ImageRgb32F(image::Rgb32FImage::from_fn(width, height, |x, y| {
        let hash = (x.wrapping_mul(73_856_093) ^ y.wrapping_mul(19_349_663)) % 1024;
        image::Rgb(colour(
            x as f32 / width as f32,
            y as f32 / height as f32,
            hash as f32 / 1024.0,
        ))
    }))
}

fn render(
    context: &GpuContext,
    slot: &GpuProcessorSlot,
    image: &DynamicImage,
    edit: &serde_json::Value,
    adjustments: crate::image_processing::PreparedAdjustments,
    precision: RenderOutputPrecision,
    shader: ReadbackShader,
) -> Result<DynamicImage, String> {
    process_and_get_dynamic_image_inner(
        context,
        slot,
        &Mutex::new(None),
        RenderSource::Image {
            image,
            transform_hash: 1,
        },
        RenderRequest {
            adjustments,
            mask_bitmaps: &generated_profile_masks(edit, image.width(), image.height()),
            lut: None,
            roi: None,
        },
        "probe_variant",
        precision,
        false,
        None,
        None,
        shader,
    )
}

/// Display variants and export variants the slot's processor compiled.
fn compiled(slot: &GpuProcessorSlot) -> (usize, usize) {
    let lock = slot.lock().unwrap();
    let processor = &lock.as_ref().unwrap().processor;
    let count = |table: &VariantTable<std::sync::OnceLock<Option<wgpu::ComputePipeline>>>| {
        table
            .supersets(0)
            .filter(|slot| slot.get().is_some())
            .count()
    };
    (
        processor
            .preview_pipelines
            .supersets(0)
            .filter(|slot| slot.get().is_some())
            .count(),
        count(&processor.export_pipelines)
            + count(&processor.high_precision_export_pipelines)
            + count(&processor.deferred_export_pipelines),
    )
}

/// Under a compile limit every tone slider shows and exports, and neither
/// the picture nor its probes compile an export variant: raised Shadows
/// failed in beta.5 (226k inlined expressions), the other sliders' first
/// frame waited for one.
#[test]
#[ignore = "GPU; sets the process-wide compile limit, so it runs in a process of its own (`alone`)"]
fn tone_sliders_render_under_a_compile_limit() {
    if !alone("tone_sliders_render_under_a_compile_limit") {
        return;
    }
    let context = context();
    set_compile_limit(Some(1));
    let image =
        scene_image(scenes()[2].1).resize_exact(300, 200, image::imageops::FilterType::Triangle);
    let slot = GpuProcessorSlot::new(None);
    let mut failed = Vec::new();
    let mut before = (0, 0);
    for (name, edit) in probed_edits() {
        for (path, precision, shader) in [
            (
                "preview",
                RenderOutputPrecision::EightBit,
                ReadbackShader::Preview,
            ),
            (
                "8-bit export",
                RenderOutputPrecision::EightBit,
                ReadbackShader::Export,
            ),
            (
                "16-bit export",
                RenderOutputPrecision::SixteenBit,
                ReadbackShader::Export,
            ),
        ] {
            let started = std::time::Instant::now();
            let adjustments = adjustments_of(&edit);
            let result = render(
                &context,
                &slot,
                &image,
                &edit,
                adjustments,
                precision,
                shader,
            );
            let now = compiled(&slot);
            println!(
                "{name}, {path}: {}, {} display and {} export variants compiled, {:.2} s",
                result.as_ref().map_or_else(Clone::clone, |_| "ok".into()),
                now.0 - before.0,
                now.1 - before.1,
                started.elapsed().as_secs_f32(),
            );
            if result.is_err() || now.1 > before.1 {
                failed.push(format!("{name}, {path}"));
            }
            before = now;
        }
    }
    drop(slot);
    super::super::wait_for_device_threads();
    set_compile_limit(None);
    assert!(
        failed.is_empty(),
        "failed or compiled an export variant: {failed:#?}"
    );
}

/// Where the picture's display variant failed to compile and the guard
/// probe's export variant is refused, the correction acts at its full
/// strength instead of failing the render. (A preview takes the same way
/// once its frame has the general pipeline, which compiles for minutes.)
#[test]
#[ignore = "GPU; sets the process-wide compile limit, so it runs in a process of its own (`alone`)"]
fn a_refused_guard_probe_leaves_the_full_correction() {
    if !alone("a_refused_guard_probe_leaves_the_full_correction") {
        return;
    }
    let context = context();
    set_compile_limit(Some(1));
    let image = scene_image(scenes()[2].1);
    let processor = GpuProcessor::for_exports(context, SIZE.0, SIZE.1).unwrap();
    let adjustments = adjustments_of(&json!({"exposure": 0.5, "highlights": -40}));
    let features = export_display_features(&adjustments);
    processor.preview_failed[features].store(true, std::sync::atomic::Ordering::Release);
    let measures = processor
        .measure_tone_proxy_on_cpu_image(&image, &adjustments, true)
        .unwrap();
    assert_eq!(measures.guard_step, Some(1.0));
    drop(processor);
    super::super::wait_for_device_threads();
    set_compile_limit(None);
}

/// Under a compile limit a measurement in the background never holds the
/// processor while its variant compiles, ends once nobody wants it, and one
/// ahead of use (`tone_measures_need_no_compile`) sees that it would compile.
#[test]
#[ignore = "GPU; sets the process-wide compile limit, so it runs in a process of its own (`alone`)"]
fn a_background_measurement_leaves_the_processor_free() {
    if !alone("a_background_measurement_leaves_the_processor_free") {
        return;
    }
    let context = context();
    let slot = GpuProcessorSlot::new(None);
    let guarded = adjustments_of(&json!({"exposure": 0.5, "highlights": -40}));
    assert!(tone_measures_need_no_compile(&slot, &guarded));
    set_compile_limit(Some(1));
    let glow = adjustments_of(&json!({"exposure": 0.5, "highlights": -40, "glowAmount": 30}));
    let neutral = adjustments_of(&json!({}));
    let ahead = |adjustments| tone_measures_need_no_compile(&slot, adjustments);
    assert!(!ahead(&guarded) && ahead(&neutral));
    let images = crate::tone_proxy::ProxyImages::of(&scene_image(scenes()[2].1), true);
    let measure = |adjustments, wanted: &dyn Fn() -> bool| {
        measure_tone_proxy_while(&context, &slot, &images, adjustments, "test", wanted)
    };
    // Wanted until it waits for its compile, seen with the processor free.
    let waits = std::cell::Cell::new(0);
    let superseded = measure(&guarded, &|| {
        assert!(slot.try_lock().is_ok(), "the processor is held");
        waits.set(waits.get() + 1);
        waits.get() < 4
    });
    assert!(superseded.is_err_and(|error| is_superseded(&error)));
    // A frame that measures itself (always wanted) gives way to a newer one.
    let frame = supersedable(|| true, || measure(&guarded, &|| true));
    assert!(frame.is_err_and(|error| is_superseded(&error)));
    assert!(!ahead(&guarded), "compiled before it was asked for");
    let measures = measure(&guarded, &|| true).unwrap();
    assert!(measures.guard_step.is_some());
    // The one variant serves Glow too, whose terms pass is still missing.
    assert!(ahead(&guarded) && !ahead(&glow));
    assert_eq!(compiled(&slot).1, 0);
    measure(&glow, &|| true).unwrap();
    assert!(ahead(&glow));
    drop(slot);
    super::super::wait_for_device_threads();
    set_compile_limit(None);
}

/// The probes under a compile limit store what they store elsewhere, and a
/// picture hardly changes with the measures taken from them.
///
/// The guard step has no bound of its own. The search for it falls back to an
/// earlier step where its last one just breaks a guard, so on the ramp noise
/// of one 16-bit code moves it by 0.05, in either variant. Metal's relaxed
/// math rounds the two variants that far apart (safe math: not at all).
#[test]
#[ignore = "GPU; sets the process-wide compile limit, so it runs in a process of its own (`alone`)"]
fn limited_probes_measure_as_elsewhere() {
    if !alone("limited_probes_measure_as_elsewhere") {
        return;
    }
    let context = context();
    if compile_limited() {
        println!("SKIP: this device always has a compile limit");
        return;
    }
    let (width, height) = SIZE;
    // One edit per probe variant that differs: without a compile limit each
    // compiles large export variants. All of them: `RAWTONIC_TEST_ALL_PROBES`.
    let all = std::env::var_os("RAWTONIC_TEST_ALL_PROBES").is_some();
    let edits: Vec<_> = probed_edits()
        .into_iter()
        .filter(|(name, _)| {
            all || ["highlights, shadows", "whites, blacks", "strong"].contains(name)
        })
        .collect();
    let images: Vec<_> = scenes()
        .map(|(name, colour)| (name, scene_image(colour)))
        .into();
    let inputs: Vec<_> = images
        .iter()
        .map(|(_, image)| {
            [
                crate::tone_proxy::LONG_EDGE,
                crate::tone_proxy::GUARD_LONG_EDGE,
            ]
            .map(|edge| {
                let proxy = crate::tone_proxy::area_downsample_cpu_to(image, edge);
                upload_tone_proxy(&context, &proxy).unwrap()
            })
        })
        .collect();
    // Every scene and edit: what the guard's probes stored, in 16-bit codes
    // (colour, Z and q per pixel), and the measures, of a processor made now.
    let measure = || {
        let processor = GpuProcessor::for_exports(context.clone(), width, height).unwrap();
        let mut all = Vec::new();
        for input in &inputs {
            let [tone, guard] = input.each_ref().map(|i| Some((&i.view, i.width, i.height)));
            for (_, edit) in &edits {
                let probes = processor
                    .probe_tone_proxy_on_views(&adjustments_of(edit), tone, guard, true, &|| true)
                    .unwrap();
                let code = |value: f32| (value * 65535.0).round() as i32;
                let stored = probes.guard.as_ref().map(|p| {
                    (0..p.z.len())
                        .map(|i| {
                            let [r, g, b] = p.rgb[i];
                            [r, g, b, p.z[i] / 100.0, (p.q[i] + 128.0) / 256.0].map(code)
                        })
                        .collect::<Vec<_>>()
                });
                all.push((stored, probes.measures()));
            }
        }
        all
    };
    let elsewhere = measure();
    set_compile_limit(Some(1));
    let limited = measure();
    assert!(limited == measure(), "not deterministic");
    let slot = GpuProcessorSlot::new(None);
    let (mut worst_h, mut worst_t, mut worst_apart, mut worst) = (0.0f64, 0.0f64, 0usize, 0u16);
    let mut guarded = 0;
    let mut index = 0;
    for (scene, image) in &images {
        for (name, edit) in &edits {
            let ((stored_a, a), (stored_b, b)) = (&elsewhere[index], &limited[index]);
            let (a, b) = (*a, *b);
            index += 1;
            if let (Some(a), Some(b)) = (a.anchors, b.anchors) {
                worst_h = worst_h.max((a.0 - b.0).abs());
                worst_t = worst_t.max((a.1 - b.1).abs());
            }
            assert_eq!(a.anchors.is_some(), b.anchors.is_some());
            assert_eq!(a.guard_step.is_some(), b.guard_step.is_some());
            let (stored_a, stored_b) = (
                stored_a.as_deref().unwrap_or_default(),
                stored_b.as_deref().unwrap_or_default(),
            );
            assert_eq!(stored_a.len(), stored_b.len());
            // Pixels with a value more than two codes apart.
            let apart = (stored_a.iter().zip(stored_b))
                .filter(|(a, b)| a.iter().zip(*b).any(|(a, b)| (a - b).abs() > 2))
                .count();
            worst_apart = worst_apart.max(apart);
            guarded += usize::from(a.guard_step.is_some_and(|step| step < 1.0));
            // The same export with either measures.
            let export = |measures| {
                let mut adjustments = adjustments_of(edit);
                adjustments.uniforms.set_tone_proxy(measures);
                render(
                    &context,
                    &slot,
                    image,
                    edit,
                    adjustments,
                    RenderOutputPrecision::SixteenBit,
                    ReadbackShader::Export,
                )
                .unwrap()
                .into_rgb16()
                .into_raw()
            };
            let difference = export(a)
                .iter()
                .zip(&export(b))
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap();
            worst = worst.max(difference);
            println!(
                "{scene}, {name}: anchors {:?} / {:?}, {apart} guard pixels apart, step {:?} / {:?}, picture {:.3} of 255",
                a.anchors,
                b.anchors,
                a.guard_step,
                b.guard_step,
                f32::from(difference) / 257.0
            );
        }
    }
    println!(
        "worst: H {worst_h:.5} L*, T {worst_t:.5} L*, {worst_apart} guard pixels apart, picture {:.3} of 255",
        f32::from(worst) / 257.0
    );
    drop(slot);
    super::super::wait_for_device_threads();
    set_compile_limit(None);
    assert!(guarded > 0, "the guard acts nowhere");
    assert!(worst_h <= 0.05 && worst_t <= 0.05, "{worst_h} {worst_t}");
    // Of up to 960,000. Measured on an M4 Pro: none, with all edits one (Dehaze
    // on a saturated patch); every other value within one code.
    assert!(worst_apart <= 10, "{worst_apart} guard pixels apart");
    assert!(worst <= 257, "{worst} of 65535");
}

/// Under a compile limit a thumbnail's measures in turns (SWITCH2) take the
/// display variant its picture needs: the thumbnail compiles what a render
/// that measures while it holds the processor compiles, no export variant,
/// and finds the same measures and bytes.
#[test]
#[ignore = "GPU; sets the process-wide compile limit, so it runs in a process of its own (`alone`)"]
fn a_thumbnail_measures_in_turns_with_its_pictures_variant() {
    if !alone("a_thumbnail_measures_in_turns_with_its_pictures_variant") {
        return;
    }
    let context = context();
    set_compile_limit(Some(1));
    // All four tone sliders, strong enough for the guard to act.
    let edit =
        json!({"exposure": 2.0, "highlights": -100, "shadows": 100, "whites": 30, "blacks": -20});
    let adjustments = adjustments_of(&edit);
    let features = export_display_features(&adjustments);
    let mut guarded = 0;
    for shader in [ReadbackShader::Display, ReadbackShader::Export] {
        let for_export = shader == ReadbackShader::Export;
        let (turns, held) = (GpuProcessorSlot::new(None), GpuProcessorSlot::new(None));
        for (scene, colour) in scenes() {
            let image = scene_image(colour);
            let render = |slot: &GpuProcessorSlot, caller: &str| {
                GUARD_SEARCHES.take();
                let rendered = process_and_get_dynamic_image_inner(
                    &context,
                    slot,
                    &Mutex::new(None),
                    RenderSource::Image {
                        image: &image,
                        transform_hash: 1,
                    },
                    RenderRequest {
                        adjustments: adjustments.clone(),
                        mask_bitmaps: &[],
                        lut: None,
                        roi: None,
                    },
                    caller,
                    RenderOutputPrecision::EightBit,
                    false,
                    None,
                    None,
                    shader,
                )
                .unwrap();
                (rendered, GUARD_SEARCHES.take())
            };
            // On the first scene nothing is compiled yet.
            let (in_turns, searches) = render(&turns, THUMBNAIL_CALLER);
            assert_eq!(searches, [false], "{shader:?}, {scene}: not in turns");
            let (whole, searches) = render(&held, MULTI_VIEW_LIVE_CALLER);
            assert_eq!(searches, [true], "{shader:?}, {scene}");
            assert!(in_turns == whole, "{shader:?}, {scene}: other bytes");

            let measures = measure_tone_proxy_in_turns(
                &context,
                &turns,
                &image,
                &adjustments,
                THUMBNAIL_CALLER,
                for_export,
            )
            .unwrap()
            .0;
            let source = create_input_texture(
                &context.device,
                &context.queue,
                &image,
                INPUT_UPLOAD_BAND_ROWS,
            )
            .unwrap();
            let lock = held.lock().unwrap();
            let whole = lock
                .as_ref()
                .unwrap()
                .processor
                .measure_tone_proxy_from_view(
                    &source.create_view(&Default::default()),
                    SIZE.0,
                    SIZE.1,
                    &adjustments,
                    None,
                    for_export,
                )
                .unwrap();
            drop(lock);
            println!("{shader:?}, {scene}: {measures:?}");
            assert_eq!(measures, whole, "{shader:?}, {scene}");
            guarded += usize::from(whole.guard_step.is_some_and(|step| step < 1.0));

            for slot in [&turns, &held] {
                let lock = slot.lock().unwrap();
                let processor = &lock.as_ref().unwrap().processor;
                assert!(processor.preview_pipelines[features].get().is_some());
            }
            let variants = compiled(&turns);
            assert_eq!(variants, compiled(&held), "{shader:?}, {scene}: variants");
            assert_eq!(variants.1, 0, "{shader:?}, {scene}: an export variant");
        }
    }
    super::super::wait_for_device_threads();
    set_compile_limit(None);
    assert!(guarded > 0, "the guard acts nowhere");
}

/// Under a compile limit the wait before a measurement brings everything its
/// probes compile, Glow's and Halation's terms pass too, so none of it
/// compiles while they hold the processor.
#[test]
#[ignore = "GPU; sets the process-wide compile limit, so it runs in a process of its own (`alone`)"]
fn the_wait_for_a_probe_variant_brings_its_terms_pass() {
    if !alone("the_wait_for_a_probe_variant_brings_its_terms_pass") {
        return;
    }
    let context = context();
    set_compile_limit(Some(1));
    for effect in ["glowAmount", "halationAmount"] {
        for for_export in [false, true] {
            let edit = json!({"exposure": 2.0, "highlights": -100, effect: 30});
            let adjustments = adjustments_of(&edit);
            assert!(
                adjustments.uniforms.needs_highlights_shadows_guard(),
                "nothing to probe"
            );
            let slot = GpuProcessorSlot::new(None);
            // Asked between the turns: the processor is free.
            let free = || {
                assert!(slot.try_lock().is_ok(), "the processor is held");
                true
            };
            wait_for_probe_variant(&context, &slot, &adjustments, "test", for_export, &free)
                .unwrap();
            let lock = slot.lock().unwrap();
            let processor = &lock.as_ref().expect("a processor").processor;
            assert!(
                processor.probes_compiled(&adjustments),
                "{effect}, export {for_export}"
            );
        }
    }
    super::super::wait_for_device_threads();
    set_compile_limit(None);
}

/// SWITCH3: a processor rebuilt between a thumbnail's turns (out of graphics
/// memory, a lost device) has none of the variants its probes need. They are
/// made with the processor free, and the measures stay the same.
#[test]
#[ignore = "GPU; sets the process-wide compile limit, so it runs in a process of its own (`alone`)"]
fn a_processor_rebuilt_between_turns_never_waits_cold() {
    if !alone("a_processor_rebuilt_between_turns_never_waits_cold") {
        return;
    }
    let context = context();
    set_compile_limit(Some(1));
    let adjustments = adjustments_of(
        &json!({"exposure": 2.0, "highlights": -100, "shadows": 100, "whites": 30, "blacks": -20}),
    );
    let image = scene_image(scenes()[0].1);
    for for_export in [false, true] {
        let slot = Arc::new(GpuProcessorSlot::new(None));
        let measure = || {
            measure_tone_proxy_in_turns(
                &context,
                &slot,
                &image,
                &adjustments,
                THUMBNAIL_CALLER,
                for_export,
            )
            .unwrap()
            .0
        };
        let undisturbed = measure();
        // Before the second and the third turn, the anchors' and the
        // guard's first pass.
        for rebuilt in [2, 3] {
            COLD_PROBES.set(0);
            let (of, mut turn) = (Arc::clone(&slot), 0);
            BEFORE_TURN.set(Some(Box::new(move || {
                turn += 1;
                if turn == rebuilt {
                    assert!(of.take_if_idle().is_some(), "no processor to rebuild");
                }
            })));
            let measures = measure();
            BEFORE_TURN.set(None);
            assert_eq!(COLD_PROBES.get(), 0, "export {for_export}, turn {rebuilt}");
            assert_eq!(measures, undisturbed, "export {for_export}, turn {rebuilt}");
        }
    }
    super::super::wait_for_device_threads();
    set_compile_limit(None);
}
