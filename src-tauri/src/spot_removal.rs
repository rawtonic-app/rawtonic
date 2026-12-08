//! Desktop glue for `rawtonic_engine::spot_removal` (ADR 0009): the Tauri commands
//! and app-state access stay here, the logic lives in the engine crate.
pub use rawtonic_engine::spot_removal::*;

use crate::state::develop::DevelopSession;
use serde_json::Value;

/// What a new spot on the open photo becomes (`find_spot_source`).
#[derive(serde::Serialize)]
pub struct SpotPlan {
    /// The automatic source (mask frame); `None` with `fill`.
    source: Option<(f64, f64)>,
    /// Remove's fill instead of a heal: the spot crosses strong edges.
    fill: bool,
}

/// The automatic source for a spot about to be placed on the open photo:
/// mask-frame centre and radius in, mask-frame source centre out (the
/// recipe's existing patches and spots already applied). With `points`
/// (two or more), a brush stroke along them: where its first point copies
/// from. With `fill_across_edges` (a heal spot in the default mode), a spot
/// that crosses strong edges (`crosses_edges`) gets no source and `fill`:
/// the editor fills it with Remove instead.
#[tauri::command]
pub async fn find_spot_source(
    x: f64,
    y: f64,
    radius: f64,
    points: Option<Vec<StrokePoint>>,
    js_adjustments: Value,
    fill_across_edges: Option<bool>,
    state: tauri::State<'_, crate::app_state::AppState>,
) -> Result<SpotPlan, String> {
    let (source, is_raw) = crate::editor_preview::original_source(&state).await?;
    tokio::task::spawn_blocking(move || {
        // Spots heal a film negative's positive (`prepare_render_base`).
        let base = rawtonic_engine::image_loader::composite_patches_on_source(
            &source,
            &js_adjustments,
            is_raw,
        )
        .map_err(|e| e.to_string())?;
        let points = points.filter(|p| p.len() >= 2);
        if fill_across_edges == Some(true)
            && crosses_edges(
                &base,
                &js_adjustments,
                x,
                y,
                radius,
                points.as_deref().unwrap_or(&[]),
            )
        {
            return Ok(SpotPlan {
                source: None,
                fill: true,
            });
        }
        match points {
            Some(points) => find_stroke_source(&base, &js_adjustments, &points, radius),
            None => find_source(&base, &js_adjustments, x, y, radius),
        }
        .map(|source| SpotPlan {
            source: Some(source),
            fill: false,
        })
        .ok_or_else(|| "No source area fits around this spot".to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// What "Find another source" found (`find_another_spot_source`).
#[derive(serde::Serialize, Debug, Clone, Copy, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SpotSource {
    x: f64,
    y: f64,
}

/// "Find another source" (Lightroom's `/`, the spot list's button and the
/// settings' item) for the heal or clone spot `spotId` on the open photo:
/// its next automatic source in the mask frame, never where it copies from
/// now nor any of `excluded` (the centres `{x, y}` earlier presses on this
/// spot turned down), searched without the spot and its healed pixels
/// (`rawtonic_engine::spot_removal::find_another_source`). `{x, y}`, or
/// null when no other source fits; the spot then keeps its source.
#[tauri::command]
pub async fn find_another_spot_source(
    spot_id: String,
    excluded: Option<Vec<StrokePoint>>,
    js_adjustments: Value,
    state: tauri::State<'_, crate::app_state::AppState>,
) -> Result<Option<SpotSource>, String> {
    find_another_source_for(
        FindAnotherArgs {
            spot_id,
            excluded,
            js_adjustments,
        },
        &state,
    )
    .await
}

/// `find_another_spot_source` with its arguments together (see
/// `FindAnotherArgs`).
async fn find_another_source_for(
    args: FindAnotherArgs,
    state: &tauri::State<'_, crate::app_state::AppState>,
) -> Result<Option<SpotSource>, String> {
    let FindAnotherArgs {
        spot_id,
        excluded,
        js_adjustments,
    } = args;
    let (source, _) = crate::editor_preview::original_source(state).await?;
    tokio::task::spawn_blocking(move || {
        let base = search_base(&source, &js_adjustments, &spot_id)?;
        Ok(find_another_source(
            &base,
            &js_adjustments,
            &spot_id,
            &excluded_centres(excluded),
        )
        .map(|(x, y)| SpotSource { x, y }))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// The photo `find_another_spot_source` searches on: the recipe composited
/// up to the spot `spot_id` (the spots before it in the list), the stage at
/// which `apply_spots` renders it. Its own healed pixels and later spots'
/// repairs, which do not exist yet when it copies its source, never take
/// part in the choice.
pub fn search_base(
    source: &image::DynamicImage,
    js_adjustments: &Value,
    spot_id: &str,
) -> Result<image::DynamicImage, String> {
    let without = rawtonic_engine::spot_removal::spots_before(js_adjustments, spot_id);
    crate::image_loader::composite_patches_on_image(source, &without).map_err(|e| e.to_string())
}

/// The arguments of `find_another_spot_source` as the frontend sends them
/// (`src/utils/spotSource.ts`): the command's own arguments, so a test can
/// read the exact JSON back.
#[derive(serde::Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct FindAnotherArgs {
    pub spot_id: String,
    pub excluded: Option<Vec<StrokePoint>>,
    #[serde(default)]
    pub js_adjustments: Value,
}

/// The mask-frame centres turned down before, as pairs.
pub fn excluded_centres(excluded: Option<Vec<StrokePoint>>) -> Vec<(f64, f64)> {
    excluded
        .unwrap_or_default()
        .iter()
        .map(|p| (p.x, p.y))
        .collect()
}

/// Visualize Spots for the open photo: a JPEG of the band-pass view of the
/// displayed (transformed, cropped) photo with its spots applied, at most
/// `max_edge` pixels long. The band-pass is cached per photo state, so the
/// sensitivity slider only re-thresholds.
#[tauri::command]
pub async fn visualize_spots(
    sensitivity: f64,
    max_edge: u32,
    js_adjustments: Value,
    state: tauri::State<'_, crate::app_state::AppState>,
    develop: tauri::State<'_, DevelopSession>,
) -> Result<tauri::ipc::Response, String> {
    let (source, is_raw) = crate::editor_preview::original_source(&state).await?;
    let key = {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        (std::sync::Arc::as_ptr(&source) as usize).hash(&mut hasher);
        crate::cache_utils::calculate_transform_hash(&js_adjustments).hash(&mut hasher);
        crate::cache_utils::calculate_patched_warped_hash(&js_adjustments).hash(&mut hasher);
        max_edge.hash(&mut hasher);
        hasher.finish()
    };
    let cached = band_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .filter(|(k, _)| *k == key)
        .map(|(_, band)| band.clone());
    let band = match cached {
        Some(band) => band,
        None => {
            let warped = crate::editor_preview::get_cached_full_warped_image(
                &state,
                &develop,
                &source,
                is_raw,
                &js_adjustments,
            )?;
            let adjustments = js_adjustments.clone();
            let band = tokio::task::spawn_blocking(move || {
                let (transformed, _) = crate::adjustment_utils::apply_spatial_transformations(
                    warped.as_ref(),
                    &adjustments,
                );
                std::sync::Arc::new(spot_band_pass(&transformed, max_edge))
            })
            .await
            .map_err(|e| e.to_string())?;
            *band_cache().lock().unwrap_or_else(|e| e.into_inner()) = Some((key, band.clone()));
            band
        }
    };
    let view = visualize(&band.0, band.1, sensitivity);
    let mut jpeg = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageLuma8(view)
        .write_to(&mut jpeg, image::ImageFormat::Jpeg)
        .map_err(|e| e.to_string())?;
    Ok(tauri::ipc::Response::new(jpeg.into_inner()))
}

/// What Find Dust found on the open photo (`find_dust`).
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FoundDust {
    /// With `apply`: heal spots for `adjustments.spots` (the editor gives
    /// each its id and settings); otherwise the spots to preview (mask-frame
    /// centre and radius).
    pub spots: Vec<Value>,
    /// Whether faces were left out (the face models are installed).
    pub faces_checked: bool,
}

type DustCache = std::sync::Mutex<
    Option<(
        u64,
        std::sync::Arc<rawtonic_engine::dust::DustAnalysis>,
        bool,
    )>,
>;

fn dust_cache() -> &'static DustCache {
    static CACHE: std::sync::OnceLock<DustCache> = std::sync::OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// The face boxes of `base` (base pixels, x0, y0, x1, y1) when the face
/// models are installed (Find Dust never downloads them), else None.
async fn face_boxes(
    app_handle: &tauri::AppHandle,
    base: std::sync::Arc<image::DynamicImage>,
    is_raw: bool,
) -> Option<Vec<[f64; 4]>> {
    let models = crate::ai_faces::models(app_handle, false).await.ok()?;
    tokio::task::spawn_blocking(move || {
        let long = base.width().max(base.height());
        let scale = (1600.0 / f64::from(long)).min(1.0);
        let small = if scale < 1.0 {
            base.resize(
                (f64::from(base.width()) * scale).round() as u32,
                (f64::from(base.height()) * scale).round() as u32,
                image::imageops::FilterType::Triangle,
            )
        } else {
            (*base).clone()
        };
        let image = rawtonic_faces::recipe::display_rgb8(&small, is_raw);
        let found = models.detect(&image).ok()?;
        Some(
            found
                .iter()
                .map(|d| {
                    let [x, y, w, h] = d.bbox.map(|v| f64::from(v) / scale);
                    [x, y, x + w, y + h]
                })
                .collect(),
        )
    })
    .await
    .ok()
    .flatten()
}

/// Find Dust (Lightroom's Dust > Apply) on the open photo: the dust spots
/// at `sensitivity` where the photo shows them, not on spots it has
/// (`rawtonic_engine::dust`). The analysis is cached per photo state, so
/// moving the sensitivity only filters. With `apply`, the spots get their
/// automatic sources and their sensor position (`dust`) for syncing.
#[tauri::command]
pub async fn find_dust(
    sensitivity: f64,
    apply: bool,
    js_adjustments: Value,
    state: tauri::State<'_, crate::app_state::AppState>,
    app_handle: tauri::AppHandle,
) -> Result<FoundDust, String> {
    let loaded = crate::image_loader::original_image(&state.source).await?;
    let (source, is_raw, path) = (loaded.image, loaded.is_raw, loaded.path);
    let key = {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        (std::sync::Arc::as_ptr(&source) as usize).hash(&mut hasher);
        for retouch in ["aiPatches", "spots", "redEyes"] {
            js_adjustments[retouch].to_string().hash(&mut hasher);
        }
        hasher.finish()
    };
    let cached = dust_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .filter(|(k, ..)| *k == key)
        .map(|(_, analysis, faces)| (analysis.clone(), *faces));
    // The photo with its patches and spots: what the analysis and the
    // sources look at (healed dust is not found again).
    let base = if cached.is_none() || apply {
        let (source, adjustments) = (source.clone(), js_adjustments.clone());
        let base = tokio::task::spawn_blocking(move || {
            crate::image_loader::composite_patches_on_image(&source, &adjustments)
                .map(std::sync::Arc::new)
                .map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| e.to_string())??;
        Some(base)
    } else {
        None
    };
    let (analysis, faces_checked) = match (cached, &base) {
        (Some(found), _) => found,
        (None, None) => return Err("No photo analysis".into()),
        (None, Some(base)) => {
            // Faces as decoded: the patches do not move them.
            let faces = face_boxes(&app_handle, source.clone(), is_raw).await;
            let checked = faces.is_some();
            let base = base.clone();
            let analysis = tokio::task::spawn_blocking(move || {
                std::sync::Arc::new(rawtonic_engine::dust::analyse(
                    &base,
                    !is_raw,
                    faces.as_deref().unwrap_or_default(),
                ))
            })
            .await
            .map_err(|e| e.to_string())?;
            *dust_cache().lock().unwrap_or_else(|e| e.into_inner()) =
                Some((key, analysis.clone(), checked));
            (analysis, checked)
        }
    };
    tokio::task::spawn_blocking(move || {
        let found = rawtonic_engine::dust::placed(&analysis, sensitivity, &js_adjustments);
        let spots = if let Some(base) = base.filter(|_| apply) {
            let (source_path, _) = rawtonic_export::sidecars::parse_virtual_path(&path);
            let bytes = std::fs::read(&source_path).map_err(|e| e.to_string())?;
            let orientation =
                crate::image_loader::source_orientation(&bytes, &source_path.to_string_lossy());
            rawtonic_engine::dust::heal_spots(
                &base,
                &js_adjustments,
                &analysis,
                &found,
                orientation,
            )
        } else {
            found
                .iter()
                .map(|s| serde_json::to_value(s).unwrap_or_default())
                .collect()
        };
        Ok(FoundDust {
            spots,
            faces_checked,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// A photo `sync_dust_spots` left alone, and why.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SkippedPhoto {
    pub path: String,
    /// "otherCamera" (another camera or file kind), "unknownCamera"
    /// (no camera in its metadata), "otherFrame" (the same camera with
    /// another frame: a crop mode or aspect ratio).
    pub reason: &'static str,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DustSync {
    #[serde(flatten)]
    pub batch: crate::file_management::RecipeBatch,
    pub skipped: Vec<SkippedPhoto>,
}

/// The unrotated size of the frame a photo develops with `adjustments`
/// (its frame version): the RAW's developed frame read without decoding
/// it, or another format's stored image size. Photos of one camera with another
/// frame (a crop mode, an in-camera aspect ratio) put the same sensor spot
/// elsewhere, so dust is synced only between equal frames.
fn frame_of(path: &str, adjustments: &Value) -> Option<(u32, u32)> {
    let (source_path, _) = rawtonic_export::sidecars::parse_virtual_path(path);
    let unrotated = |(w, h): (u32, u32), orientation: u16| {
        if (5..=8).contains(&orientation) {
            (h, w)
        } else {
            (w, h)
        }
    };
    if rawtonic_engine::formats::is_raw_file(&source_path) {
        let version = rawtonic_engine::source_frame::requested(adjustments);
        let frame = std::panic::catch_unwind(|| {
            rawtonic_rawdecode::raw_processing::developed_frame_at(&source_path, version)
        })
        .ok()
        .flatten()?;
        Some(unrotated(frame.size?, frame.orientation))
    } else {
        // The stored size, before the EXIF orientation: already unrotated.
        image::image_dimensions(&source_path).ok()
    }
}

/// A photo's recipe as an edit of it starts: a never-edited photo gets
/// the camera's crop and the current render versions first, as every other
/// batch edit gives it (`set_recipe_values`), so adding spots changes
/// nothing else about how it renders.
fn started_recipe(adjustments: &mut Value, source_path: &std::path::Path) {
    if !adjustments.is_object() {
        *adjustments = serde_json::json!({});
    }
    crate::camera_crop::apply_default(adjustments, source_path);
}

/// The camera of a photo from its metadata: make and model, and whether it
/// is a RAW file (a camera's JPEGs may have another frame).
fn camera_of(path: &str) -> Option<(String, String, bool)> {
    let (source_path, sidecar_path) = rawtonic_export::sidecars::parse_virtual_path(path);
    let meta = crate::exif_processing::load_sidecar_with_exif(&sidecar_path, &source_path);
    let exif = meta.exif?;
    let field = |k: &str| {
        exif.get(k)
            .map(|v| v.trim().trim_matches('"').trim().to_lowercase())
            .filter(|v| !v.is_empty())
    };
    Some((
        field("Make")?,
        field("Model")?,
        rawtonic_engine::formats::is_raw_file(&source_path),
    ))
}

/// "Sync dust to selected photos": the open photo's Find Dust spots
/// (`dust`), as they stand now, added to `paths` taken with the same
/// camera, at the same sensor place (each photo's own orientation, turns,
/// crop and lens geometry place them, also in exports before it is opened:
/// `lightroom_retouch`). Dust a photo already has is not added twice.
/// Photos of another or an unknown camera are skipped and named. One
/// recorded batch (one undo step).
#[tauri::command]
pub async fn sync_dust_spots(
    source: String,
    paths: Vec<String>,
    js_adjustments: Value,
    state: tauri::State<'_, crate::app_state::AppState>,
    app_handle: tauri::AppHandle,
) -> Result<DustSync, String> {
    let loaded = crate::image_loader::original_image(&state.source).await?;
    // The spots' photo must still be the one loaded: its size and
    // orientation place them (a sync queued behind other writes may start
    // after the user went on to another photo).
    if loaded.path != source {
        return Err("The photo the dust was found on is no longer open".into());
    }
    let (width, height, open_path) = (loaded.image.width(), loaded.image.height(), loaded.path);
    let (targets, skipped, items) = tokio::task::spawn_blocking(move || {
        let (source_path, _) = rawtonic_export::sidecars::parse_virtual_path(&open_path);
        let bytes = std::fs::read(&source_path).map_err(|e| e.to_string())?;
        let orientation =
            crate::image_loader::source_orientation(&bytes, &source_path.to_string_lossy());
        let items = rawtonic_engine::dust::sync_items(&js_adjustments, width, height, orientation);
        let camera = camera_of(&open_path);
        let frame = frame_of(&open_path, &js_adjustments);
        let mut targets = Vec::new();
        let mut skipped = Vec::new();
        for path in paths.into_iter().filter(|p| *p != open_path) {
            match (&camera, camera_of(&path)) {
                (Some(here), Some(there)) if *here == there => {
                    let (source_path, sidecar_path) =
                        rawtonic_export::sidecars::parse_virtual_path(&path);
                    let mut recipe =
                        crate::exif_processing::load_sidecar(&sidecar_path).adjustments;
                    started_recipe(&mut recipe, &source_path);
                    if frame.is_some() && frame_of(&path, &recipe) == frame {
                        targets.push(path);
                    } else {
                        skipped.push(SkippedPhoto {
                            path,
                            reason: "otherFrame",
                        });
                    }
                }
                (Some(_), Some(_)) => skipped.push(SkippedPhoto {
                    path,
                    reason: "otherCamera",
                }),
                _ => skipped.push(SkippedPhoto {
                    path,
                    reason: "unknownCamera",
                }),
            }
        }
        Ok::<_, String>((targets, skipped, items))
    })
    .await
    .map_err(|e| e.to_string())??;
    if items.is_empty() || targets.is_empty() {
        return Ok(DustSync {
            batch: crate::file_management::RecipeBatch::default(),
            skipped,
        });
    }
    let batch =
        crate::file_management::recorded_batch(app_handle, targets, move |app_handle, paths| {
            crate::file_management::edit_sidecars_recorded(
                paths,
                crate::file_management::xmp_sync(app_handle),
                |_, source_path, sidecar_path| {
                    let mut metadata = crate::exif_processing::load_sidecar(sidecar_path);
                    if !metadata.adjustments.is_object() {
                        metadata.adjustments = serde_json::json!({});
                    }
                    crate::camera_crop::start_edit(&mut metadata.adjustments, source_path)?;
                    let bytes = std::fs::read(source_path).map_err(|e| e.to_string())?;
                    let orientation = crate::image_loader::source_orientation(
                        &bytes,
                        &source_path.to_string_lossy(),
                    );
                    rawtonic_engine::dust::add_synced(
                        &mut metadata.adjustments,
                        &items,
                        orientation,
                        &mut || uuid::Uuid::new_v4().to_string(),
                    );
                    Ok(metadata)
                },
            )
        })
        .await;
    Ok(DustSync { batch, skipped })
}

/// The spots of `next` the editor's geometry edit (`previous` → `next`, a
/// turn, flip or straightening) carries along with the photo, exactly as the
/// engine carries them for a paste (`keep_spots_on_photo`): the editor's own
/// carry cannot compute the lens and perspective warp, which decides where a
/// heal stands and how wide it is in the photo. None: nothing moved.
#[tauri::command]
pub async fn carry_spots_for_geometry(
    previous: Value,
    next: Value,
    width: f64,
    height: f64,
) -> Option<Value> {
    carried_spots(&previous, next, (width, height))
}

fn carried_spots(previous: &Value, mut next: Value, size: (f64, f64)) -> Option<Value> {
    keep_spots_on_photo(previous, &mut next, Some(size)).then(|| next["spots"].take())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The editor's geometry edit on a photo with a warp and a quarter turn
    /// gets the engine's numbers, radius included (G50SP2).
    #[test]
    fn the_editors_geometry_edit_carries_spots_as_the_engine_does() {
        let spot = serde_json::json!([{"x": 150.0, "y": 60.0, "radius": 10.0, "sourceX": 110.0, "sourceY": 60.0}]);
        let previous = serde_json::json!({"transformAspect": 50.0, "spots": spot});
        let mut next = previous.clone();
        next["orientationSteps"] = serde_json::json!(1);
        let size = (200.0, 120.0);
        let carried = carried_spots(&previous, next.clone(), size).unwrap();
        let mut expected = next.clone();
        assert!(keep_spots_on_photo(&previous, &mut expected, Some(size)));
        assert_eq!(carried, expected["spots"]);
        assert!((carried[0]["radius"].as_f64().unwrap() - 10.0).abs() > 0.3);
        // No geometry change: nothing to carry.
        assert!(carried_spots(&previous, previous.clone(), size).is_none());
    }

    #[test]
    fn synced_dust_starts_a_never_edited_photos_edit_as_other_batch_edits_do() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.jpg");
        image::RgbImage::new(60, 40).save(&path).unwrap();
        let mut recipe = Value::Null;
        started_recipe(&mut recipe, &path);
        let mut expected = Value::Null;
        rawtonic_engine::camera_crop::apply_default(&mut expected, &path);
        crate::image_processing::apply_render_default(&mut expected);
        // A new edit's render versions, so the spots are the only change.
        assert_eq!(recipe, expected);
        assert!(recipe["renderVersion"].is_u64(), "{recipe}");
        let items = vec![
            serde_json::json!({"mode": "heal", "visible": true, "dust": {"x": 0.5, "y": 0.5},
            "lrNormalized": {"x": 0.5, "y": 0.5, "radius": 0.01, "sourceX": 0.6, "sourceY": 0.5}}),
        ];
        assert_eq!(
            rawtonic_engine::dust::add_synced(&mut recipe, &items, 1, &mut || "id".into()),
            1
        );
        assert_eq!(recipe["renderVersion"], expected["renderVersion"]);
        assert_eq!(recipe["spots"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn dust_frame_uses_stored_size_for_both_landscape_and_portrait_exif() {
        let dir = tempfile::tempdir().unwrap();
        let recipe = serde_json::json!({});
        let mut frames = Vec::new();
        for orientation in [1, 6] {
            let path = dir.path().join(format!("orientation-{orientation}.jpg"));
            let mut jpeg = Vec::new();
            image::DynamicImage::new_rgb8(60, 40)
                .write_to(
                    &mut std::io::Cursor::new(&mut jpeg),
                    image::ImageFormat::Jpeg,
                )
                .unwrap();
            let mut metadata = little_exif::metadata::Metadata::new();
            metadata.set_tag(little_exif::exif_tag::ExifTag::Orientation(vec![
                orientation,
            ]));
            metadata
                .write_to_vec(&mut jpeg, little_exif::filetype::FileExtension::JPEG)
                .unwrap();
            assert_eq!(
                crate::image_loader::source_orientation(&jpeg, "photo.jpg"),
                orientation
            );
            std::fs::write(&path, jpeg).unwrap();
            frames.push(frame_of(&path.to_string_lossy(), &recipe));
        }
        assert_eq!(frames, [Some((60, 40)), Some((60, 40))]);
    }

    #[test]
    fn photos_with_another_frame_do_not_match() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b, c) = (
            dir.path().join("a.jpg"),
            dir.path().join("b.jpg"),
            dir.path().join("c.jpg"),
        );
        image::RgbImage::new(60, 40).save(&a).unwrap();
        image::RgbImage::new(60, 40).save(&b).unwrap();
        // A crop mode or another aspect ratio of the same camera.
        image::RgbImage::new(40, 40).save(&c).unwrap();
        let recipe = serde_json::json!({});
        let frame = |p: &std::path::Path| frame_of(&p.to_string_lossy(), &recipe);
        assert_eq!(frame(&a), Some((60, 40)));
        assert_eq!(frame(&a), frame(&b));
        assert_ne!(frame(&a), frame(&c));
    }

    /// The arguments the frontend sends (`src/utils/spotSource.ts`) and the
    /// answer it expects: `{x, y}` or null, camelCase as every command's
    /// result.
    #[test]
    fn find_another_spot_source_reads_what_the_frontend_sends() {
        let args: FindAnotherArgs = serde_json::from_value(serde_json::json!({
            "spotId": "s1",
            "excluded": [{ "x": 30, "y": 10 }, { "x": 40, "y": 12.5 }],
            "jsAdjustments": { "spots": [] }
        }))
        .unwrap();
        assert_eq!(args.spot_id, "s1");
        assert!(args.js_adjustments.get("spots").is_some());
        assert_eq!(
            excluded_centres(args.excluded),
            vec![(30.0, 10.0), (40.0, 12.5)]
        );
        // The first press sends none, and a null is accepted too.
        for empty in [
            serde_json::json!({ "spotId": "s1", "excluded": [], "jsAdjustments": {} }),
            serde_json::json!({ "spotId": "s1", "excluded": null, "jsAdjustments": {} }),
        ] {
            let args: FindAnotherArgs = serde_json::from_value(empty).unwrap();
            assert!(excluded_centres(args.excluded).is_empty());
        }
        assert_eq!(
            serde_json::to_value(SpotSource { x: 260.0, y: 150.5 }).unwrap(),
            serde_json::json!({ "x": 260.0, "y": 150.5 })
        );
        let none: Option<SpotSource> = None;
        assert_eq!(serde_json::to_value(none).unwrap(), Value::Null);
    }

    /// The search photo has the selected spot taken out, not healed in:
    /// the command's base keeps the pixels under the spot, other spots stay.
    #[test]
    fn find_another_spot_source_searches_without_the_spots_own_healing() {
        let mut img = image::Rgb32FImage::from_fn(100, 100, |x, _| {
            image::Rgb([0.4 + 0.002 * x as f32, 0.4, 0.4])
        });
        for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1), (2, 0), (0, 2)] {
            img.put_pixel(50 + dx, 50 + dy, image::Rgb([1.0, 1.0, 1.0]));
        }
        let source = image::DynamicImage::ImageRgb32F(img);
        let recipe = serde_json::json!({"spots": [{
            "id": "s1", "mode": "heal", "x": 51.0, "y": 51.0, "radius": 8.0,
            "sourceX": 20.0, "sourceY": 20.0, "feather": 0.0, "opacity": 100.0,
            "visible": true
        }]});
        let at = |img: &image::DynamicImage| img.to_rgb32f().get_pixel(50, 50)[0];
        let healed = crate::image_loader::composite_patches_on_image(&source, &recipe).unwrap();
        assert!(at(&healed) < 0.9, "the spot heals the dot: {}", at(&healed));
        let base = search_base(&source, &recipe, "s1").unwrap();
        assert!(
            at(&base) > 0.99,
            "its search base keeps the dot: {}",
            at(&base)
        );
    }

    /// `apply_spots` heals in list order: a spot copies its source from the
    /// photo with the earlier spots healed and the later ones still
    /// untouched, and so must the search for its source.
    #[test]
    fn find_another_spot_source_searches_at_the_spots_rendering_stage() {
        let mut img = image::Rgb32FImage::from_fn(120, 100, |x, _| {
            image::Rgb([0.4 + 0.002 * x as f32, 0.4, 0.4])
        });
        for (cx, cy) in [(30u32, 50u32), (90, 50)] {
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1), (2, 0), (0, 2)] {
                img.put_pixel(cx + dx, cy + dy, image::Rgb([1.0, 1.0, 1.0]));
            }
        }
        let source = image::DynamicImage::ImageRgb32F(img);
        let spot = |id: &str, x: f64| {
            serde_json::json!({
                "id": id, "mode": "heal", "x": x, "y": 51.0, "radius": 8.0,
                "sourceX": x, "sourceY": 20.0, "feather": 0.0, "opacity": 100.0,
                "visible": true
            })
        };
        let recipe = serde_json::json!({"spots": [spot("s1", 31.0), spot("s2", 91.0)]});
        let at = |img: &image::DynamicImage, x: u32| img.to_rgb32f().get_pixel(x, 50)[0];
        // The first spot's search photo: its own dot unhealed, and the
        // later spot's dot unhealed too (its repair does not exist yet).
        let first = search_base(&source, &recipe, "s1").unwrap();
        assert!(at(&first, 30) > 0.99, "own dot: {}", at(&first, 30));
        assert!(at(&first, 90) > 0.99, "later dot: {}", at(&first, 90));
        // The second spot's: the earlier repair is in, its own dot is not.
        let second = search_base(&source, &recipe, "s2").unwrap();
        assert!(at(&second, 30) < 0.9, "earlier repair: {}", at(&second, 30));
        assert!(at(&second, 90) > 0.99, "own dot: {}", at(&second, 90));
    }
}
