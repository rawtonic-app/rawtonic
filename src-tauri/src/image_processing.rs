//! Desktop glue for `rawtonic_engine::image_processing` (ADR 0009): the Tauri commands
//! and app-state access stay here, the logic lives in the engine crate.
pub use rawtonic_engine::image_processing::*;

use crate::app_state::AppState;
pub use crate::gpu_processing::{
    GpuContext, RenderRequest, get_or_init_gpu_context, process_and_get_dynamic_image,
    process_and_get_dynamic_image_with_analytics, process_and_get_dynamic_image_with_precision,
};

pub fn resolve_tonemapper_override(
    settings: &crate::app_settings::AppSettings,
    is_raw: bool,
) -> Option<u32> {
    if !settings.tonemapper_override_enabled.unwrap_or(false) {
        return None;
    }
    let tm = if is_raw {
        settings.default_raw_tonemapper.as_deref().unwrap_or("agx")
    } else {
        settings
            .default_non_raw_tonemapper
            .as_deref()
            .unwrap_or("basic")
    };
    Some(tonemapper_mode_of(tm))
}

pub fn resolve_tonemapper_override_from_handle(
    app_handle: &tauri::AppHandle,
    is_raw: bool,
) -> Option<u32> {
    let settings = crate::state::settings::current(app_handle);
    resolve_tonemapper_override(&settings, is_raw)
}

/// Off the main thread (the decode wait and the analysis would freeze the
/// window).
#[tauri::command]
pub async fn calculate_auto_adjustments(
    state: tauri::State<'_, AppState>,
    tone_mapper: Option<String>,
    base_curve: Option<String>,
    render_version: Option<u64>,
    js_adjustments: Option<serde_json::Value>,
    app_handle: tauri::AppHandle,
) -> Result<serde_json::Value, String> {
    let (mut original_image, path, is_raw, is_transmission, source_scale) =
        match crate::image_loader::original_image(&state.source).await {
            Ok(loaded) => (
                loaded.image,
                loaded.path,
                loaded.is_raw,
                loaded.decode.is_some_and(|d| d.raw_transmission),
                1.0f64,
            ),
            // An offline photograph on its Standard preview: Auto reads the
            // tones of the whole photograph, which the preview holds as well.
            Err(error) => {
                let proxy = state
                    .source
                    .proxy_image
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone()
                    .filter(|proxy| {
                        state
                            .source
                            .offline_source
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .as_deref()
                            == Some(proxy.path.as_str())
                    })
                    .ok_or(error)?;
                let scale = if proxy.full_width > 0 {
                    proxy.image.width() as f64 / proxy.full_width as f64
                } else {
                    1.0
                };
                (
                    proxy.image,
                    proxy.path,
                    proxy.is_raw,
                    proxy.made_for.is_some_and(|d| d.raw_transmission),
                    scale,
                )
            }
        };
    let mut recipe = js_adjustments.unwrap_or(serde_json::Value::Null);
    if is_raw
        && rawtonic_engine::negative::is_active(&recipe)
        && !is_transmission
        && source_scale >= 1.0
    {
        original_image = crate::image_loader::load_raw_transmission_for_recipe(
            &path,
            &recipe,
            false,
            &app_handle,
        )
        .await?
        .0;
    }
    if source_scale < 1.0
        && let Some(crop) = recipe.get_mut("crop").filter(|c| c.is_object())
    {
        for key in ["x", "y", "width", "height"] {
            if let Some(value) = crop[key].as_f64() {
                crop[key] = serde_json::json!(value * source_scale);
            }
        }
    }
    let source_path = crate::file_management::parse_virtual_path(&path)
        .0
        .to_string_lossy()
        .to_string();
    tauri::async_runtime::spawn_blocking(move || {
        // Converts an active film negative and respects any crop so a film
        // holder or border outside the crop cannot skew Auto tone.
        let source = rawtonic_engine::negative::auto_tone_source(&original_image, &recipe, is_raw);
        auto_adjustments_json(
            &source,
            &source_path,
            is_raw,
            tone_mapper.as_deref(),
            base_curve.as_deref(),
            // The edit's version (the editor writes it into new edits).
            render_version
                .unwrap_or(RENDER_VERSION)
                .clamp(1, RENDER_VERSION),
        )
    })
    .await
    .map_err(|e| format!("Auto adjustments failed: {e}"))
}
