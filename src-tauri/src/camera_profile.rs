//! Desktop glue for `rawtonic_engine::camera_profile` (ADR 0009): the Tauri commands
//! and app-state access stay here, the logic lives in the engine crate.
pub use rawtonic_engine::camera_profile::*;

use std::path::Path;

/// The camera profile matrices that solve `recipe`'s Kelvin balance for
/// the photo at `image_path` (`recipe_kelvin_matrices`), with the
/// Preferences' tone mapper override the render takes.
pub(crate) fn kelvin_matrices_for(
    app_handle: &tauri::AppHandle,
    image_path: &str,
    recipe: Option<&KelvinRecipe>,
) -> Option<rawtonic_rawdecode::color_calibration::KelvinMatrices> {
    let recipe = recipe?;
    let library = crate::photo_library::library_of_str(image_path);
    let tonemapper_override =
        crate::image_processing::resolve_tonemapper_override_from_handle(app_handle, true);
    recipe_kelvin_matrices(image_path, recipe, tonemapper_override, library.as_deref())
}

/// The photo's "As Shot" white balance in Kelvin and tint (`None` for
/// files without usable calibrations, e.g. JPEGs): the setting that renders
/// As Shot under the open recipe's solve (its limits, and its camera
/// profile's matrices when they solve the balance).
#[tauri::command]
pub async fn white_balance_info(
    image_path: String,
    recipe: Option<KelvinRecipe>,
    app_handle: tauri::AppHandle,
) -> Result<Option<WhiteBalanceInfo>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let profile = kelvin_matrices_for(&app_handle, &image_path, recipe.as_ref());
        let limits = recipe
            .as_ref()
            .map_or_else(Default::default, |r| r.solve().limits);
        as_shot_white_balance_with(&image_path, profile.as_ref(), limits).map(
            |(temperature, tint)| WhiteBalanceInfo {
                temperature: temperature.round(),
                tint: tint.round(),
            },
        )
    })
    .await
    .map_err(|e| e.to_string())
}

/// The eyedropper: the Kelvin and tint that render the sampled colour
/// neutral under the open recipe (its `renderVersion` says how it solves
/// Kelvin, its camera profile with which matrices), within the sliders'
/// range.
#[tauri::command]
pub async fn white_balance_from_sample(
    image_path: String,
    rgb: [f32; 3],
    recipe: Option<KelvinRecipe>,
    app_handle: tauri::AppHandle,
) -> Result<Option<WhiteBalanceInfo>, String> {
    let limits = recipe
        .as_ref()
        .map_or_else(Default::default, |r| r.solve().limits);
    tauri::async_runtime::spawn_blocking(move || {
        let profile = kelvin_matrices_for(&app_handle, &image_path, recipe.as_ref());
        eyedropper_white_balance(&image_path, rgb, limits, profile.as_ref()).map(
            |(temperature, tint)| WhiteBalanceInfo {
                temperature: temperature.round(),
                tint: tint.round(),
            },
        )
    })
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn import_camera_profile(
    source: String,
    image_path: String,
    app_handle: tauri::AppHandle,
) -> Result<ProfileEntry, String> {
    use tauri::Manager;
    let app_data = app_handle.path().app_data_dir().ok();
    tauri::async_runtime::spawn_blocking(move || {
        let library = crate::photo_library::library_of_str(&image_path);
        import(Path::new(&source), library.as_deref(), app_data.as_deref())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn list_camera_profiles(
    image_path: String,
    app_handle: tauri::AppHandle,
) -> Result<Vec<ProfileEntry>, String> {
    use tauri::Manager;
    let app_data = app_handle.path().app_data_dir().ok();
    tauri::async_runtime::spawn_blocking(move || {
        let library = crate::photo_library::library_of_str(&image_path);
        list(library.as_deref(), app_data.as_deref())
    })
    .await
    .map_err(|e| e.to_string())
}
