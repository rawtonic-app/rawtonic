//! A perspective drag with spots keeps just the input of the full-size
//! warp. Every output still goes through fringe and resize at its usual size.
use super::*;
use rawtonic_engine::{face_retouch, lightroom_retouch, negative, spot_removal, warp_gpu};

pub(crate) struct DragSource {
    decode: std::sync::Weak<DynamicImage>,
    raw: bool,
    recipe: Value,
    pub(crate) upload: warp_gpu::DragSource,
    #[cfg(test)]
    identity: Arc<()>,
}

// Compare the hydrated recipe verbatim apart from the perspective axes.
// Missing spot frames and pending imports use today's geometry, as can a
// face placement or a patch with a generated mask. Leave those to the full
// path, as well as negatives (which need separate positive measurements).
fn key(recipe: &Value) -> Option<Value> {
    if !spot_removal::has_spots(recipe)
        || recipe["spots"]
            .as_array()?
            .iter()
            .any(|s| !s["frame"]["warp"].is_object() || s.get(lightroom_retouch::PENDING).is_some())
        || recipe["aiPatches"].as_array().is_some_and(|patches| {
            patches
                .iter()
                .any(|p| p["patchData"]["mask"].as_str().is_none_or(str::is_empty))
        })
        || face_retouch::is_active(recipe)
        || negative::is_active(recipe)
    {
        return None;
    }
    let mut key = recipe.clone();
    for axis in [geometry::TRANSFORM_VERTICAL, geometry::TRANSFORM_HORIZONTAL] {
        key.as_object_mut()?.remove(axis.name());
    }
    Some(key)
}

pub(super) fn enabled(
    develop: &DevelopSession,
    dragging: bool,
    memory: u64,
    pressure: bool,
) -> bool {
    let keep = dragging && memory > (8 << 30) && !pressure;
    if !keep {
        *lock_recover(&develop.drag_source) = None;
    }
    keep
}

