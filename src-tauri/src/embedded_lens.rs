//! Desktop glue for `rawtonic_engine::embedded_lens` (ADR 0009): the Tauri commands
//! and app-state access stay here, the logic lives in the engine crate.
pub use rawtonic_engine::embedded_lens::*;

/// The camera's own lens correction for a RAW file (Fujifilm, Sony, Panasonic,
/// Olympus / OM System, Nikon Z), for the frame that frame version `frame`
/// develops (the recipe's `sourceFrameVersion`; the newest when absent), as
/// camera CA version `ca_version` and geometry version `geometry_version`
/// read them (`savedCameraVersions` in src/utils/neverEdited.ts). With
/// `never_edited` (the editor's recipe of a never-edited RAW,
/// `cameraLensRequest`) the lens default its export starts with: the
/// camera's data, else its lensfun default (`CameraLensProfile::read`).
#[tauri::command]
pub async fn get_camera_lens_profile(
    path: String,
    frame: Option<u32>,
    ca_version: Option<u64>,
    geometry_version: Option<u64>,
    never_edited: Option<bool>,
) -> Result<Option<CameraLensProfile>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        lens_profile(
            &path,
            frame,
            ca_version,
            geometry_version,
            never_edited.unwrap_or(false),
        )
    })
    .await
    .map_err(|e| e.to_string())
}

/// `get_camera_lens_profile` on the calling thread.
pub(crate) fn lens_profile(
    path: &str,
    frame: Option<u32>,
    ca_version: Option<u64>,
    geometry_version: Option<u64>,
    never_edited: bool,
) -> Option<CameraLensProfile> {
    let (source, _) = crate::file_management::parse_virtual_path(path);
    if never_edited {
        // A disconnected original: the facts its previews keep, as its
        // render and export use them, whether or not opening the photo
        // registered them yet (the editor asks beside the load).
        crate::preview_proxy::prepare_offline(&source);
    }
    CameraLensProfile::read(&source, frame, ca_version, geometry_version, never_edited)
}
