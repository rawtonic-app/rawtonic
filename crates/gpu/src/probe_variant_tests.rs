//! The tone proxy's probes under a compile limit (GUARDCAP1): they render
//! with the display variant their picture needs anyway
//! (`GpuProcessor::probe_variant`), never with an export variant of their own.

use super::*;
use crate::display_variant_ir::{DisplayShader, inlined_size};

/// New RAW edits whose tone sliders take the probes: tone version 29's
/// anchors (raised Whites, lowered Blacks), tone version 30's guard (lowered
/// Highlights, raised Shadows), alone, together and with every other group
/// of tools the guard probe keeps.
fn probed_edits() -> Vec<(&'static str, serde_json::Value)> {
    let tones = json!({"highlights": -40, "shadows": 30, "whites": 30, "blacks": -20});
    let with = |extra: serde_json::Value| {
        let mut edit = tones.clone();
        edit.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        edit
    };
    vec![
        ("highlights", json!({"highlights": -40})),
        ("shadows", json!({"shadows": 30})),
        ("whites", json!({"whites": 30})),
        ("blacks", json!({"blacks": -20})),
        (
            "highlights, shadows",
            json!({"highlights": -40, "shadows": 30}),
        ),
        ("whites, blacks", json!({"whites": 30, "blacks": -20})),
        ("all four", tones.clone()),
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
            local_profile(json!({"shadows": 40, "highlights": -30, "whites": 20})),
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
    for (name, edit) in &probed_edits()[..7] {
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

fn scenes() -> [Scene; 5] {
    [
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
        scene_image(scenes()[1].1).resize_exact(300, 200, image::imageops::FilterType::Triangle);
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
/// probe's export variant is refused, preview and export both measure the
/// guard's full strength instead of failing.
#[test]
#[ignore = "GPU; sets the process-wide compile limit, so it runs in a process of its own (`alone`)"]
fn a_refused_guard_probe_leaves_the_full_correction() {
    if !alone("a_refused_guard_probe_leaves_the_full_correction") {
        return;
    }
    let context = context();
    set_compile_limit(Some(1));
    let image = scene_image(scenes()[1].1);
    let processor = GpuProcessor::for_exports(context, SIZE.0, SIZE.1).unwrap();
    let adjustments = adjustments_of(&json!({"shadows": 30}));
    let features = export_display_features(&adjustments);
    processor.preview_failed[features].store(true, std::sync::atomic::Ordering::Release);
    for for_export in [true, false] {
        // The frame's own variant failed too.
        processor.preview_failed[preview_features(&adjustments)]
            .store(true, std::sync::atomic::Ordering::Release);
        let measures = processor
            .measure_tone_proxy_on_cpu_image(&image, &adjustments, for_export)
            .unwrap();
        assert_eq!(measures.guard_step, Some(1.0), "for_export {for_export}");
    }
    drop(processor);
    super::super::wait_for_device_threads();
    set_compile_limit(None);
}

/// The probes under a compile limit measure what they measure elsewhere,
/// and a picture hardly changes with the measures.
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
            all || ["shadows", "whites, blacks", "all four", "noise reduction"].contains(name)
        })
        .collect();
    let images: Vec<_> = scenes()
        .map(|(name, colour)| (name, scene_image(colour)))
        .into();
    // Every scene and edit: the measures of a processor made now.
    let measure = || {
        let processor = GpuProcessor::for_exports(context.clone(), width, height).unwrap();
        let mut all = Vec::new();
        for (_, image) in &images {
            for (_, edit) in &edits {
                all.push(
                    processor
                        .measure_tone_proxy_on_cpu_image(image, &adjustments_of(edit), true)
                        .unwrap(),
                );
            }
        }
        all
    };
    let elsewhere = measure();
    set_compile_limit(Some(1));
    let limited = measure();
    assert_eq!(limited, measure(), "not deterministic");
    let slot = GpuProcessorSlot::new(None);
    let (mut worst_h, mut worst_t, mut worst_step, mut worst) = (0.0f64, 0.0f64, 0.0f32, 0u16);
    let mut index = 0;
    for (scene, image) in &images {
        for (name, edit) in &edits {
            let (a, b) = (elsewhere[index], limited[index]);
            index += 1;
            if let (Some(a), Some(b)) = (a.anchors, b.anchors) {
                worst_h = worst_h.max((a.0 - b.0).abs());
                worst_t = worst_t.max((a.1 - b.1).abs());
            }
            assert_eq!(a.anchors.is_some(), b.anchors.is_some());
            assert_eq!(a.guard_step.is_some(), b.guard_step.is_some());
            let step = a.guard_step.unwrap_or(0.0) - b.guard_step.unwrap_or(0.0);
            worst_step = worst_step.max(step.abs());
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
                "{scene}, {name}: anchors {:?} / {:?}, guard step {:?} / {:?}, picture {:.3} of 255",
                a.anchors,
                b.anchors,
                a.guard_step,
                b.guard_step,
                f32::from(difference) / 257.0
            );
        }
    }
    println!(
        "worst: H {worst_h:.5} L*, T {worst_t:.5} L*, guard step {worst_step:.5}, picture {:.3} of 255",
        f32::from(worst) / 257.0
    );
    drop(slot);
    super::super::wait_for_device_threads();
    set_compile_limit(None);
    assert!(worst_h <= 0.05 && worst_t <= 0.05, "{worst_h} {worst_t}");
    assert!(worst_step <= 0.02, "{worst_step}");
    assert!(worst <= 257, "{worst} of 65535");
}

// TEMPORARY (GUARDCAP1 report): each probe's old folded 16-bit export variant.
#[test]
#[ignore = "temporary"]
fn guardcap1_old_sizes() {
    let source = include_str!("shaders/shader.wgsl");
    let shaders = crate::display_variant_ir::ExportShaders::new(
        source,
        &high_precision_shader_source(source),
    );
    let mut sizes = std::collections::HashMap::new();
    let mut size = |probe: &crate::image_processing::PreparedAdjustments| {
        let Some(features) = export_variant(probe, true, false) else {
            return "general shader".to_string();
        };
        sizes
            .entry(features)
            .or_insert_with(|| {
                inlined_size(
                    &shaders
                        .get(
                            true,
                            features & SHADOWS_V13_FEATURE != 0,
                            features & WHITES_V12_FEATURE != 0,
                        )
                        .variant_module(&variant_constants(features, true, false, false, false))
                        .unwrap(),
                )
                .to_string()
            })
            .clone()
    };
    for (name, edit) in probed_edits() {
        let adjustments = adjustments_of(&edit);
        let u = &adjustments.uniforms;
        let anchors = u
            .needs_whites_blacks_anchors()
            .then(|| size(&crate::tone_proxy::build_proxy_adjustments(&adjustments)));
        let guard = u.needs_highlights_shadows_guard().then(|| {
            [0, 1].map(|p| size(&crate::tone_proxy::build_guard_adjustments(&adjustments, p)))
        });
        println!("OLD | {name} | {anchors:?} | {guard:?}");
    }
}

// TEMPORARY (GUARDCAP1 report): measures and exports without a compile limit,
// to compare with main's.
#[test]
#[ignore = "temporary"]
fn guardcap1_unlimited_hashes() {
    use std::hash::{Hash, Hasher};
    let context = context();
    let (width, height) = SIZE;
    let slot = GpuProcessorSlot::new(None);
    let part: usize = std::env::var("PART").unwrap().parse().unwrap();
    for (scene, colour) in [scenes()[1], scenes()[3]] {
        let image = scene_image(colour);
        let images = crate::tone_proxy::ProxyImages::of(&image, true);
        for (index, (name, edit)) in probed_edits().iter().enumerate() {
            if index % 3 != part {
                continue;
            }
            let adjustments = adjustments_of(edit);
            let measures =
                measure_tone_proxy_for_image(&context, &slot, &images, &adjustments, "t").unwrap();
            let hashes = [
                (RenderOutputPrecision::EightBit, ReadbackShader::Preview),
                (RenderOutputPrecision::EightBit, ReadbackShader::Export),
                (RenderOutputPrecision::SixteenBit, ReadbackShader::Export),
            ]
            .map(|(precision, shader)| {
                let picture = render(
                    &context,
                    &slot,
                    &image,
                    edit,
                    adjustments.clone(),
                    precision,
                    shader,
                )
                .unwrap();
                let mut hasher = std::collections::hash_map::DefaultHasher::new();
                picture.as_bytes().hash(&mut hasher);
                hasher.finish()
            });
            println!("HASH {scene} {width}x{height} | {name} | {measures:?} | {hashes:x?}");
        }
    }
}