pub(super) fn preview(
    develop: &DevelopSession,
    loaded: &LoadedImage,
    recipe: &Value,
    dim: u32,
) -> Result<Option<preview_cache::PreviewBase>, String> {
    let Some(decode) = loaded.image.as_rgb32f() else {
        return Ok(None);
    };
    let params = image_processing::geometry_params_for(recipe, loaded.is_raw);
    if !params.gpu_warp
        || image_processing::is_geometry_identity(&params)
        || !warp_gpu::runs_for(decode.width(), decode.height())
    {
        return Ok(None);
    }
    let Some(recipe_key) = key(recipe) else {
        return Ok(None);
    };
    // Unlike the normal path we do not replace the previous full-size
    // outputs. Retire them before adding another full-size input.
    if lock_recover(&develop.drag_source).is_none() {
        *lock_recover(&develop.full_transformed_cache) = None;
        *lock_recover(&develop.patched_warped_cache) = None;
    }
    let mut slot = lock_recover(&develop.drag_source);
    let old = slot.take();
    let source = Arc::downgrade(&loaded.image);
    let kept = if let Some(hit) =
        old.filter(|s| s.decode.ptr_eq(&source) && s.raw == loaded.is_raw && s.recipe == recipe_key)
    {
        hit
    } else {
        let healed = rawtonic_engine::image_loader::composite_patches_on_source(
            &loaded.image,
            recipe,
            loaded.is_raw,
        )
        .map_err(|e| format!("Failed to composite AI patches: {e}"))?;
        let Some(rgb) = healed.as_rgb32f() else {
            return Ok(None);
        };
        DragSource {
            #[cfg(test)]
            identity: Arc::new(()),
            decode: source,
            raw: loaded.is_raw,
            recipe: recipe_key,
            upload: warp_gpu::DragSource::upload(rgb, recipe)?,
        }
    };
    let warped = kept.upload.warp(decode, &params)?;
    *slot = Some(kept);
    drop(slot);
    let (frame, unscaled_crop_offset) =
        rawtonic_engine::adjustment_utils::apply_transformations_after_warp(
            Cow::Owned(warped),
            recipe,
        )?;
    let width = frame.width();
    let image = shared_preview_at_resolution(&Arc::new(frame.into_owned()), dim);
    Ok(Some(preview_cache::PreviewBase {
        scale: image.width() as f32 / width.max(1) as f32,
        image,
        unscaled_crop_offset,
        measures: None,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn recipe() -> Value {
        json!({"renderVersion":26,"transformVertical":15,"autoCaVersion":2,
            "spots":[{"mode":"clone","frame":{"warp":{}},"x":80,"y":90,
                "radius":16,"sourceX":160,"sourceY":110},
                {"mode":"heal","frame":{"warp":{}},"x":30,"y":60,
                "radius":8,"sourceX":90,"sourceY":100,
                "points":[{"x":30,"y":60},{"x":35,"y":70}]}]})
    }

    #[test]
    fn only_perspective_changes_keep_the_same_retouched_input() {
        let a = recipe();
        let before = key(&a).unwrap();
        let mut edit = a.clone();
        edit["transformVertical"] = json!(-20);
        edit["transformHorizontal"] = json!(8);
        assert_eq!(key(&edit).unwrap(), before);
        for (path, value) in [
            ("/spots/0/x", json!(88)),
            ("/spots/0/sourceX", json!(100)),
            ("/spots/0/frame/warp", json!({"transformVertical":30})),
            ("/spots/1/points/0/y", json!(30)),
            ("/spots/0/mode", json!("heal")),
        ] {
            let mut changed = edit.clone();
            *changed.pointer_mut(path).unwrap() = value;
            assert_ne!(key(&changed).unwrap(), before);
        }
        let removed = edit["spots"].as_array_mut().unwrap().remove(0);
        assert_ne!(key(&edit).unwrap(), before);
        edit["spots"].as_array_mut().unwrap().insert(0, removed);
        assert_eq!(key(&edit).unwrap(), before);
        let mut red = a.clone();
        red["redEyes"] = json!([{"x":0.42,"y":0.36,"radiusX":0.03,"radiusY":0.04}]);
        let first = key(&red).unwrap();
        assert_ne!(first, before);
        red["redEyes"][0]["x"] = json!(0.5);
        assert_ne!(key(&red).unwrap(), first);
        {
            let mut changed = a.clone();
            changed["aiPatches"] = json!([{"patchData":{"mask":"a","color":"b"}}]);
            let first = key(&changed).unwrap();
            assert_ne!(first, before);
            changed["aiPatches"][0]["patchData"]["color"] = json!("c");
            assert_ne!(key(&changed).unwrap(), first);
        }
        edit["spots"][0]["frame"] = json!({});
        assert!(key(&edit).is_none());
        edit["spots"][0].as_object_mut().unwrap().remove("frame");
        assert!(key(&edit).is_none());
        for extra in [
            json!({"aiPatches":[{"patchData":{"color":"data"}}]}),
            json!({"negative":{"version":1,"enabled":true,"type":"color","base":[0.7,0.42,0.25],"highlight":[0.05,0.03,0.017]}}),
        ] {
            let mut changed = a.clone();
            changed
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            assert!(key(&changed).is_none());
        }
    }

    #[test]
    fn memory_must_be_known_and_above_eight_gib() {
        let dev = DevelopSession::default();
        assert!(!enabled(&dev, true, 0, false));
        assert!(!enabled(&dev, true, 8 << 30, false));
        assert!(enabled(&dev, true, 9 << 30, false));
        assert!(!enabled(&dev, true, 9 << 30, true));
    }

    #[test]
    #[ignore = "requires a GPU"]
    fn a_drag_matches_fresh_frames_across_edits_and_releases_its_upload() {
        let _ctx = gpu_processing::GpuContext::headless().unwrap();
        let dev = DevelopSession::default();
        let mut loaded = LoadedImage {
            image: Arc::new(DynamicImage::ImageRgb32F(image::Rgb32FImage::from_fn(
                320,
                240,
                |x, y| {
                    image::Rgb([
                        x as f32 / 320.,
                        y as f32 / 240.,
                        ((x + y) % 13) as f32 / 14.,
                    ])
                },
            ))),
            path: "virtual.dng".into(),
            is_raw: true,
            decode: None,
            preview_decode: None,
            decoder: None,
            ai_denoise: None,
            measures: None,
        };
        let compare = |photo: &LoadedImage, a: &Value| {
            let got = preview(&dev, photo, a, 180).unwrap().unwrap();
            let fresh =
                generate_shared_transformed_preview(&DevelopSession::default(), photo, a, 180, 1)
                    .unwrap();
            assert_eq!(got.scale, fresh.scale);
            assert_eq!(got.unscaled_crop_offset, fresh.unscaled_crop_offset);
            assert!(got.image.as_bytes() == fresh.image.as_bytes());
            assert_eq!(dev.releasable_reduction_bytes(), 320 * 240 * 12);
        };
        let mut a = recipe();
        compare(&loaded, &a);
        let upload = || Arc::clone(&lock_recover(&dev.drag_source).as_ref().unwrap().identity);
        let first = upload();
        a["transformVertical"] = json!(23);
        compare(&loaded, &a);
        assert!(Arc::ptr_eq(&first, &upload()));
        a["spots"][0]["sourceX"] = json!(190);
        compare(&loaded, &a);
        assert!(!Arc::ptr_eq(&first, &upload()));
        a["spots"][0]["x"] = json!(130);
        compare(&loaded, &a);
        a["spots"].as_array_mut().unwrap().remove(0);
        compare(&loaded, &a);
        compare(&loaded, &recipe());
        loaded.image = Arc::new(DynamicImage::new_rgb32f(320, 240));
        compare(&loaded, &recipe());
        dev.invalidate(Scope::OtherPhoto);
        assert!(lock_recover(&dev.drag_source).is_none());
        for (drag, pressure) in [(false, false), (true, true)] {
            compare(&loaded, &recipe());
            assert!(!enabled(&dev, drag, 16 << 30, pressure));
            assert!(lock_recover(&dev.drag_source).is_none());
        }
        compare(&loaded, &recipe());
        dev.release_reduction();
        assert!(lock_recover(&dev.drag_source).is_none());
        let mut unframed = recipe();
        unframed["spots"][0]["frame"] = Value::Null;
        assert!(preview(&dev, &loaded, &unframed, 180).unwrap().is_none());
    }
}
