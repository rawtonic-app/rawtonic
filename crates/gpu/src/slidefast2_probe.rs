//! SLIDEFAST2: ceiling measurements for faster slider drags (scratch
//! instrumentation, never merged). Candidate 2b: a reduced drag proxy at
//! 0.7x / 0.5x linear; candidate 3: a cache of the tone split's first part
//! (and second part, and tone version 30's X). GPU frame times on
//! `GpuContext::headless()` through `process_and_get_dynamic_image_inner`,
//! the function the app's preview job renders display frames with.
//!
//! Each time runs from the render call until the GPU has finished the frame
//! (`device.poll(wait)`): CPU encoding plus GPU execution, not
//! pointer-to-photon.
//!
//! Env: SF2_RAWS (comma list of RAW paths), SF2_OUT (folder for crops and
//! the JSON lines), SF2_LONG (preview long side, default 1920), SF2_ROUNDS
//! (default 8), SF2_ONLY (comma list of parts: b, c, tax, crops).

use super::*;
use serde_json::json;
use std::sync::atomic::Ordering;
use std::time::Instant;

struct Photo {
    name: String,
    path: String,
    full_long: u32,
    measures: Option<rawtonic_engine::image_loader::DecodeMeasures>,
    /// The preview base (long side SF2_LONG) and its 0.7x / 0.5x copies.
    sizes: Vec<(&'static str, f32, Arc<DynamicImage>, u64)>,
}

fn quantile(mut v: Vec<f64>, q: f64) -> f64 {
    if v.is_empty() {
        return f64::NAN;
    }
    v.sort_by(f64::total_cmp);
    v[((v.len() - 1) as f64 * q).round() as usize]
}

fn loadavg() -> String {
    std::process::Command::new("sysctl")
        .args(["-n", "vm.loadavg"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default()
}

fn emit(out: &Option<std::path::PathBuf>, value: serde_json::Value) {
    println!("SF2 {value}");
    if let Some(dir) = out {
        use std::io::Write as _;
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("results.jsonl"))
            .unwrap();
        writeln!(file, "{value}").unwrap();
    }
}

/// A new RAW edit: current versions and the RAW detail defaults.
fn new_raw_edit() -> serde_json::Value {
    let mut recipe = json!({ "sharpness": 40, "colorNoiseReduction": 25, "lumaNoiseReduction": 15 });
    for entry in rawtonic_engine::recipe_versions::new_edit_versions(true) {
        recipe[entry.key] = json!(entry.current);
    }
    recipe
}

fn with(base: &serde_json::Value, changes: serde_json::Value) -> serde_json::Value {
    let mut recipe = base.clone();
    for (k, v) in changes.as_object().unwrap() {
        recipe[k] = v.clone();
    }
    recipe
}

fn edits() -> Vec<(&'static str, serde_json::Value)> {
    let base = new_raw_edit();
    let heavy = with(
        &base,
        json!({ "exposure": 0.7, "highlights": -80, "shadows": 60, "clarity": 30, "dehaze": 25 }),
    );
    vec![
        ("default", base.clone()),
        ("v30_hlsh", with(&base, json!({ "highlights": -60, "shadows": 50 }))),
        ("heavy", heavy.clone()),
        (
            "colour",
            with(
                &heavy,
                json!({
                    "vibrance": 25, "saturation": 10,
                    "curves": {"luma": [{"x":0,"y":0},{"x":120,"y":140},{"x":255,"y":255}]},
                    "colorGrading": {"midtones": {"hue": 40, "saturation": 30, "luminance": 0},
                                     "shadows": {"hue": 220, "saturation": 20, "luminance": 0}}
                }),
            ),
        ),
    ]
}

/// The slider a drag of `edit` moves for frame `step`.
fn dragged(edit: &str, recipe: &serde_json::Value, slider: &str, step: usize) -> serde_json::Value {
    let mut recipe = recipe.clone();
    // Every frame its own value: the renderer skips a frame equal to the
    // last one it rendered.
    static FRAMES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let nonce = (FRAMES.fetch_add(1, Ordering::Relaxed) % 1000) as f64 * 0.001;
    let wobble = (step % 20) as f64 + nonce;
    match slider {
        "exposure" => {
            let base = recipe["exposure"].as_f64().unwrap_or(0.0);
            recipe["exposure"] = json!(base + 0.01 * wobble);
        }
        "highlights" => {
            let base = recipe["highlights"].as_f64().unwrap_or(0.0);
            recipe["highlights"] = json!((base - 1.0 - wobble).max(-100.0));
        }
        "vibrance" => {
            let base = recipe["vibrance"].as_f64().unwrap_or(0.0);
            recipe["vibrance"] = json!(base + 1.0 + wobble);
        }
        other => panic!("{edit}: no slider {other}"),
    }
    recipe
}

fn adjustments(
    photo: &Photo,
    recipe: &serde_json::Value,
    scale: f32,
    drag: bool,
) -> crate::image_processing::PreparedAdjustments {
    let mut adjustments =
        crate::image_processing::get_all_adjustments_from_json(recipe, true, None);
    rawtonic_engine::baseline_exposure::apply_base_look(
        &mut adjustments.global,
        &photo.path,
        photo.measures.as_ref(),
        None,
    );
    adjustments.global.detail_scale = scale;
    // The guard step is given, as a drag's frame has it (the release's
    // synchronous guard is candidate 1's, not measured here).
    adjustments
        .uniforms
        .set_tone_proxy(crate::image_processing::ToneProxyMeasures {
            anchors: None,
            guard_step: Some(1.0),
        });
    if drag {
        adjustments.drag_effects = crate::image_processing::DragEffects {
            half_terms: true,
            half_grain: true,
        };
    }
    adjustments
}

fn load_photo(path: &str, long: u32) -> Photo {
    let bytes = std::fs::read(path).unwrap();
    let (full, measures) = rawtonic_engine::image_loader::load_base_image_measured(
        &bytes,
        path,
        false,
        &Default::default(),
        None,
    )
    .unwrap();
    let full = DynamicImage::ImageRgb32F(full.to_rgb32f());
    let (fw, fh) = full.dimensions();
    let full_long = fw.max(fh);
    let fit = |long: u32| {
        let s = long as f32 / full_long as f32;
        (
            ((fw as f32 * s).round() as u32).max(1),
            ((fh as f32 * s).round() as u32).max(1),
        )
    };
    let (w, h) = fit(long);
    let base = full.resize_exact(w, h, image::imageops::FilterType::Triangle);
    let mut sizes = vec![("full", 1.0f32, Arc::new(base.clone()), 11u64)];
    for (name, factor, hash) in [("r07", 0.7f32, 12u64), ("r05", 0.5, 13)] {
        let rw = ((w as f32 * factor).round() as u32).max(1);
        let rh = ((h as f32 * factor).round() as u32).max(1);
        sizes.push((
            name,
            factor,
            Arc::new(base.resize_exact(rw, rh, image::imageops::FilterType::Triangle)),
            hash,
        ));
    }
    Photo {
        name: std::path::Path::new(path)
            .file_stem()
            .unwrap()
            .to_string_lossy()
            .into_owned(),
        path: path.to_string(),
        full_long,
        measures,
        sizes,
    }
}

struct Rig {
    context: GpuContext,
    slot: GpuProcessorSlot,
    cache: Mutex<Option<GpuImageCache>>,
}

impl Rig {
    fn new(context: &GpuContext) -> Self {
        Self {
            context: context.clone(),
            slot: ProcessorSlot::new(None),
            cache: Mutex::new(None),
        }
    }

    /// One display frame, timed until the GPU finished it.
    fn frame(
        &self,
        image: &DynamicImage,
        hash: u64,
        adjustments: crate::image_processing::PreparedAdjustments,
    ) -> f64 {
        let started = Instant::now();
        process_and_get_dynamic_image_inner(
            &self.context,
            &self.slot,
            &self.cache,
            RenderSource::Image {
                image,
                transform_hash: hash,
            },
            RenderRequest {
                adjustments,
                mask_bitmaps: &[],
                lut: None,
                roi: None,
            },
            "apply_adjustments",
            RenderOutputPrecision::EightBit,
            true,
            None,
            None,
            ReadbackShader::Export,
        )
        .unwrap();
        let _ = self
            .context
            .device
            .poll(wgpu::PollType::wait_indefinitely());
        started.elapsed().as_secs_f64() * 1000.0
    }

    /// A read-back frame (for the crops), with the display arithmetic.
    fn pixels(
        &self,
        image: &DynamicImage,
        hash: u64,
        adjustments: crate::image_processing::PreparedAdjustments,
    ) -> image::RgbaImage {
        process_and_get_dynamic_image_inner(
            &self.context,
            &self.slot,
            &self.cache,
            RenderSource::Image {
                image,
                transform_hash: hash,
            },
            RenderRequest {
                adjustments,
                mask_bitmaps: &[],
                lut: None,
                roi: None,
            },
            "apply_adjustments",
            RenderOutputPrecision::EightBit,
            false,
            None,
            None,
            ReadbackShader::Display,
        )
        .unwrap()
        .to_rgba8()
    }

    /// GPU bytes the processor's blur cache holds, and the image cache's
    /// upload (texture of the current source).
    fn bytes(&self) -> (usize, usize) {
        let blur = {
            let guard = processor_turns::TURNS.lock(&self.slot, true).unwrap();
            let state = guard.as_ref().unwrap();
            let cache = state.processor.blur_cache.lock().unwrap();
            cache.bytes + cache.field_bytes
        };
        let upload = self
            .cache
            .lock()
            .unwrap()
            .as_ref()
            .map(|cache| {
                let size = cache.texture.size();
                size.width as usize
                    * size.height as usize
                    * cache.texture.format().block_copy_size(None).unwrap_or(0) as usize
            })
            .unwrap_or(0);
        (blur, upload)
    }
}

fn serving(adjustments: &crate::image_processing::PreparedAdjustments) -> usize {
    idle_compiles::serving_features(preview_features(adjustments), adjustments)
}

fn settle_compiles() {
    wait_for_running_compiles("slidefast2");
    let deadline = Instant::now() + std::time::Duration::from_secs(600);
    while compiles_pending() && Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

#[test]
#[ignore = "SLIDEFAST2 ceiling probe: needs a GPU and SF2_RAWS"]
fn slidefast2_ceiling() {
    let Ok(raws) = std::env::var("SF2_RAWS") else {
        println!("SKIP slidefast2_ceiling: SF2_RAWS not set");
        return;
    };
    let env = |name: &str, default: usize| {
        std::env::var(name)
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(default)
    };
    let long = env("SF2_LONG", 1920) as u32;
    let rounds = env("SF2_ROUNDS", 8);
    let only = std::env::var("SF2_ONLY").ok();
    let wants = |part: &str| only.as_ref().is_none_or(|o| o.split(',').any(|p| p == part));
    let out = std::env::var("SF2_OUT").ok().map(std::path::PathBuf::from);
    if let Some(dir) = &out {
        std::fs::create_dir_all(dir).unwrap();
    }
    let context = GpuContext::headless().unwrap();
    emit(
        &out,
        json!({"probe":"start","long":long,"rounds":rounds,"load":loadavg()}),
    );
    let edits = edits();
    for path in raws.split(',') {
        let photo = load_photo(path, long);
        let (full_name, _, full_image, full_hash) = photo.sizes[0].clone();
        let _ = full_name;
        let (fw, fh) = full_image.dimensions();
        let base_scale = fw.max(fh) as f32 / photo.full_long as f32;
        {
            let probe = adjustments(&photo, &edits[0].1, base_scale, true);
            emit(
                &out,
                json!({"probe":"photo","photo":photo.name,"preview":[fw,fh],
                    "tonemapper_mode":probe.global.tonemapper_mode,"tone_version":probe.global.tone_version,
                    "features":format!("{:#x}", preview_features(&probe)),
                    "serving":format!("{:#x}", serving(&probe))}),
            );
        }

        // ---- Candidate 2b: reduced drag proxy ----------------------------
        if wants("b") {
            for (edit, recipe) in &edits[..3] {
                let slider = if *edit == "default" {
                    "exposure"
                } else {
                    "highlights"
                };
                let rig = Rig::new(&context);
                let forced = serving(&adjustments(&photo, recipe, base_scale, true));
                SF2_FORCE_FEATURES.store(forced, Ordering::Relaxed);
                // Warm every size and the release frame, then let compiles end.
                for (_, factor, image, hash) in &photo.sizes {
                    for step in 0..4 {
                        let r = dragged(edit, recipe, slider, step);
                        rig.frame(image, *hash, adjustments(&photo, &r, base_scale * factor, true));
                    }
                }
                rig.frame(&full_image, full_hash, adjustments(&photo, recipe, base_scale, false));
                settle_compiles();
                // Modes: full, full_aa (identical: the idle spread), r07, r05.
                let modes: [(&str, usize); 4] = [("full", 0), ("full_aa", 0), ("r07", 1), ("r05", 2)];
                let mut drag: Vec<Vec<f64>> = vec![Vec::new(); modes.len()];
                let mut first: Vec<Vec<f64>> = vec![Vec::new(); modes.len()];
                // Release after a block: the settled full frame, its blur
                // cache kept (after full drags) or lost (after reduced ones).
                let mut release: Vec<Vec<f64>> = vec![Vec::new(); modes.len()];
                let mut memory = vec![(0usize, 0usize); modes.len()];
                let load_before = loadavg();
                for round in 0..rounds {
                    let order: Vec<usize> = if round % 2 == 0 {
                        (0..modes.len()).collect()
                    } else {
                        (0..modes.len()).rev().collect()
                    };
                    for m in order {
                        let (_, size) = modes[m];
                        let (_, factor, image, hash) = &photo.sizes[size];
                        for step in 0..8 {
                            let r = dragged(edit, recipe, slider, step + round);
                            let t = rig.frame(
                                image,
                                *hash,
                                adjustments(&photo, &r, base_scale * factor, true),
                            );
                            if step == 0 {
                                first[m].push(t);
                            } else if step >= 2 {
                                drag[m].push(t);
                            }
                        }
                        memory[m] = rig.bytes();
                        let r = dragged(edit, recipe, slider, 7 + round);
                        release[m].push(rig.frame(
                            &full_image,
                            full_hash,
                            adjustments(&photo, &r, base_scale, false),
                        ));
                    }
                }
                let load_after = loadavg();
                for (m, (name, size)) in modes.iter().enumerate() {
                    let (_, _, image, _) = &photo.sizes[*size];
                    emit(
                        &out,
                        json!({"probe":"2b","photo":photo.name,"edit":edit,"slider":slider,"mode":name,
                            "size":[image.width(),image.height()],"forced":format!("{:#x}", forced),
                            "n":drag[m].len(),
                            "drag_p50":quantile(drag[m].clone(),0.5),"drag_p95":quantile(drag[m].clone(),0.95),
                            "first_p50":quantile(first[m].clone(),0.5),
                            "release_p50":quantile(release[m].clone(),0.5),"release_p95":quantile(release[m].clone(),0.95),
                            "blur_bytes":memory[m].0,"upload_bytes":memory[m].1,
                            "load_before":load_before,"load_after":load_after}),
                    );
                }
                SF2_FORCE_FEATURES.store(usize::MAX, Ordering::Relaxed);
            }
        }

        // ---- Candidate 3: tone split stage cache --------------------------
        if wants("c") {
            for (edit, recipe) in &edits[1..] {
                // Slot A: normal main pass; slot B: main pass with a cached X.
                let a = Rig::new(&context);
                let b = Rig::new(&context);
                let forced = serving(&adjustments(&photo, recipe, base_scale, true));
                SF2_FORCE_FEATURES.store(forced, Ordering::Relaxed);
                for step in 0..4 {
                    let r = dragged(edit, recipe, "highlights", step);
                    a.frame(&full_image, full_hash, adjustments(&photo, &r, base_scale, true));
                }
                settle_compiles();
                SF2_CACHED_X.store(true, Ordering::Relaxed);
                for step in 0..4 {
                    let r = dragged(edit, recipe, "highlights", step);
                    b.frame(&full_image, full_hash, adjustments(&photo, &r, base_scale, true));
                }
                settle_compiles();
                SF2_CACHED_X.store(false, Ordering::Relaxed);
                // (name, rig, parts skipped, slider): skipping part 1 serves a
                // tone slider, parts 1 and 2 a colour slider.
                let modes: [(&str, &Rig, usize, &str); 6] = [
                    ("full", &a, 0, "highlights"),
                    ("full_aa", &a, 0, "highlights"),
                    ("skip1", &a, 1, "highlights"),
                    ("skip12", &a, 2, "vibrance"),
                    ("cachedx", &b, 0, "highlights"),
                    ("skip1_cachedx", &b, 1, "highlights"),
                ];
                let mut times: Vec<Vec<f64>> = vec![Vec::new(); modes.len()];
                let load_before = loadavg();
                // Every mode in turn, frame by frame (no cache changes between
                // them); the first two rounds warm up.
                for frame in 0..(rounds * 6 + 2) {
                    for (m, (_, rig, skip, slider)) in modes.iter().enumerate() {
                        // A skipped part reads the tile the last full frame
                        // of this rig wrote.
                        SF2_SKIP_SPLIT.store(*skip, Ordering::Relaxed);
                        let r = dragged(edit, recipe, slider, frame);
                        let t = rig.frame(&full_image, full_hash, adjustments(&photo, &r, base_scale, true));
                        SF2_SKIP_SPLIT.store(0, Ordering::Relaxed);
                        if frame >= 2 {
                            times[m].push(t);
                        }
                    }
                }
                let load_after = loadavg();
                let ratio = |m: usize| {
                    quantile(
                        times[m].iter().zip(&times[0]).map(|(t, f)| t / f).collect(),
                        0.5,
                    )
                };
                for (m, (name, _, skip, slider)) in modes.iter().enumerate() {
                    emit(
                        &out,
                        json!({"probe":"3","photo":photo.name,"edit":edit,"mode":name,"skip":skip,"slider":slider,
                            "size":[fw,fh],"forced":format!("{:#x}", forced),"n":times[m].len(),
                            "p50":quantile(times[m].clone(),0.5),"p95":quantile(times[m].clone(),0.95),
                            "ratio_to_full_p50":ratio(m),
                            "load_before":load_before,"load_after":load_after}),
                    );
                }
                SF2_FORCE_FEATURES.store(usize::MAX, Ordering::Relaxed);
            }
        }

        // ---- HLSH_V30 in the served superset: Exposure at HL = SH = 0 ------
        if wants("tax") {
            let recipe = &edits[0].1;
            let rig = Rig::new(&context);
            let probe = adjustments(&photo, recipe, base_scale, true);
            let exact = preview_features(&probe);
            let served = serving(&probe);
            let without = served & !HLSH_V30_FEATURE;
            let variants = [("exact", exact), ("serving", served), ("serving_minus_hlsh30", without), ("serving_aa", served)];
            for (_, f) in &variants {
                SF2_FORCE_FEATURES.store(*f, Ordering::Relaxed);
                for step in 0..3 {
                    let r = dragged("default", recipe, "exposure", step);
                    rig.frame(&full_image, full_hash, adjustments(&photo, &r, base_scale, true));
                }
            }
            settle_compiles();
            let mut times: Vec<Vec<f64>> = vec![Vec::new(); variants.len()];
            let load_before = loadavg();
            for frame in 0..(rounds * 6 + 2) {
                for (m, (_, f)) in variants.iter().enumerate() {
                    SF2_FORCE_FEATURES.store(*f, Ordering::Relaxed);
                    let r = dragged("default", recipe, "exposure", frame);
                    let t = rig.frame(&full_image, full_hash, adjustments(&photo, &r, base_scale, true));
                    if frame >= 2 {
                        times[m].push(t);
                    }
                }
            }
            SF2_FORCE_FEATURES.store(usize::MAX, Ordering::Relaxed);
            let load_after = loadavg();
            for (m, (name, f)) in variants.iter().enumerate() {
                let ratio = quantile(
                    times[m].iter().zip(&times[0]).map(|(t, e)| t / e).collect(),
                    0.5,
                );
                emit(
                    &out,
                    json!({"probe":"tax","photo":photo.name,"variant":name,"features":format!("{:#x}", f),
                        "n":times[m].len(),"p50":quantile(times[m].clone(),0.5),"p95":quantile(times[m].clone(),0.95),
                        "ratio_to_exact_p50":ratio,"load_before":load_before,"load_after":load_after}),
                );
            }
        }

        // ---- The served superset against each edit's exact variant ---------
        if wants("tax2") {
            for (edit, recipe) in &edits[1..] {
                let rig = Rig::new(&context);
                let probe = adjustments(&photo, recipe, base_scale, true);
                let variants = [
                    ("exact", preview_features(&probe)),
                    ("serving", serving(&probe)),
                    ("exact_aa", preview_features(&probe)),
                ];
                for (_, f) in &variants {
                    SF2_FORCE_FEATURES.store(*f, Ordering::Relaxed);
                    for step in 0..3 {
                        let r = dragged(edit, recipe, "highlights", step);
                        rig.frame(&full_image, full_hash, adjustments(&photo, &r, base_scale, true));
                    }
                }
                settle_compiles();
                let mut times: Vec<Vec<f64>> = vec![Vec::new(); variants.len()];
                let load_before = loadavg();
                for frame in 0..(rounds * 6 + 2) {
                    for (m, (_, f)) in variants.iter().enumerate() {
                        SF2_FORCE_FEATURES.store(*f, Ordering::Relaxed);
                        let r = dragged(edit, recipe, "highlights", frame);
                        let t = rig.frame(&full_image, full_hash, adjustments(&photo, &r, base_scale, true));
                        if frame >= 2 {
                            times[m].push(t);
                        }
                    }
                }
                SF2_FORCE_FEATURES.store(usize::MAX, Ordering::Relaxed);
                for (m, (name, f)) in variants.iter().enumerate() {
                    let ratio = quantile(
                        times[m].iter().zip(&times[0]).map(|(t, e)| t / e).collect(),
                        0.5,
                    );
                    emit(
                        &out,
                        json!({"probe":"tax2","photo":photo.name,"edit":edit,"variant":name,"features":format!("{:#x}", f),
                            "n":times[m].len(),"p50":quantile(times[m].clone(),0.5),"p95":quantile(times[m].clone(),0.95),
                            "ratio_to_exact_p50":ratio,"load_before":load_before,"load_after":loadavg()}),
                    );
                }
            }
        }

        // ---- Crops: 0.7x and 0.5x drag frames upscaled as the display does --
        if wants("crops")
            && let Some(dir) = &out
        {
            for (edit, recipe) in [&edits[0], &edits[2]] {
                let rig = Rig::new(&context);
                let forced = serving(&adjustments(&photo, recipe, base_scale, true));
                SF2_FORCE_FEATURES.store(forced, Ordering::Relaxed);
                let settled = rig.pixels(&full_image, full_hash, adjustments(&photo, recipe, base_scale, false));
                {
                    let mean = |img: &image::RgbaImage| {
                        let mut s = [0f64; 4];
                        for p in img.pixels() {
                            for c in 0..4 {
                                s[c] += f64::from(p[c]);
                            }
                        }
                        let n = (img.width() * img.height()) as f64;
                        s.map(|v| v / n)
                    };
                    let input = full_image.to_rgb32f();
                    let mut sum = [0f64; 3];
                    for p in input.pixels() {
                        for c in 0..3 {
                            sum[c] += f64::from(p[c]);
                        }
                    }
                    let n = (input.width() * input.height()) as f64;
                    emit(
                        &out,
                        json!({"probe":"crops_check","photo":photo.name,"edit":edit,
                            "input_mean":sum.map(|v| v / n),"settled_mean_rgba":mean(&settled)}),
                    );
                }
                let mut frames = vec![("full", settled.clone())];
                for (name, factor, image, hash) in &photo.sizes[1..] {
                    // Render twice: the first builds the size's caches.
                    rig.pixels(image, *hash, adjustments(&photo, recipe, base_scale * factor, true));
                    let small = rig.pixels(image, *hash, adjustments(&photo, recipe, base_scale * factor, true));
                    // Tone and local contrast: the full frame reduced to
                    // this size against the reduced frame.
                    let reduced_full = image::imageops::resize(
                        &settled,
                        small.width(),
                        small.height(),
                        image::imageops::FilterType::Triangle,
                    );
                    let up = image::imageops::resize(
                        &small,
                        settled.width(),
                        settled.height(),
                        image::imageops::FilterType::Triangle,
                    );
                    let diff = |a: &image::RgbaImage, b: &image::RgbaImage| {
                        let (mut abs, mut signed, mut n) = (0f64, 0f64, 0f64);
                        let mut over4 = 0f64;
                        for (p, q) in a.pixels().zip(b.pixels()) {
                            for c in 0..3 {
                                let d = f64::from(p[c]) - f64::from(q[c]);
                                abs += d.abs();
                                signed += d;
                                n += 1.0;
                                if d.abs() > 4.0 {
                                    over4 += 1.0;
                                }
                            }
                        }
                        (abs / n, signed / n, over4 / n)
                    };
                    let (tone_abs, tone_signed, tone_over4) = diff(&small, &reduced_full);
                    let (soft_abs, _, soft_over4) = diff(&up, &settled);
                    emit(
                        &out,
                        json!({"probe":"crops","photo":photo.name,"edit":edit,"mode":name,
                            "tone_mean_abs":tone_abs,"tone_mean_signed":tone_signed,"tone_share_over4":tone_over4,
                            "upscaled_mean_abs":soft_abs,"upscaled_share_over4":soft_over4}),
                    );
                    frames.push((name, up));
                }
                SF2_FORCE_FEATURES.store(usize::MAX, Ordering::Relaxed);
                let (w, h) = settled.dimensions();
                let (cw, ch) = (480u32, 320u32);
                for (spot, (fx, fy)) in [("centre", (0.5f32, 0.5f32)), ("third", (0.33, 0.4))] {
                    let x = ((w as f32 * fx) as u32).saturating_sub(cw / 2).min(w - cw);
                    let y = ((h as f32 * fy) as u32).saturating_sub(ch / 2).min(h - ch);
                    let mut sheet = image::RgbaImage::new(cw * 3 + 8, ch);
                    for (i, (_, frame)) in frames.iter().enumerate() {
                        let crop = image::imageops::crop_imm(frame, x, y, cw, ch).to_image();
                        image::imageops::replace(&mut sheet, &crop, i64::from(i as u32 * (cw + 4)), 0);
                    }
                    sheet
                        .save(dir.join(format!("{}_{}_{}_full-r07-r05.png", photo.name, edit, spot)))
                        .unwrap();
                    let big = image::imageops::resize(
                        &sheet,
                        sheet.width() * 2,
                        sheet.height() * 2,
                        image::imageops::FilterType::Nearest,
                    );
                    big.save(dir.join(format!("{}_{}_{}_full-r07-r05_x2.png", photo.name, edit, spot)))
                        .unwrap();
                }
            }
        }
    }
    emit(&out, json!({"probe":"end","load":loadavg()}));
}

#[test]
#[ignore = "SLIDEFAST2 diagnostics"]
fn slidefast2_debug() {
    let Ok(raws) = std::env::var("SF2_RAWS") else {
        return;
    };
    let path = raws.split(',').next().unwrap();
    let photo = load_photo(path, 1920);
    let context = GpuContext::headless().unwrap();
    let (_, _, image, hash) = photo.sizes[0].clone();
    let scale = image.width().max(image.height()) as f32 / photo.full_long as f32;
    let recipe = with(&new_raw_edit(), json!({"highlights": -60, "shadows": 50}));
    let mean = |img: &image::RgbaImage| {
        let mut s = [0f64; 4];
        for p in img.pixels() {
            for c in 0..4 {
                s[c] += f64::from(p[c]);
            }
        }
        let n = (img.width() * img.height()) as f64;
        s.map(|v| v / n)
    };
    for (label, base_look, proxy, shader) in [
        ("plain export", false, false, ReadbackShader::Export),
        ("base look export", true, false, ReadbackShader::Export),
        ("base look+proxy export", true, true, ReadbackShader::Export),
        ("base look+proxy display", true, true, ReadbackShader::Display),
        ("plain display", false, false, ReadbackShader::Display),
    ] {
        let rig = Rig::new(&context);
        let mut adjustments = crate::image_processing::get_all_adjustments_from_json(&recipe, true, None);
        if base_look {
            rawtonic_engine::baseline_exposure::apply_base_look(
                &mut adjustments.global,
                &photo.path,
                photo.measures.as_ref(),
                None,
            );
        }
        adjustments.global.detail_scale = scale;
        if proxy {
            adjustments.uniforms.set_tone_proxy(crate::image_processing::ToneProxyMeasures {
                anchors: None,
                guard_step: Some(1.0),
            });
        }
        let pixels = process_and_get_dynamic_image_inner(
            &rig.context,
            &rig.slot,
            &rig.cache,
            RenderSource::Image { image: &image, transform_hash: hash },
            RenderRequest { adjustments, mask_bitmaps: &[], lut: None, roi: None },
            "apply_adjustments",
            RenderOutputPrecision::EightBit,
            false,
            None,
            None,
            shader,
        )
        .unwrap()
        .to_rgba8();
        println!("SF2DBG {label}: mean {:?}", mean(&pixels));
    }
    // Parts dispatched per display frame.
    let rig = Rig::new(&context);
    for skip in [0usize, 1, 2, 0] {
        SF2_SKIP_SPLIT.store(skip, Ordering::Relaxed);
        let before = SF2_PARTS_RUN.load(Ordering::Relaxed);
        let r = dragged("x", &recipe, "highlights", skip);
        let t = rig.frame(&image, hash, adjustments(&photo, &r, scale, true));
        println!(
            "SF2DBG skip {skip}: parts run {} in {t:.2} ms",
            SF2_PARTS_RUN.load(Ordering::Relaxed) - before
        );
    }
    SF2_SKIP_SPLIT.store(0, Ordering::Relaxed);
}
