//! Tauri commands of the Negative tool (`rawtonic_engine::negative`): the
//! automatic film base and highlight, and the film base picked on the photo.

use std::{path::Path, sync::Arc};

use rawtonic_engine::negative::{self, Analysis};
use tauri::Manager;

use crate::app_state::AppState;

/// The loaded decode of `path`, whether it is a RAW, and whether it is already
/// a camera-RGB transmission decode; None when another photo is loaded.
async fn loaded(
    state: &AppState,
    path: &str,
) -> Result<Option<(Arc<image::DynamicImage>, bool, bool)>, String> {
    let loaded = crate::image_loader::original_image(&state.source).await?;
    Ok((loaded.path == path).then_some((
        loaded.image,
        loaded.is_raw,
        loaded.decode.is_some_and(|d| d.raw_transmission),
    )))
}

/// The film base and the frame's highlight of the loaded photo `path`
/// (`negative::analyze_image` of `negative::analysis_image_with_clip`: for
/// RAWs, the non-negative sensor-linear camera-RGB transmission decode with
/// exact pre-demosaic sensor clipping; for non-RAWs, the loaded scan with the
/// geometry of `js_adjustments`, its crop as the frame). None when `path` is
/// not the loaded photo.
#[tauri::command]
pub(crate) async fn analyze_negative(
    path: String,
    js_adjustments: serde_json::Value,
    app_handle: tauri::AppHandle,
) -> Result<Option<Analysis>, String> {
    let state = app_handle.state::<AppState>();
    let Some((image, is_raw, _)) = loaded(&state, &path).await? else {
        return Ok(None);
    };
    let (image, sensor_clip) = if is_raw {
        crate::image_loader::load_raw_transmission_for_recipe(
            &path,
            &js_adjustments,
            true,
            &app_handle,
        )
        .await?
    } else {
        (image, None)
    };
    tauri::async_runtime::spawn_blocking(move || {
        analyze(&image, &js_adjustments, is_raw, sensor_clip.as_ref())
    })
    .await
    .map_err(|error| format!("Negative analysis failed: {error}"))
}

/// Analyze a roll frame without changing the photo loaded in Develop.
#[tauri::command]
pub(crate) async fn analyze_negative_at_path(
    path: String,
    js_adjustments: serde_json::Value,
    app_handle: tauri::AppHandle,
) -> Result<Option<Analysis>, String> {
    let (source, _) = rawtonic_export::sidecars::parse_virtual_path(&path);
    let is_raw = tauri::async_runtime::spawn_blocking({
        let source = source.clone();
        move || {
            if crate::file_management::is_cloud_placeholder(&source) {
                return Err("The original is in the cloud".to_string());
            }
            Ok(rawtonic_engine::formats::is_raw_file(&source))
        }
    })
    .await
    .map_err(|error| error.to_string())??;
    if is_raw {
        let (image, clip) = crate::image_loader::load_raw_transmission_for_recipe(
            &path,
            &js_adjustments,
            true,
            &app_handle,
        )
        .await?;
        return tauri::async_runtime::spawn_blocking(move || {
            analyze(&image, &js_adjustments, true, clip.as_ref())
        })
        .await
        .map_err(|error| error.to_string());
    }
    let settings = crate::state::settings::current(&app_handle);
    tauri::async_runtime::spawn_blocking(move || {
        analyze_raster(&source, &js_adjustments, &settings)
    })
    .await
    .map_err(|error| error.to_string())?
}

fn analyze_raster(
    source: &Path,
    adjustments: &serde_json::Value,
    settings: &crate::app_settings::AppSettings,
) -> Result<Option<Analysis>, String> {
    let bytes = std::fs::read(source).map_err(|error| error.to_string())?;
    let image = crate::image_loader::load_base_image_for_recipe(
        &bytes,
        &source.to_string_lossy(),
        false,
        settings,
        None,
        None,
        adjustments,
    )
    .map_err(|error| error.to_string())?;
    Ok(analyze(&image, adjustments, false, None))
}

fn analyze(
    image: &image::DynamicImage,
    adjustments: &serde_json::Value,
    is_raw: bool,
    clip: Option<&rawtonic_rawdecode::raw_processing::SensorClip>,
) -> Option<Analysis> {
    let scan = negative::analysis_image_with_clip(image, adjustments, is_raw, clip);
    negative::analyze_image(&scan, is_raw)
}

/// The film base under the film base picker: mean linear RGB (11 × 11
/// preview pixels, as the white balance picker samples) at a normalised
/// position of the shown photo, from its transmission base before the negative
/// conversion and retouching (`js_adjustments` gives the geometry and
/// crop that place the point).
#[tauri::command]
pub(crate) async fn sample_film_base(
    path: String,
    normalized_x: f64,
    normalized_y: f64,
    js_adjustments: serde_json::Value,
    app_handle: tauri::AppHandle,
) -> Result<Option<[f64; 3]>, String> {
    let state = app_handle.state::<AppState>();
    let Some((image, is_raw, is_transmission)) = loaded(&state, &path).await? else {
        return Ok(None);
    };
    let image = if is_raw && !is_transmission {
        crate::image_loader::load_raw_transmission_for_recipe(
            &path,
            &js_adjustments,
            false,
            &app_handle,
        )
        .await?
        .0
    } else {
        image
    };
    tauri::async_runtime::spawn_blocking(move || {
        let mut recipe = js_adjustments;
        if let Some(object) = recipe.as_object_mut() {
            for key in [
                negative::KEY,
                "aiPatches",
                "spots",
                "redEyes",
                "faceRetouch",
                "lensBlurEnabled",
            ] {
                object.remove(key);
            }
        }
        const SAMPLE_DIM: u32 = 1024;
        let (w, h) = (image.width(), image.height());
        let scale =
            crate::editor_preview::reduced_preview_scale(w, h, &recipe, SAMPLE_DIM).unwrap_or(1.0);
        let base = crate::editor_preview::reduced_preview_base(
            &image, 1.0, w, h, &recipe, is_raw, SAMPLE_DIM, scale,
        )?;
        Ok(crate::gpu_processing::mean_linear_rgb(
            &base.image,
            is_raw,
            normalized_x,
            normalized_y,
        ))
    })
    .await
    .map_err(|error| format!("Film base sampling failed: {error}"))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_scans_at_distinct_paths_get_their_own_negative_highlights() {
        let dir = tempfile::tempdir().unwrap();
        let settings = crate::app_settings::AppSettings::default();
        let recipe = serde_json::json!({});
        let read_frame = |name, density| {
            let path = dir.path().join(name);
            image::RgbImage::from_fn(128, 128, |x, y| {
                if (12..116).contains(&x) && (12..116).contains(&y) {
                    // Each frame has a sparse low-density area next to its
                    // denser subject, so the shared rebate qualifies as film.
                    image::Rgb([if x < 30 { 180 } else { density }; 3])
                } else {
                    image::Rgb([210; 3])
                }
            })
            .save(&path)
            .unwrap();
            analyze_raster(&path, &recipe, &settings).unwrap().unwrap()
        };
        let first = read_frame("first.png", 45);
        let second = read_frame("second.png", 110);
        assert!(first.base_from_border && second.base_from_border);
        assert_eq!(first.base, second.base);
        assert!(first.highlight[0] < second.highlight[0]);
        assert!(analyze_raster(&dir.path().join("missing.png"), &recipe, &settings).is_err());
    }
}
