//! File operations: folders, copy, move, rename, delete, import, duplicates and virtual copies.
//! Part of `file_management`, split by concern (ADR 0009).
use super::add_to_album_blocking;
use super::parse_virtual_path;
use crate::image_processing::ImageMetadata;
use crate::interrupted_operations::CopyRecord;
use rawtonic_fs::Canonical;
use rawtonic_metadata::photo_ref::{self, PhotoRef};
use serde::Serialize;
use std::collections::BTreeSet;
use std::collections::HashMap;
use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::AtomicBool;
use tauri::AppHandle;
use tauri::Manager;
use uuid::Uuid;
use walkdir::WalkDir;

#[tauri::command]
pub fn get_supported_file_types() -> Result<serde_json::Value, String> {
    let raw_extensions: Vec<&str> = crate::formats::RAW_EXTENSIONS
        .iter()
        .map(|(ext, _)| *ext)
        .collect();
    let non_raw_extensions: Vec<&str> = crate::formats::NON_RAW_EXTENSIONS.to_vec();

    Ok(serde_json::json!({
        "raw": raw_extensions,
        "nonRaw": non_raw_extensions
    }))
}

#[tauri::command]
pub async fn create_folder(path: String) -> Result<(), String> {
    crate::file_management::blocking(move || create_folder_blocking(path)).await?
}

fn create_folder_blocking(path: String) -> Result<(), String> {
    let path_obj = Path::new(&path);
    if let (Some(parent), Some(new_folder_name_os)) = (path_obj.parent(), path_obj.file_name())
        && let Some(new_folder_name) = new_folder_name_os.to_str()
        && parent.exists()
    {
        for entry in fs::read_dir(parent).map_err(|e| e.to_string())? {
            if let Ok(entry) = entry
                && entry.file_name().to_string_lossy().to_lowercase()
                    == new_folder_name.to_lowercase()
            {
                return Err("A folder with that name already exists.".to_string());
            }
        }
    }
    fs::create_dir_all(&path).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn rename_folder(
    path: String,
    new_name: String,
    app_handle: AppHandle,
) -> Result<crate::file_operations::OperationSummary, String> {
    crate::file_management::blocking(move || rename_folder_blocking(path, new_name, app_handle))
        .await?
}

fn rename_folder_blocking(
    path: String,
    new_name: String,
    app_handle: AppHandle,
) -> Result<crate::file_operations::OperationSummary, String> {
    let p = Path::new(&path);
    if !p.is_dir() {
        return Err("Path is not a directory.".to_string());
    }
    if new_name.is_empty() || new_name.contains(['/', '\\']) || new_name == "." || new_name == ".."
    {
        return Err("That is not a valid folder name.".to_string());
    }
    let parent = p.parent().ok_or("Could not determine parent directory.")?;
    for entry in fs::read_dir(parent).map_err(|e| e.to_string())? {
        if let Ok(entry) = entry
            && entry.file_name().to_string_lossy().to_lowercase() == new_name.to_lowercase()
            && entry.path() != p
            && !entry
                .file_name()
                .eq_ignore_ascii_case(p.file_name().unwrap_or_default())
        {
            return Err("A folder with that name already exists.".to_string());
        }
    }
    let label = format!(
        "Rename folder {}",
        p.file_name().unwrap_or_default().to_string_lossy()
    );
    let op = crate::file_operations::run(
        &app_handle,
        "renameFolder",
        &label,
        vec![rawtonic_fileops::Step::rename(p, parent.join(&new_name))],
    )?;
    Ok((&op).into())
}

#[tauri::command]
pub async fn delete_folder(
    path: String,
    app_handle: AppHandle,
) -> Result<crate::file_operations::OperationSummary, String> {
    crate::file_management::blocking(move || delete_folder_blocking(path, app_handle)).await?
}

fn delete_folder_blocking(
    path: String,
    app_handle: AppHandle,
) -> Result<crate::file_operations::OperationSummary, String> {
    let folder = PathBuf::from(&path);
    if !folder.is_dir() {
        return Err("Path is not a directory.".to_string());
    }
    let label = format!(
        "Delete folder {}",
        folder.file_name().unwrap_or_default().to_string_lossy()
    );
    let steps = crate::file_operations::plan_trash(&[vec![folder]]);
    let op = crate::file_operations::run(&app_handle, "trash", &label, steps)?;
    Ok((&op).into())
}

#[tauri::command]
pub async fn duplicate_file(
    path: String,
    target_album_id: Option<String>,
    app_handle: AppHandle,
) -> Result<String, String> {
    crate::file_management::blocking(move || {
        duplicate_file_blocking(path, target_album_id, app_handle)
    })
    .await?
}

fn duplicate_file_blocking(
    path: String,
    target_album_id: Option<String>,
    app_handle: AppHandle,
) -> Result<String, String> {
    let (source_path, source_sidecar_path) = parse_virtual_path(&path);
    if !source_path.is_file() {
        return Err("Source path is not a file.".to_string());
    }

    let parent = source_path
        .parent()
        .ok_or("Could not get parent directory")?;
    let stem = source_path
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or("Could not get file stem")?;
    let extension = source_path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("");

    let rrexif_of = |image: &Path| {
        let mut name = image.file_name().unwrap_or_default().to_os_string();
        name.push(".rrexif");
        image.with_file_name(name)
    };
    let _running = crate::running_operations::begin(&format!(
        "Duplicate {}",
        source_path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
    ));
    let source_rrexif = rrexif_of(&source_path);
    let has_sidecar = source_sidecar_path.exists();
    let has_rrexif = source_rrexif.exists();

    // The first name free for the photo and its sidecars; the photo is
    // written no-clobber, so a name taken meanwhile moves on to the next.
    let mut counter = 1;
    let (dest_path, dest_sidecar_path) = loop {
        let new_stem = if counter == 1 {
            format!("{}_copy", stem)
        } else {
            format!("{}_copy_{}", stem, counter - 1)
        };
        counter += 1;
        let dest_path = parent.join(format!("{}.{}", new_stem, extension));
        let (_, dest_sidecar_path) = parse_virtual_path(&dest_path.to_string_lossy());
        if taken(&dest_path)
            || (has_sidecar && taken(&dest_sidecar_path))
            || (has_rrexif && taken(&rrexif_of(&dest_path)))
        {
            continue;
        }
        match copy_to_new(&source_path, &dest_path) {
            Ok(()) => break (dest_path, dest_sidecar_path),
            Err(_) if taken(&dest_path) => continue,
            Err(e) => return Err(e),
        }
    };

    if has_sidecar {
        copy_to_new(&source_sidecar_path, &dest_sidecar_path)?;
    }
    if has_rrexif {
        let _ = copy_to_new(&source_rrexif, &rrexif_of(&dest_path));
    }

    let dest_path_str = dest_path.to_string_lossy().into_owned();

    if let Some(album_id) = target_album_id {
        let _ = add_to_album_blocking(&album_id, std::slice::from_ref(&dest_path_str), &app_handle);
    }

    Ok(dest_path_str)
}

pub(crate) fn find_all_associated_files(source_image_path: &Path) -> Result<Vec<PathBuf>, String> {
    let mut associated_files = vec![source_image_path.to_path_buf()];

    let mut rrexif_name = source_image_path
        .file_name()
        .unwrap_or_default()
        .to_os_string();
    rrexif_name.push(".rrexif");
    let rrexif_path = source_image_path.with_file_name(rrexif_name);

    if rrexif_path.exists() {
        associated_files.push(rrexif_path);
    }

    let parent_dir = source_image_path
        .parent()
        .ok_or("Could not determine parent directory")?;
    let source_filename = source_image_path
        .file_name()
        .ok_or("Could not get source filename")?
        .to_string_lossy();

    // Ownership of both XMP forms is resolved separately for the whole batch.
    if let Ok(entries) = fs::read_dir(parent_dir) {
        for entry in entries.filter_map(Result::ok) {
            let entry_path = entry.path();
            if !entry_path.is_file() {
                continue;
            }
            // Its editor sidecar and virtual copies, never another photo's
            // (a derivative `A.NEF.jpg`'s own `A.NEF.jpg.rrdata`).
            let role = super::rename_plan::own_file_role(
                &source_filename,
                &entry.file_name().to_string_lossy(),
            );
            use super::rename_plan::FileRole;
            if matches!(role, Some(FileRole::EditSidecar | FileRole::VirtualCopy)) {
                associated_files.push(entry_path);
            }
        }
    }

    Ok(associated_files)
}

#[derive(Debug, Serialize)]
pub struct CopyFailure {
    message: String,
    renamed: Vec<(String, String)>,
}

impl From<String> for CopyFailure {
    fn from(message: String) -> Self {
        Self {
            message,
            renamed: Vec::new(),
        }
    }
}

#[tauri::command]
pub async fn copy_files(
    source_paths: Vec<String>,
    destination_folder: String,
    app_handle: AppHandle,
) -> Result<(), CopyFailure> {
    let records = crate::interrupted_operations::records_dir(&app_handle);
    crate::file_management::blocking(move || {
        copy_files_blocking(source_paths, destination_folder, records.as_deref())
    })
    .await?
}

fn copy_files_blocking(
    source_paths: Vec<String>,
    destination_folder: String,
    records: Option<&Path>,
) -> Result<(), CopyFailure> {
    let dest_path = Path::new(&destination_folder);
    if !dest_path.is_dir() {
        return Err(format!("Destination is not a folder: {}", destination_folder).into());
    }

    // In the order given, each photo once.
    let mut images: Vec<PathBuf> = Vec::new();
    for path in &source_paths {
        let image = parse_virtual_path(path).0;
        if !images.contains(&image) {
            images.push(image);
        }
    }
    let folder = dest_path.file_name().unwrap_or_default().to_string_lossy();
    let _running = crate::running_operations::begin(&if images.len() == 1 {
        format!("Copy 1 photo to {folder}")
    } else {
        format!("Copy {} photos to {folder}", images.len())
    });
    let plan = plan_copies(&images, dest_path)?;
    let mut record = CopyRecord::new(records, dest_path, images.len());
    let mut moved = Vec::new();
    let result: Result<(), String> = (|| {
        for (from, to) in &plan.renames {
            let stamp = rawtonic_fs::ConfirmedFile::read(from).map_err(|e| e.to_string())?;
            record.renaming(from, to)?;
            rawtonic_fs::rename_no_clobber(from, to)
                .map_err(|e| format!("Cannot rename {}: {e}", from.display()))?;
            moved.push((from, to, stamp));
        }
        let mut files = plan.copies.iter().peekable();
        while let Some((source, dest)) = files.next() {
            let photo = images.contains(source);
            let last = files.peek().is_none_or(|(next, _)| images.contains(next));
            rawtonic_ingest::verified_copy_noting(
                source,
                dest,
                &AtomicBool::new(false),
                |_| {},
                |temp| record.copying(source, dest, temp, photo, last),
            )
            .map_err(|e| format!("Copy failed for {}: {e:#}", source.display()))?;
            record.copied();
        }
        Ok(())
    })();
    if let Err(message) = result {
        let mut error = CopyFailure::from(message);
        for (from, to, stamp) in moved.into_iter().rev() {
            // A published photo now needs the partner to keep its full name.
            // Never put that packet under the new photo's stem.
            let arrived = plan.copies.iter().any(|(source, dest)| {
                images.contains(source)
                    && dest
                        .file_stem()
                        .zip(from.file_stem())
                        .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
                    && taken(dest)
            });
            if arrived || !stamp.matches(to) || rawtonic_fs::rename_no_clobber(to, from).is_err() {
                error
                    .renamed
                    .push((from.display().to_string(), to.display().to_string()));
            }
        }
        return Err(error);
    }
    Ok(())
}

/// Whether anything (a file, folder or dangling link) is at `path`.
fn taken(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

/// Copies `from` to a new file `to`, verified and through a temporary file,
/// never replacing anything: fails when `to` exists, even if it appeared
/// during the copy.
fn copy_to_new(from: &Path, to: &Path) -> Result<(), String> {
    rawtonic_ingest::verified_copy(from, to, &AtomicBool::new(false), |_| {})
        .map(|_| ())
        .map_err(|e| format!("Copy failed for {}: {e:#}", from.display()))
}

struct CopyPlan {
    renames: Vec<(PathBuf, PathBuf)>,
    copies: Vec<(PathBuf, PathBuf)>,
}

/// Where each photo and its sidecars (editor data, virtual copies, EXIF
/// cache) are copied in `dest`, every target distinct and free. A photo
/// copied into its own folder, or whose name another photo of this copy
/// takes first, becomes `name_copy_N` with its sidecars; a name already in
/// `dest` stops the copy before anything is written.
fn plan_copies(images: &[PathBuf], dest: &Path) -> Result<CopyPlan, String> {
    use crate::file_operations::{full_name_sidecar, partner_xmp_renames, xmp_destination};
    let sidecars = rawtonic_metadata::sidecars::Sidecars::new();
    let conflict = |path: &Path| {
        format!(
            "Copy aborted: File already exists at destination: {}",
            path.display()
        )
    };
    let mut destinations = Vec::new();
    let mut plan = Vec::new();
    let mut planned: HashSet<PathBuf> = HashSet::new();
    for image in images {
        let files = find_all_associated_files(image)?;
        let name = image
            .file_name()
            .ok_or("Could not get file name")?
            .to_string_lossy()
            .into_owned();
        let stem = image
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or("Could not get file stem")?;
        let extension = image.extension().and_then(|s| s.to_str()).unwrap_or("");
        let targets_for = |new_name: &str| -> Vec<PathBuf> {
            files
                .iter()
                .map(|file| {
                    let file_name = file.file_name().unwrap_or_default().to_string_lossy();
                    dest.join(file_name.replacen(&name, new_name, 1))
                })
                .collect()
        };
        let free = |targets: &[PathBuf]| targets.iter().all(|t| !taken(t) && !planned.contains(t));

        let same_folder = image.parent() == Some(dest);
        let mut targets = None;
        if !same_folder {
            let same_name = targets_for(&name);
            if let Some(existing) = same_name.iter().find(|t| taken(t)) {
                return Err(format!(
                    "Copy aborted: File already exists at destination: {}",
                    existing.display()
                ));
            }
            if free(&same_name) {
                targets = Some(same_name);
            }
        }
        let targets = match targets {
            Some(targets) => targets,
            None => (1..)
                .map(|counter| targets_for(&format!("{stem}_copy_{counter}.{extension}")))
                .find(|targets| {
                    let target = &targets[0];
                    free(targets)
                        && !sidecars.has_partner(target)
                        && !taken(&rawtonic_metadata::sidecars::stem_sidecar(target))
                        && !taken(&full_name_sidecar(target))
                        && !taken(&full_name_sidecar(target).with_extension("XMP"))
                })
                .expect("some numbered name is free"),
        };
        destinations.push(targets[0].clone());
        for (file, target) in files.into_iter().zip(targets) {
            planned.insert(target.clone());
            plan.push((file, target));
        }
    }
    let renames = partner_xmp_renames(&destinations, dest);
    for (_, to) in &renames {
        if taken(to) || taken(&to.with_extension("XMP")) || !planned.insert(to.clone()) {
            return Err(conflict(to));
        }
    }
    let mut packets = HashMap::new();
    let mut copies = Vec::new();
    for (source, target) in plan {
        let photo = images.contains(&source);
        copies.push((source.clone(), target.clone()));
        if !photo {
            continue;
        }
        if let Some(packet) = sidecars
            .ambiguous_packet(&source)
            .or_else(|| sidecars.ambiguous_packet(&target))
        {
            return Err(format!(
                "Copy blocked by ambiguous XMP ownership at {}",
                packet.display()
            ));
        }
        let vacated = |path: &Path| {
            renames
                .iter()
                .any(|(from, _)| rawtonic_fs::same_directory_entry(from, path))
        };
        let packet = sidecars.existing(&source).map(|packet| {
            // On case-insensitive Unix volumes both .xmp and .XMP open
            // the same entry. Keep the spelling listed on disk.
            let upper = packet.with_extension("XMP");
            if packet.extension().is_some_and(|ext| ext == "xmp")
                && rawtonic_fs::same_directory_entry(&packet, &upper)
                && fs::read_dir(source.parent().unwrap_or(Path::new("."))).is_ok_and(
                    |mut entries| entries.any(|item| item.is_ok_and(|entry| entry.path() == upper)),
                )
            {
                upper
            } else {
                packet
            }
        });
        let output = packet
            .as_ref()
            .map(|path| xmp_destination(&source, path, &target, &destinations, &sidecars));
        // A pre-existing full-name packet wins even if the incoming JPEG
        // uses the stem form. Never let a copy adopt an unrelated packet.
        let owner = xmp_destination(
            &source,
            &source.with_extension("xmp"),
            &target,
            &destinations,
            &sidecars,
        );
        for path in [
            Some(owner),
            rawtonic_metadata::sidecars::is_developed(&source).then(|| full_name_sidecar(&target)),
        ]
        .into_iter()
        .flatten()
        {
            for spelling in [&path, &path.with_extension("XMP")] {
                if taken(spelling) && !vacated(spelling) {
                    return Err(conflict(spelling));
                }
            }
        }
        if let (Some(packet), Some(output)) = (packet, output) {
            if packets.get(&output) == Some(&packet) {
                continue;
            }
            if planned.contains(&output.with_extension("xmp"))
                || planned.contains(&output.with_extension("XMP"))
            {
                return Err(conflict(&output));
            }
            if let Some(short) = output.file_stem().map(|name| output.with_file_name(name))
                && (short.is_file() || destinations.contains(&short))
                && rawtonic_metadata::sidecars::is_photo_name(&short)
                && destinations
                    .iter()
                    .chain(sidecars.same_stem(&output).iter())
                    .any(|p| {
                        p.file_stem() == output.file_stem()
                            && rawtonic_metadata::sidecars::is_photo_name(p)
                    })
            {
                return Err(format!(
                    "Copy blocked by ambiguous XMP ownership at {}",
                    output.display()
                ));
            }
            planned.insert(output.clone());
            packets.insert(output.clone(), packet.clone());
            copies.push((packet, output));
        }
    }
    Ok(CopyPlan { renames, copies })
}

#[tauri::command]
pub async fn move_files(
    source_paths: Vec<String>,
    destination_folder: String,
    app_handle: AppHandle,
) -> Result<crate::file_operations::OperationSummary, String> {
    crate::file_management::blocking(move || {
        move_files_blocking(source_paths, destination_folder, app_handle)
    })
    .await?
}

/// The steps and label of moving the photos `source_paths` (with their
/// sidecars, virtual copies and companions) into `destination_folder`: a
/// rename on the same drive, a copy move to another (ADR 0016).
fn plan_move(
    source_paths: &[String],
    destination_folder: &str,
) -> Result<(Vec<rawtonic_fileops::Step>, Vec<PathBuf>, String), String> {
    let dest_path = Path::new(destination_folder);
    if !dest_path.is_dir() {
        return Err(format!(
            "Destination is not a folder: {}",
            destination_folder
        ));
    }

    let mut images: Vec<PathBuf> = Vec::new();
    for path in source_paths {
        let image = parse_virtual_path(path).0;
        if !images.contains(&image) {
            images.push(image);
        }
    }
    for image in &images {
        if image.parent() == Some(dest_path) {
            return Err("Cannot move files into the same folder they are already in.".to_string());
        }
    }
    // A session keeps only photos inside its folder: photos moved out of it
    // would go offline there, so such a move is refused before anything
    // moves (the Library offers to move the whole session instead).
    // Catalogs keep originals anywhere.
    if let Some(session) = session_left(&images, dest_path)? {
        return Err(format!(
            "This moves the photos out of the session {}, where they would go offline; nothing was moved. Move the whole session to the drive, or add the drive's folder to a catalog.",
            session.file_name().unwrap_or_default().to_string_lossy()
        ));
    }
    let sidecars = rawtonic_metadata::sidecars::Sidecars::new();
    for image in &images {
        if let Some(packet) =
            sidecars.ambiguous_packet(&dest_path.join(image.file_name().unwrap_or_default()))
        {
            return Err(format!(
                "Move blocked by ambiguous XMP ownership at {}",
                packet.display()
            ));
        }
    }
    let renamed = crate::file_operations::xmp_targets(&images, dest_path);
    // A JPEG there alone keeps its XMP under its own name first, before a
    // RAW of its name arrives (`rawtonic_metadata::sidecars`).
    let steps = crate::file_operations::partner_xmp_renames(&images, dest_path)
        .into_iter()
        .chain(
            crate::file_operations::associated_files(&images)?
                .into_iter()
                .map(|file| {
                    let target = renamed
                        .get(&file)
                        .cloned()
                        .unwrap_or_else(|| dest_path.join(file.file_name().unwrap_or_default()));
                    (file, target)
                }),
        )
        .map(|(file, target)| {
            rawtonic_fileops::Step::moving(file, target).map_err(|e| format!("{e:#}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    rawtonic_fileops::validate_move(&steps).map_err(|e| format!("{e:#}"))?;
    let folder = dest_path.file_name().unwrap_or_default().to_string_lossy();
    let label = if images.len() == 1 {
        format!("Move 1 photo to {folder}")
    } else {
        format!("Move {} photos to {folder}", images.len())
    };
    Ok((steps, images, label))
}

/// The session the photos `images` would leave by moving into
/// `destination` (another folder than any of theirs), if any.
fn session_left(images: &[PathBuf], destination: &Path) -> Result<Option<PathBuf>, String> {
    let to_session = session_above(destination)?;
    for image in images {
        let from_session = session_above(image.parent().unwrap_or(Path::new("")))?;
        if let Some(session) = from_session.filter(|s| Some(s) != to_session.as_ref()) {
            return Ok(Some(session));
        }
    }
    Ok(None)
}

fn move_files_blocking(
    source_paths: Vec<String>,
    destination_folder: String,
    app_handle: AppHandle,
) -> Result<crate::file_operations::OperationSummary, String> {
    let (steps, _, label) = plan_move(&source_paths, &destination_folder)?;
    let op = crate::file_operations::run(&app_handle, "move", &label, steps)?;
    Ok((&op).into())
}

/// What moving photos to a folder involves, for the Library to ask first
/// when they go to another drive.
#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MovePlan {
    /// Some files are copied to another drive (and their originals trashed).
    pub cross_volume: bool,
    pub photos: usize,
    /// Files copied to the other drive (sidecars included).
    pub files: usize,
    pub bytes: u64,
    /// The destination drive's name and its free space.
    pub drive: String,
    pub free_bytes: u64,
    /// The drives the originals are on.
    pub source_drives: Vec<String>,
    /// Why the move cannot be done (nothing is changed then).
    pub refusal: Option<String>,
    /// The move would take photos out of their session, which is not
    /// done: the whole session can be moved there instead (G40).
    pub session_move: Option<crate::session_move::SessionMoveOffer>,
}

#[tauri::command]
pub async fn plan_move_files(
    source_paths: Vec<String>,
    destination_folder: String,
    app: tauri::AppHandle,
) -> Result<MovePlan, String> {
    crate::file_management::blocking(move || {
        plan_move_files_blocking(
            &app.state::<crate::state::export::ExportState>(),
            &source_paths,
            &destination_folder,
        )
    })
    .await?
}

fn plan_move_files_blocking(
    exports: &crate::state::export::ExportState,
    source_paths: &[String],
    destination_folder: &str,
) -> Result<MovePlan, String> {
    let images: Vec<PathBuf> = source_paths
        .iter()
        .map(|path| parse_virtual_path(path).0)
        .collect();
    let destination = Path::new(destination_folder);
    if destination.is_dir()
        && let Some(session) = session_left(&images, destination)?
    {
        return Ok(MovePlan {
            session_move: Some(crate::session_move::offer(exports, &session, destination)),
            ..MovePlan::default()
        });
    }
    let (steps, images, _) = plan_move(source_paths, destination_folder)?;
    Ok(other_drive_plan(&steps, images.len(), destination_folder))
}

/// What the copy moves among `steps` involve (none: a plan that is not
/// across drives): the files and bytes copied, the drives, and why the
/// move cannot be done.
pub(crate) fn other_drive_plan(
    steps: &[rawtonic_fileops::Step],
    photos: usize,
    destination_folder: &str,
) -> MovePlan {
    let pairs: Vec<(PathBuf, PathBuf)> = steps
        .iter()
        .filter(|step| matches!(step.to, rawtonic_fileops::Target::OtherVolume { .. }))
        .filter_map(|step| Some((step.from.clone(), step.target()?.to_path_buf())))
        .collect();
    if pairs.is_empty() {
        return MovePlan::default();
    }
    let mut plan = MovePlan {
        cross_volume: true,
        photos,
        files: pairs.len(),
        ..MovePlan::default()
    };
    // Drives by the names the Library's folder list shows.
    let drive_name = |path: &Path, fallback: String| {
        rawtonic_catalog::folders::shown_volume_name(path).unwrap_or(fallback)
    };
    let mut drives = BTreeSet::new();
    for (source, _) in &pairs {
        if let Ok(info) = rawtonic_fs::volume::volume_info(source) {
            drives.insert(drive_name(source, info.name));
        }
    }
    plan.source_drives = drives.into_iter().collect();
    match rawtonic_fileops::copy_needs(&pairs) {
        Ok(needs) => {
            if let Some(need) = needs.first() {
                plan.bytes = need.bytes;
                plan.files = need.files;
                plan.drive = drive_name(&need.volume.mount_point, need.volume.name.clone());
                plan.free_bytes = need.volume.free_bytes;
                if need.volume.free_bytes
                    < need.bytes.saturating_add(rawtonic_fileops::SPACE_RESERVE)
                {
                    plan.refusal = Some(format!(
                        "{} to copy do not fit on {}: {} free there, and {} are kept free.",
                        rawtonic_fileops::format_bytes(need.bytes),
                        plan.drive,
                        rawtonic_fileops::format_bytes(need.volume.free_bytes),
                        rawtonic_fileops::format_bytes(rawtonic_fileops::SPACE_RESERVE)
                    ));
                }
            }
        }
        Err(e) => plan.refusal = Some(format!("{e:#}")),
    }
    let sources: Vec<PathBuf> = pairs.iter().map(|(source, _)| source.clone()).collect();
    if plan.refusal.is_none()
        && let Err(e) = rawtonic_fileops::probe_folder(Path::new(destination_folder), &sources)
    {
        plan.refusal = Some(format!("{e:#}"));
    }
    plan
}

#[tauri::command]
pub async fn move_folder(
    path: String,
    destination_folder: String,
    app_handle: AppHandle,
) -> Result<crate::file_operations::OperationSummary, String> {
    crate::file_management::blocking(move || {
        let (step, label) = plan_folder_move(Path::new(&path), Path::new(&destination_folder))?;
        let op = crate::file_operations::run(&app_handle, "moveFolder", &label, vec![step])?;
        Ok((&op).into())
    })
    .await?
}

/// What moving a folder involves, for the Library to ask first when it
/// goes to another drive (`photos`: the photographs in it).
#[tauri::command]
pub async fn plan_move_folder(
    path: String,
    destination_folder: String,
    app: tauri::AppHandle,
) -> Result<MovePlan, String> {
    crate::file_management::blocking(move || {
        plan_move_folder_blocking(
            &app.state::<crate::state::export::ExportState>(),
            &path,
            &destination_folder,
        )
    })
    .await?
}

fn plan_move_folder_blocking(
    exports: &crate::state::export::ExportState,
    path: &str,
    destination_folder: &str,
) -> Result<MovePlan, String> {
    {
        let (folder, destination) = (Path::new(&path), Path::new(&destination_folder));
        if let Some(session) = folder_leaves_session(folder, destination)? {
            return Ok(MovePlan {
                session_move: Some(crate::session_move::offer(exports, &session, destination)),
                ..MovePlan::default()
            });
        }
        let (step, _) = plan_folder_move(folder, destination)?;
        let steps = [step];
        if !matches!(steps[0].to, rawtonic_fileops::Target::OtherVolume { .. }) {
            return Ok(MovePlan::default());
        }
        let photos = WalkDir::new(path)
            .follow_links(false)
            .into_iter()
            .flatten()
            .filter(|e| {
                e.file_type().is_file() && crate::formats::is_supported_image_file(e.path())
            })
            .count();
        Ok(other_drive_plan(&steps, photos, destination_folder))
    }
}

/// The step and label of moving the folder `folder`, with everything in
/// it, into `destination`: a rename on the same drive, a copy move of the
/// whole folder to another (ADR 0016). A folder that holds a session or
/// catalog is refused: its database is open and its own paths are relative.
fn plan_folder_move(
    folder: &Path,
    destination: &Path,
) -> Result<(rawtonic_fileops::Step, String), String> {
    let meta = fs::symlink_metadata(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    if !meta.is_dir() {
        return Err(format!("{} is not a folder.", folder.display()));
    }
    if !destination.is_dir() {
        return Err(format!(
            "Destination is not a folder: {}",
            destination.display()
        ));
    }
    let name = folder
        .file_name()
        .ok_or_else(|| format!("{} has no name.", folder.display()))?;
    if folder.parent() == Some(destination) {
        return Err("The folder is already in that folder.".to_string());
    }
    let real = |p: &Path| p.canonical().map_err(|e| format!("{}: {e}", p.display()));
    if real(destination)?.starts_with(real(folder)?) {
        return Err("A folder cannot be moved into itself.".to_string());
    }
    if let Some(marker) = WalkDir::new(folder)
        .follow_links(false)
        .into_iter()
        .flatten()
        .find(|e| {
            e.file_type().is_file()
                && [
                    rawtonic_catalog::layout::SESSION_MANIFEST,
                    rawtonic_catalog::layout::CATALOG_MANIFEST,
                ]
                .contains(&e.file_name().to_string_lossy().as_ref())
        })
    {
        return Err(format!(
            "{} holds a Rawtonic session or catalog ({}); moving it from the Library is not supported.",
            folder.display(),
            marker.path().display()
        ));
    }
    // Photos leaving a session are kept there as missing (an undo brings
    // them back); a folder moves only within its session or outside any.
    let target = destination.join(name);
    // Catalogs keep originals anywhere (`relocate` follows them out).
    let (from_session, to_session) = (
        session_above(real(folder)?.parent().unwrap_or(Path::new("")))?,
        session_above(destination)?,
    );
    if from_session != to_session {
        let session = from_session.or(to_session).unwrap_or_default();
        return Err(format!(
            "A folder can be moved within its session only, not into or out of one ({}).",
            session.display()
        ));
    }
    let step = rawtonic_fileops::Step::moving(folder, target).map_err(|e| format!("{e:#}"))?;
    let label = format!(
        "Move folder {} to {}",
        name.to_string_lossy(),
        destination
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
    );
    Ok((step, label))
}

/// The session the folder `folder` (inside it, not the session folder
/// itself) would leave by moving into `destination`, if any.
fn folder_leaves_session(folder: &Path, destination: &Path) -> Result<Option<PathBuf>, String> {
    if !folder.is_dir()
        || !destination.is_dir()
        || folder
            .join(rawtonic_catalog::layout::SESSION_MANIFEST)
            .is_file()
    {
        return Ok(None);
    }
    let parent = folder
        .canonical()
        .map_err(|e| format!("{}: {e}", folder.display()))?;
    let from = session_above(parent.parent().unwrap_or(Path::new("")))?;
    let to = session_above(destination)?;
    Ok(from.filter(|session| Some(session) != to.as_ref()))
}

/// The session folder holding `folder` (itself or above it), by real
/// places: a link may lead into or out of a session.
fn session_above(folder: &Path) -> Result<Option<PathBuf>, String> {
    let real = folder
        .canonical()
        .map_err(|e| format!("{}: {e}", folder.display()))?;
    Ok(real
        .ancestors()
        .find(|p| p.join(rawtonic_catalog::layout::SESSION_MANIFEST).is_file())
        .map(Path::to_path_buf)
        // The open session's own folders outside it (G38).
        .or_else(|| crate::photo_library::outside_folder_owner(&real)))
}

#[tauri::command]
pub async fn clear_all_sidecars(root_path: String) -> Result<usize, String> {
    crate::file_management::blocking(move || {
        clear_all_sidecars_blocking(root_path, &crate::file_operations::PlatformTrash)
    })
    .await?
}

/// Moves the editor sidecars and EXIF caches below `root_path` to the system
/// Trash (never deletes them): the edits can be put back from there. A file
/// the Trash refuses stays where it is and the error names it.
fn clear_all_sidecars_blocking(
    root_path: String,
    trash: &impl rawtonic_fileops::SystemTrash,
) -> Result<usize, String> {
    if !Path::new(&root_path).exists() {
        return Err(format!("Root path does not exist: {}", root_path));
    }

    let _running = crate::running_operations::begin("Clear all sidecar files");
    let mut trashed = 0;
    let mut failed = Vec::new();
    let walker = WalkDir::new(root_path).into_iter();
    let mut libraries = HashMap::new();

    for entry in walker.filter_map(|e| e.ok()) {
        let path = entry.path();
        if path.is_file()
            && let Some(extension) = path.extension()
            && (extension == photo_ref::SIDECAR_EXTENSION || extension == "rrexif")
        {
            if extension == photo_ref::SIDECAR_EXTENSION && registered_sidecar(path, &mut libraries)
            {
                continue;
            }
            match trash.trash(path) {
                Ok(_) => trashed += 1,
                Err(e) => failed.push(format!("{}: {e:#}", path.display())),
            }
        }
    }

    if failed.is_empty() {
        Ok(trashed)
    } else {
        Err(format!(
            "{trashed} sidecar files moved to the Trash; {} could not be moved and were kept: {}",
            failed.len(),
            failed.join("; ")
        ))
    }
}

/// Whether a `.rrdata` sidecar belongs to a photo (or a virtual copy of one)
/// registered in a session or catalog. Its edits live in that database, which
/// "Clear All Sidecar Files" leaves alone, so the sidecar stays too; when the
/// database cannot be read, it is kept to be safe.
fn registered_sidecar(
    sidecar: &Path,
    libraries: &mut HashMap<PathBuf, Option<rawtonic_catalog::Library>>,
) -> bool {
    let source = match crate::session_bridge::copy_for_sidecar(sidecar) {
        Some((source, _)) => source,
        None => match sidecar.file_name().and_then(|n| n.to_str()) {
            Some(name) => match name.strip_suffix(photo_ref::SIDECAR_SUFFIX) {
                Some(source) => sidecar.with_file_name(source),
                None => return false,
            },
            None => return false,
        },
    };
    let Some(dir) = crate::session_bridge::library_dir_for(&source) else {
        return false;
    };
    match libraries
        .entry(dir.clone())
        .or_insert_with(|| rawtonic_catalog::Library::open(&dir).ok())
    {
        Some(lib) => !matches!(lib.asset_at(&source), Ok(None)),
        None => true,
    }
}

#[tauri::command]
pub fn show_in_finder(path: String) -> Result<(), String> {
    let (source_path, _) = parse_virtual_path(&path);

    #[cfg(target_os = "windows")]
    {
        let source_path_str = source_path.to_string_lossy().to_string();
        Command::new("explorer")
            .args(["/select,", &source_path_str])
            .spawn()
            .map_err(|e| e.to_string())?;
    }

    #[cfg(target_os = "macos")]
    {
        let source_path_str = source_path.to_string_lossy().to_string();
        Command::new("open")
            .args(["-R", &source_path_str])
            .spawn()
            .map_err(|e| e.to_string())?;
    }

    #[cfg(target_os = "linux")]
    {
        if let Some(parent) = source_path.parent() {
            Command::new("xdg-open")
                .arg(parent)
                .spawn()
                .map_err(|e| e.to_string())?;
        } else {
            return Err("Could not get parent directory".into());
        }
    }

    #[cfg(target_os = "ios")]
    {
        return Err("Show in File Manager is not supported on iOS.".into());
    }

    Ok(())
}

#[tauri::command]
pub async fn delete_files_from_disk(
    paths: Vec<String>,
    only_these_names: Option<bool>,
    app_handle: AppHandle,
) -> Result<crate::file_operations::OperationSummary, String> {
    crate::file_management::blocking(move || {
        delete_files_from_disk_blocking(paths, only_these_names.unwrap_or(false), app_handle)
    })
    .await?
}

fn delete_files_from_disk_blocking(
    paths: Vec<String>,
    only_these_names: bool,
    app_handle: AppHandle,
) -> Result<crate::file_operations::OperationSummary, String> {
    let op = crate::file_operations::trash_photos(&app_handle, &paths, false, only_these_names)?;
    Ok((&op).into())
}

#[tauri::command]
pub async fn delete_files_with_associated(
    paths: Vec<String>,
    only_these_names: Option<bool>,
    app_handle: AppHandle,
) -> Result<crate::file_operations::OperationSummary, String> {
    crate::file_management::blocking(move || {
        delete_files_with_associated_blocking(paths, only_these_names.unwrap_or(false), app_handle)
    })
    .await?
}

fn delete_files_with_associated_blocking(
    paths: Vec<String>,
    only_these_names: bool,
    app_handle: AppHandle,
) -> Result<crate::file_operations::OperationSummary, String> {
    let op = crate::file_operations::trash_photos(&app_handle, &paths, true, only_these_names)?;
    Ok((&op).into())
}

/// Before Move to Trash: the refusal it would give for a photo sharing its
/// file (a hard link) with another photo of the library that stays, with
/// the number of photos it moves, or null. Changes nothing, so asking the
/// user leaves the undo history alone.
#[tauri::command]
pub async fn shared_trash_refusal(
    paths: Vec<String>,
    include_associated: bool,
) -> Result<Option<crate::file_operations::SharedTrash>, String> {
    crate::file_management::blocking(move || {
        crate::file_operations::shared_photo_refusal(&paths, include_associated)
    })
    .await?
}

/// The rename dialog's preview: what `rename_files` with this template
/// would do, nothing changed. The photos' facts are kept for the next
/// template while the dialog renames the same photos; `refresh` (a dialog
/// opening) reads them again.
#[tauri::command]
pub async fn preview_rename(
    paths: Vec<String>,
    name_template: String,
    sequence_start: Option<u64>,
    refresh: bool,
) -> Result<super::rename_plan::RenamePlan, String> {
    static KEPT: std::sync::Mutex<Option<(Vec<String>, super::rename_plan::PhotoFacts)>> =
        std::sync::Mutex::new(None);
    crate::file_management::blocking(move || {
        let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
        if refresh || kept.as_ref().is_none_or(|(p, _)| *p != paths) {
            *kept = Some((paths.clone(), Default::default()));
        }
        let (_, facts) = kept.as_mut().expect("just set");
        super::rename_plan::plan_rename_with(
            &paths,
            &name_template,
            sequence_start.unwrap_or(1),
            facts,
        )
    })
    .await
}

/// Renames `paths` after `name_template` (its counter from
/// `sequence_start`) as previewed: `expected` is the previewed plan's
/// files; if the files changed since, nothing is renamed.
#[tauri::command]
pub async fn rename_files(
    paths: Vec<String>,
    name_template: String,
    sequence_start: Option<u64>,
    expected: Vec<super::rename_plan::PlannedFile>,
    app_handle: AppHandle,
) -> Result<Vec<String>, String> {
    crate::file_management::blocking(move || {
        let steps = checked_rename_steps(
            &paths,
            &name_template,
            sequence_start.unwrap_or(1),
            &expected,
        )?;
        let Some((plan, steps, label)) = steps else {
            return Ok(paths);
        };
        crate::file_operations::run(&app_handle, "rename", &label, steps)?;
        Ok(paths.iter().map(|p| plan.renamed(p)).collect())
    })
    .await?
}

/// The plan for renaming `paths` after `template`, its journal steps and
/// label, if it is the one previewed (`expected`) and nothing stops it;
/// `None` when no name changes.
pub(crate) fn checked_rename_steps(
    paths: &[String],
    template: &str,
    sequence_start: u64,
    expected: &[super::rename_plan::PlannedFile],
) -> Result<
    Option<(
        super::rename_plan::RenamePlan,
        Vec<rawtonic_fileops::Step>,
        String,
    )>,
    String,
> {
    let plan = super::rename_plan::plan_rename_with(
        paths,
        template,
        sequence_start,
        &mut Default::default(),
    );
    let files = plan.files();
    if files != expected {
        return Err(
            "The files changed since the preview; nothing was renamed. Open Rename again to see the new names."
                .to_string(),
        );
    }
    if plan.blocked() {
        return Err("The rename cannot be done as planned; nothing was renamed.".to_string());
    }
    if files.is_empty() {
        return Ok(None);
    }
    let renamed = plan.photos.iter().filter(|p| !p.files.is_empty()).count();
    let label = if renamed == 1 {
        "Rename 1 photo".to_string()
    } else {
        format!("Rename {renamed} photos")
    };
    let steps = files
        .iter()
        .map(|f| rawtonic_fileops::Step::rename(&f.from, &f.to))
        .collect();
    Ok(Some((plan, steps, label)))
}

#[tauri::command]
pub async fn create_virtual_copy(
    source_virtual_path: String,
    target_album_id: Option<String>,
    app_handle: AppHandle,
) -> Result<String, String> {
    crate::file_management::blocking(move || {
        create_virtual_copy_blocking(source_virtual_path, target_album_id, app_handle)
    })
    .await?
}

/// A new virtual copy's path (`<photo>?vc=<id>`) and sidecar, with an id
/// (from `new_id`) no copy of the photograph has yet: writing a taken one
/// would replace that copy's edit. `taken`: whether a copy's sidecar is in use.
fn new_copy_path(
    source: &Path,
    taken: impl Fn(&Path) -> bool,
    mut new_id: impl FnMut() -> String,
) -> Result<(String, PathBuf), String> {
    for _ in 0..16 {
        let path = PhotoRef::of_path(source, Some(&new_id())).format();
        let (_, sidecar) = parse_virtual_path(&path);
        if !taken(&sidecar) {
            return Ok((path, sidecar));
        }
    }
    Err("Could not find a free id for the virtual copy".to_string())
}

/// Picks a free copy id and writes the new copy (`write`: its path and
/// sidecar) as one step: two copies made at the same moment never take the
/// same id (the check would see neither written yet).
fn create_copy(
    source: &Path,
    taken: impl Fn(&Path) -> bool,
    new_id: impl FnMut() -> String,
    write: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<String, String> {
    static CREATING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = CREATING.lock().unwrap_or_else(|e| e.into_inner());
    let (path, sidecar) = new_copy_path(source, taken, new_id)?;
    write(&sidecar)?;
    Ok(path)
}

fn create_virtual_copy_blocking(
    source_virtual_path: String,
    target_album_id: Option<String>,
    app_handle: AppHandle,
) -> Result<String, String> {
    let (source_path, source_sidecar_path) = parse_virtual_path(&source_virtual_path);

    let bytes = new_copy_state(&source_sidecar_path)?;
    let new_virtual_path = create_copy(
        &source_path,
        crate::session_bridge::copy_exists,
        || Uuid::new_v4().to_string()[..6].to_string(),
        |sidecar| {
            crate::session_bridge::write_editor_sidecar_from(
                sidecar,
                &bytes,
                &crate::session_bridge::SidecarBase::File(None),
            )
            .map_err(|e| format!("Failed to copy sidecar file: {}", e))
        },
    )?;

    if let Some(album_id) = target_album_id {
        let _ = add_to_album_blocking(
            &album_id,
            std::slice::from_ref(&new_virtual_path),
            &app_handle,
        );
    }

    Ok(new_virtual_path)
}

/// A photograph's editor state for a new virtual copy of it: its snapshots
/// stay the photograph's (the copy takes its own). Bytes without any are
/// kept as they are.
/// The editor state a new virtual copy of the photograph whose state is
/// `source_sidecar_path` starts with: its sidecar, or for an offline
/// photograph the library's, without snapshots and EXIF of its own
/// (`without_own_exif`). Written through the library, which keeps the copy
/// (offline it is kept there only). An error when its edits are there and
/// cannot be read: the copy would start without them.
pub(crate) fn new_copy_state(source_sidecar_path: &Path) -> Result<Vec<u8>, String> {
    let file = crate::session_bridge::check_sidecar(source_sidecar_path)
        .and_then(|()| rawtonic_fs::read_optional(source_sidecar_path));
    let in_library = || {
        crate::session_bridge::read_editor_sidecar(source_sidecar_path)
            .and_then(|state| serde_json::to_vec_pretty(&state).ok())
    };
    let source_state = match file {
        Ok(Some(bytes)) => Some(bytes),
        Ok(None) => in_library(),
        Err(e) => Some(in_library().ok_or_else(|| crate::exif_processing::unreadable_edits(e))?),
    };
    match source_state {
        Some(bytes) => without_own_exif(without_snapshots(bytes)?),
        None => serde_json::to_vec_pretty(&ImageMetadata::default()).map_err(|e| e.to_string()),
    }
}

/// An editor state without EXIF (`exif`, `exifOverrides`): a virtual
/// copy's EXIF edits are its master's (`update_exif_of`), so a new copy's
/// sidecar starts without any (SCW1).
fn without_own_exif(bytes: Vec<u8>) -> Result<Vec<u8>, String> {
    match serde_json::from_slice::<serde_json::Value>(&bytes) {
        Ok(mut state) if state.get("exif").is_some() || state.get("exifOverrides").is_some() => {
            if let Some(map) = state.as_object_mut() {
                map.remove("exif");
                map.remove("exifOverrides");
            }
            serde_json::to_vec_pretty(&state).map_err(|e| e.to_string())
        }
        _ => Ok(bytes),
    }
}

pub(crate) fn without_snapshots(bytes: Vec<u8>) -> Result<Vec<u8>, String> {
    use rawtonic_catalog::snapshots::{SIDECAR_KEY, STRINGS_KEY};
    match serde_json::from_slice::<serde_json::Value>(&bytes) {
        Ok(mut state) if state.get(SIDECAR_KEY).is_some() || state.get(STRINGS_KEY).is_some() => {
            if let Some(map) = state.as_object_mut() {
                map.remove(SIDECAR_KEY);
                map.remove(STRINGS_KEY);
            }
            serde_json::to_vec_pretty(&state).map_err(|e| e.to_string())
        }
        _ => Ok(bytes),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn read(path: &Path) -> String {
        fs::read_to_string(path).unwrap()
    }

    #[test]
    fn a_folder_move_is_one_step_and_refuses_what_cannot_move() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonical().unwrap();
        let (folder, dest) = (root.join("Shoot"), root.join("Archive"));
        write(&folder.join("Day 1/A.RAF"), "a");
        fs::create_dir(&dest).unwrap();
        let (step, label) = plan_folder_move(&folder, &dest).unwrap();
        assert_eq!(step.from, folder);
        assert_eq!(step.target(), Some(dest.join("Shoot").as_path()));
        assert!(matches!(step.to, rawtonic_fileops::Target::Path { .. }));
        assert_eq!(label, "Move folder Shoot to Archive");
        let refused = |from: &Path, to: &Path, expected: &str| {
            let error = plan_folder_move(from, to).unwrap_err();
            assert!(error.contains(expected), "{error}");
        };
        refused(&folder, &folder.join("Day 1"), "into itself");
        refused(&folder.join("Day 1"), &folder, "already in that folder");
        refused(&folder.join("Day 1/A.RAF"), &dest, "is not a folder");
        // Into or out of a session, never; within one, yes.
        let job = root.join("Job");
        write(&job.join("session.json"), "{}");
        write(&job.join("Capture/Day 2/B.RAF"), "b");
        fs::create_dir_all(job.join("Selects")).unwrap();
        refused(&folder, &job.join("Selects"), "within its session only");
        refused(&job.join("Capture/Day 2"), &dest, "within its session only");
        plan_folder_move(&job.join("Capture/Day 2"), &job.join("Selects")).unwrap();
        // By the real places: links into and out of the session.
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&dest, job.join("Selects/Out")).unwrap();
            std::os::unix::fs::symlink(job.join("Selects"), root.join("In")).unwrap();
            refused(
                &job.join("Capture/Day 2"),
                &job.join("Selects/Out"),
                "within its session only",
            );
            refused(&folder, &root.join("In"), "within its session only");
        }
        // A catalog's folders go anywhere.
        let catalog = root.join("Catalog");
        write(&catalog.join("catalog.json"), "{}");
        write(&catalog.join("Photos/2026/C.RAF"), "c");
        plan_folder_move(&catalog.join("Photos/2026"), &dest).unwrap();
        plan_folder_move(&folder, &catalog.join("Photos")).unwrap();
        // A session (or catalog) inside: its database may be open.
        write(&folder.join("Day 1/Job/session.json"), "{}");
        refused(&folder, &dest, "holds a Rawtonic session or catalog");
    }

    /// Session photos never move out of their session (they would go
    /// offline there): such a move is refused before anything moves, also
    /// through a link and into another session. Within the session, into
    /// it and anything a catalog holds move.
    #[test]
    fn moving_a_raw_with_xmp_beside_a_lone_jpeg_preserves_both_packets_through_undo_and_redo() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonical().unwrap();
        let from = root.join("From");
        let to = root.join("To");
        let raw = from.join("A.NEF");
        write(&raw, "raw");
        write(&from.join("A.xmp"), "raw packet");
        write(&to.join("A.JPG"), "jpeg");
        write(&to.join("A.xmp"), "jpeg packet");
        let (steps, ..) =
            plan_move(&[raw.to_string_lossy().into_owned()], &to.to_string_lossy()).unwrap();
        let journal = rawtonic_fileops::Journal::open(&root.join("journal.sqlite")).unwrap();
        let trash = rawtonic_fileops::NoSystemTrash;
        let op = journal.execute("move", "Move", steps, &trash).unwrap();
        let moved = || {
            assert_eq!(read(&to.join("A.NEF")), "raw");
            assert_eq!(read(&to.join("A.xmp")), "raw packet");
            assert_eq!(read(&to.join("A.JPG.xmp")), "jpeg packet");
            assert_eq!(read(&to.join("A.JPG")), "jpeg");
        };
        moved();
        journal.undo(&op.id, &trash).unwrap();
        assert_eq!(read(&from.join("A.NEF")), "raw");
        assert_eq!(read(&from.join("A.xmp")), "raw packet");
        assert_eq!(read(&to.join("A.xmp")), "jpeg packet");
        assert!(!to.join("A.JPG.xmp").exists());
        journal.redo(&op.id, &trash).unwrap();
        moved();
    }

    #[test]
    fn moving_a_jpeg_takes_its_xmp_beside_other_editors_settings() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonical().unwrap();
        let from = root.join("From");
        let to = root.join("To");
        fs::create_dir(&to).unwrap();
        let jpg = from.join("A.JPG");
        write(&jpg, "jpeg");
        write(&from.join("A.NEF"), "raw");
        write(&from.join("A.xmp"), "raw packet");
        write(&from.join("A.JPG.xmp"), "jpeg packet");
        write(&from.join("A.JPG.dop"), "jpeg editor settings");
        write(&from.join("A.NEF.pp3"), "raw editor settings");
        let (steps, ..) =
            plan_move(&[jpg.to_string_lossy().into_owned()], &to.to_string_lossy()).unwrap();
        let journal = rawtonic_fileops::Journal::open(&root.join("journal.sqlite")).unwrap();
        let trash = rawtonic_fileops::NoSystemTrash;
        let op = journal.execute("move", "Move", steps, &trash).unwrap();
        // After the move the JPEG is alone, but its own full-name packet still belongs to it.
        assert_eq!(read(&to.join("A.JPG")), "jpeg");
        assert_eq!(read(&to.join("A.JPG.xmp")), "jpeg packet");
        assert_eq!(read(&from.join("A.xmp")), "raw packet");
        assert_eq!(read(&from.join("A.JPG.dop")), "jpeg editor settings");
        assert_eq!(read(&from.join("A.NEF.pp3")), "raw editor settings");
        journal.undo(&op.id, &trash).unwrap();
        assert_eq!(read(&from.join("A.JPG.xmp")), "jpeg packet");
        assert!(!to.join("A.JPG.xmp").exists());
    }

    #[test]
    fn photos_are_never_moved_out_of_their_session() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonical().unwrap();
        let job = root.join("Job");
        rawtonic_catalog::Library::create(&job, "Job", rawtonic_catalog::Mode::Session).unwrap();
        let photo = job.join("Capture/A.NEF");
        write(&photo, "a");
        write(&job.join("Capture/A.NEF.rrdata"), "{}");
        fs::create_dir_all(job.join("Selects")).unwrap();
        let drive = root.join("Drive/Shoots");
        fs::create_dir_all(&drive).unwrap();
        let other = root.join("Other");
        rawtonic_catalog::Library::create(&other, "Other", rawtonic_catalog::Mode::Session)
            .unwrap();
        let source = [photo.to_string_lossy().into_owned()];
        let refused = |to: &Path| {
            let error = plan_move(&source, &to.to_string_lossy()).unwrap_err();
            assert!(error.contains("out of the session Job"), "{error}");
            assert!(error.contains("nothing was moved"), "{error}");
        };
        refused(&drive);
        refused(&other.join("Capture"));
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&drive, job.join("Selects/Out")).unwrap();
            refused(&job.join("Selects/Out"));
        }
        assert_eq!(read(&photo), "a");
        let (steps, ..) = plan_move(&source, &job.join("Selects").to_string_lossy()).unwrap();
        assert_eq!(steps.len(), 2);
        // Into the session from outside, and a catalog's photos anywhere.
        let loose = root.join("Loose/B.NEF");
        write(&loose, "b");
        plan_move(
            &[loose.to_string_lossy().into_owned()],
            &job.join("Selects").to_string_lossy(),
        )
        .unwrap();
        let catalog = root.join("Catalog");
        write(&catalog.join("catalog.json"), "{}");
        let kept = catalog.join("Photos/C.NEF");
        write(&kept, "c");
        plan_move(
            &[kept.to_string_lossy().into_owned()],
            &drive.to_string_lossy(),
        )
        .unwrap();
    }

    /// Where photos or a folder would leave their session, the plan offers
    /// the whole session instead (G40), saying why when that cannot go
    /// there either; nothing moves while planning.
    #[test]
    fn a_move_out_of_the_session_offers_the_whole_session() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonical().unwrap();
        let job = root.join("Job");
        rawtonic_catalog::Library::create(&job, "Job", rawtonic_catalog::Mode::Session).unwrap();
        let photo = job.join("Capture/A.NEF");
        write(&photo, "a");
        let drive = root.join("Drive/Shoots");
        fs::create_dir_all(&drive).unwrap();
        let source = [photo.to_string_lossy().into_owned()];

        let plan = plan_move_files_blocking(
            &crate::state::export::ExportState::default(),
            &source,
            &drive.to_string_lossy(),
        )
        .unwrap();
        let offer = plan.session_move.expect("offered");
        assert_eq!(offer.session, job.to_string_lossy());
        assert_eq!(offer.name, "Job");
        assert_eq!(offer.destination, drive.to_string_lossy());
        assert_eq!(offer.refusal, None);
        assert!(!offer.cross_volume);
        assert!(!plan.cross_volume);
        // A folder of the session moved out offers the same.
        let folder = job.join("Capture");
        let plan = plan_move_folder_blocking(
            &crate::state::export::ExportState::default(),
            &folder.to_string_lossy(),
            &drive.to_string_lossy(),
        )
        .unwrap();
        assert_eq!(
            plan.session_move.expect("offered").session,
            job.to_string_lossy()
        );
        // Within the session nothing is offered.
        fs::create_dir_all(job.join("Selects")).unwrap();
        let plan = plan_move_files_blocking(
            &crate::state::export::ExportState::default(),
            &source,
            &job.join("Selects").to_string_lossy(),
        )
        .unwrap();
        assert!(plan.session_move.is_none());
        // A name clash: offered, with why it cannot go there.
        fs::create_dir_all(drive.join("Job")).unwrap();
        let plan = plan_move_files_blocking(
            &crate::state::export::ExportState::default(),
            &source,
            &drive.to_string_lossy(),
        )
        .unwrap();
        let refusal = plan.session_move.unwrap().refusal.expect("refused");
        assert!(
            refusal.contains("already holds something named Job"),
            "{refusal}"
        );
        assert_eq!(read(&photo), "a");
    }

    /// A Trash folder that records what it was given (and refuses `refuse`).
    struct FakeTrash {
        dir: PathBuf,
        got: std::sync::Mutex<Vec<PathBuf>>,
        refuse: Option<PathBuf>,
    }
    impl FakeTrash {
        fn new(dir: PathBuf, refuse: Option<PathBuf>) -> Self {
            fs::create_dir_all(&dir).unwrap();
            Self {
                dir,
                got: Default::default(),
                refuse,
            }
        }
    }
    impl rawtonic_fileops::SystemTrash for FakeTrash {
        fn trash(&self, path: &Path) -> anyhow::Result<String> {
            if self.refuse.as_deref() == Some(path) {
                anyhow::bail!("Trash full");
            }
            // Quitting asks while files go to the Trash (QUITOPS1).
            let listed = crate::running_operations::listed();
            assert!(
                listed.iter().any(|l| l == "Clear all sidecar files"),
                "{listed:?}"
            );
            let mut got = self.got.lock().unwrap();
            let item = self.dir.join(got.len().to_string());
            fs::rename(path, &item)?;
            got.push(path.to_path_buf());
            Ok(item.display().to_string())
        }
        fn restore(&self, _: &str, _: &Path) -> anyhow::Result<()> {
            Ok(())
        }
        fn contains(&self, _: &str) -> bool {
            true
        }
    }

    #[test]
    fn clearing_sidecars_moves_them_to_the_trash_and_names_any_it_could_not() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonical().unwrap();
        for name in [
            "a.jpg",
            "a.jpg.rrdata",
            "b.jpg",
            "b.jpg.rrexif",
            "c.jpg.rrdata",
        ] {
            write(&root.join(name), name);
        }
        let trash = FakeTrash::new(tmp.path().join("Trash"), Some(root.join("c.jpg.rrdata")));
        let error =
            clear_all_sidecars_blocking(root.to_string_lossy().into_owned(), &trash).unwrap_err();
        assert!(error.contains("2 sidecar files moved"), "{error}");
        assert!(error.contains("c.jpg.rrdata: Trash full"), "{error}");
        let mut got = trash.got.into_inner().unwrap();
        got.sort();
        assert_eq!(got, [root.join("a.jpg.rrdata"), root.join("b.jpg.rrexif")]);
        // In the Trash, not deleted; the refused one stays where it was.
        assert_eq!(fs::read_dir(tmp.path().join("Trash")).unwrap().count(), 2);
        assert!(root.join("c.jpg.rrdata").is_file());
        // The photos themselves are never touched.
        assert!(root.join("a.jpg").is_file() && root.join("b.jpg").is_file());

        let trash = FakeTrash::new(tmp.path().join("Trash2"), None);
        assert_eq!(
            clear_all_sidecars_blocking(root.to_string_lossy().into_owned(), &trash),
            Ok(1)
        );
    }

    #[test]
    fn a_new_virtual_copy_never_takes_an_existing_copys_id() {
        let tmp = tempfile::tempdir().unwrap();
        let photo = tmp.path().join("photo.raf");
        write(&photo, "raw");
        let (_, taken) = parse_virtual_path(&format!("{}?vc=aaaaaa", photo.display()));
        write(&taken, "the existing copy's edit");
        let mut ids = ["aaaaaa", "bbbbbb"].into_iter().map(String::from);
        let (path, sidecar) =
            new_copy_path(&photo, |p| p.exists(), || ids.next().unwrap()).unwrap();
        assert!(path.ends_with("?vc=bbbbbb"));
        assert_ne!(sidecar, taken);
        assert_eq!(read(&taken), "the existing copy's edit");
        // Only taken ids: an error, nothing replaced.
        assert!(new_copy_path(&photo, |_| true, || "aaaaaa".to_string()).is_err());
    }

    #[test]
    fn copies_made_at_the_same_moment_with_the_same_id_both_keep_their_edit() {
        let tmp = tempfile::tempdir().unwrap();
        let photo = tmp.path().join("photo.raf");
        write(&photo, "raw");
        // Both draw the same id first; the check and the write are one step.
        let made: Vec<_> = (0..2)
            .map(|n| {
                let photo = photo.clone();
                std::thread::spawn(move || {
                    let mut ids = ["cccccc", "dddddd"].into_iter().map(String::from);
                    create_copy(
                        &photo,
                        |p| p.exists(),
                        || ids.next().unwrap(),
                        |sidecar| {
                            // Slow enough for the other to look meanwhile.
                            std::thread::sleep(std::time::Duration::from_millis(50));
                            fs::write(sidecar, format!("edit {n}")).map_err(|e| e.to_string())
                        },
                    )
                    .unwrap()
                })
            })
            .collect::<Vec<_>>()
            .into_iter()
            .map(|t| t.join().unwrap())
            .collect();
        assert_ne!(made[0], made[1]);
        let mut edits: Vec<_> = made
            .iter()
            .map(|path| read(&parse_virtual_path(path).1))
            .collect();
        edits.sort();
        assert_eq!(edits, ["edit 0", "edit 1"]);
    }

    #[test]
    fn photos_of_the_same_name_copied_together_both_arrive() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonical().unwrap();
        let (a, b, dest) = (
            root.join("A/photo.jpg"),
            root.join("B/photo.jpg"),
            root.join("C"),
        );
        write(&a, "a");
        write(&root.join("A/photo.jpg.rrdata"), "edits a");
        write(&b, "b");
        write(&root.join("B/photo.jpg.rrdata"), "edits b");
        fs::create_dir(&dest).unwrap();

        copy_files_blocking(
            vec![
                a.to_string_lossy().into_owned(),
                b.to_string_lossy().into_owned(),
            ],
            dest.to_string_lossy().into_owned(),
            None,
        )
        .unwrap();
        // In the order given: the second one gets a numbered name, with its
        // own sidecar; nothing is replaced.
        assert_eq!(read(&dest.join("photo.jpg")), "a");
        assert_eq!(read(&dest.join("photo.jpg.rrdata")), "edits a");
        assert_eq!(read(&dest.join("photo_copy_1.jpg")), "b");
        assert_eq!(read(&dest.join("photo_copy_1.jpg.rrdata")), "edits b");
        assert_eq!(fs::read_dir(&dest).unwrap().count(), 4);
    }

    #[test]
    fn copying_never_replaces_a_file() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonical().unwrap();
        let (a, dest) = (root.join("A/photo.jpg"), root.join("C"));
        write(&a, "a");
        write(&root.join("A/photo.jpg.rrdata"), "edits a");
        // Only the sidecar's name is taken: the copy stops before writing.
        write(&dest.join("photo.jpg.rrdata"), "other edits");
        let error = copy_files_blocking(
            vec![a.to_string_lossy().into_owned()],
            dest.to_string_lossy().into_owned(),
            None,
        )
        .unwrap_err();
        assert!(error.message.contains("already exists"), "{error:?}");
        assert!(!dest.join("photo.jpg").exists());
        assert_eq!(read(&dest.join("photo.jpg.rrdata")), "other edits");

        // The write itself refuses a file that appeared after planning.
        write(&dest.join("late.jpg"), "late");
        assert!(copy_to_new(&a, &dest.join("late.jpg")).is_err());
        assert_eq!(read(&dest.join("late.jpg")), "late");
    }

    #[test]
    fn clearing_sidecars_leaves_session_photos_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonical().unwrap();
        let session = root.join("Job");
        rawtonic_catalog::Library::create(&session, "Job", rawtonic_catalog::Mode::Session)
            .unwrap();
        let photo = session.join("Capture/A.RAF");
        write(&photo, "a");
        rawtonic_catalog::Library::open(&session)
            .unwrap()
            .add_asset(&photo)
            .unwrap();
        for sidecar in ["Capture/A.RAF.rrdata", "Capture/A.RAF.c0ffee.rrdata"] {
            write(&session.join(sidecar), "{}");
        }
        write(&session.join("Capture/A.RAF.rrexif"), "{}");
        write(&root.join("Folder/B.jpg"), "b");
        write(&root.join("Folder/B.jpg.rrdata"), "{}");

        let trash = FakeTrash::new(tmp.path().join("Trash"), None);
        let deleted =
            clear_all_sidecars_blocking(root.to_string_lossy().into_owned(), &trash).unwrap();
        // The session keeps the edits (its database is what counts); the
        // folder's sidecar and the EXIF cache go.
        assert_eq!(deleted, 2);
        assert!(session.join("Capture/A.RAF.rrdata").is_file());
        assert!(session.join("Capture/A.RAF.c0ffee.rrdata").is_file());
        assert!(!session.join("Capture/A.RAF.rrexif").exists());
        assert!(!root.join("Folder/B.jpg.rrdata").exists());
        assert!(root.join("Folder/B.jpg").is_file());
    }

    #[test]
    fn a_copy_into_its_own_folder_takes_a_name_free_for_all_its_files() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonical().unwrap();
        let a = root.join("A/photo.jpg");
        write(&a, "a");
        write(&root.join("A/photo.jpg.rrdata"), "edits");
        // A stray sidecar holds the first numbered name.
        write(&root.join("A/photo_copy_1.jpg.rrdata"), "stray");
        let plan = plan_copies(std::slice::from_ref(&a), &root.join("A")).unwrap();
        assert_eq!(
            plan.copies,
            vec![
                (a.clone(), root.join("A/photo_copy_2.jpg")),
                (
                    root.join("A/photo.jpg.rrdata"),
                    root.join("A/photo_copy_2.jpg.rrdata")
                ),
            ]
        );
    }

    #[test]
    fn copying_a_jpeg_keeps_the_actual_spelling_of_its_own_xmp() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonical().unwrap();
        let jpeg = root.join("Source/A.JPG");
        let packet = jpeg.with_file_name("A.JPG.XMP");
        write(&jpeg, "jpeg");
        write(&packet, "jpeg packet");
        write(&jpeg.with_file_name("A.JPG.dop"), "editor settings");
        write(&jpeg.with_file_name("A.NEF"), "raw");
        write(&jpeg.with_file_name("A.xmp"), "raw packet");
        let to = root.join("Copies");
        let plan = plan_copies(std::slice::from_ref(&jpeg), &to).unwrap();
        assert_eq!(
            plan.copies,
            [(jpeg, to.join("A.JPG")), (packet, to.join("A.JPG.XMP"))]
        );
    }

    #[cfg(unix)]
    #[test]
    fn moving_a_hard_linked_photo_onto_its_other_link_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonical().unwrap();
        let dir = root.join("Job");
        let lib = rawtonic_catalog::Library::create(&dir, "Job", rawtonic_catalog::Mode::Session)
            .unwrap();
        let capture = dir.join("Capture");
        let selects = dir.join("Selects");
        let src = capture.join("A.RAF");
        let dst = selects.join("A.RAF");
        write(&src, "raw bytes");
        fs::hard_link(&src, &dst).unwrap();

        let src_asset = lib.add_asset(&src).unwrap();
        let dst_asset = lib.add_asset(&dst).unwrap();
        let mut src_meta = lib.metadata(&src_asset.id).unwrap();
        src_meta.rating = 2;
        lib.set_metadata(&src_asset.id, &src_meta).unwrap();
        let mut dst_meta = lib.metadata(&dst_asset.id).unwrap();
        dst_meta.rating = 5;
        lib.set_metadata(&dst_asset.id, &dst_meta).unwrap();
        let album = lib.create_collection("Best", None).unwrap();
        lib.add_to_collection(&album.id, std::slice::from_ref(&dst_asset.id))
            .unwrap();

        let planned = plan_move(
            &[src.to_string_lossy().into_owned()],
            &selects.to_string_lossy(),
        );
        if let Ok((steps, _, label)) = planned {
            let journal = rawtonic_fileops::Journal::open(&root.join("journal.sqlite")).unwrap();
            let trash = rawtonic_fileops::NoSystemTrash;
            let op = journal.execute("move", &label, steps, &trash).unwrap();
            crate::file_operations::sync_catalog(&op, true).unwrap();
            let dst_now = lib.asset_at(&dst).unwrap().unwrap();
            let original_dst = lib.asset(&dst_asset.id).unwrap();
            panic!(
                "plan_move allowed moving hard link onto existing hard link: op state={:?}, \
                 source still exists={}, Selects/A.RAF now has rating {} (was 5), \
                 original Selects asset rel_path={:?} missing={}",
                op.state,
                src.exists(),
                dst_now.rating,
                original_dst.rel_path,
                original_dst.missing,
            );
        }
        assert!(src.is_file() && dst.is_file());
        assert_eq!(lib.asset_at(&dst).unwrap().unwrap().rating, 5);
        assert_eq!(lib.asset_at(&src).unwrap().unwrap().rating, 2);
    }

    #[test]
    fn copying_a_raw_beside_a_lone_jpeg_preserves_the_jpegs_xmp_ownership() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonical().unwrap();
        let src = root.join("From");
        let dst = root.join("To");
        let raw = src.join("A.NEF");
        write(&raw, "raw");
        write(&dst.join("A.JPG"), "jpeg");
        write(&dst.join("A.xmp"), "jpeg packet");

        copy_files_blocking(
            vec![raw.to_string_lossy().into_owned()],
            dst.to_string_lossy().into_owned(),
            None,
        )
        .unwrap();

        let jpeg_xmp = rawtonic_metadata::existing_sidecar(&dst.join("A.JPG"));
        let raw_xmp = rawtonic_metadata::existing_sidecar(&dst.join("A.NEF"));
        assert_eq!(
            jpeg_xmp.as_deref().map(read).as_deref(),
            Some("jpeg packet"),
            "A.JPG lost its XMP sidecar after A.NEF was copied in; jpeg_xmp={jpeg_xmp:?}, raw_xmp={raw_xmp:?}"
        );
        assert_eq!(
            raw_xmp, None,
            "copied A.NEF silently stole A.JPG's XMP sidecar: {raw_xmp:?}"
        );
    }

    #[test]
    fn copying_a_raw_with_a_stem_xmp_copies_its_xmp_sidecar() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonical().unwrap();
        let src = root.join("From");
        let dst = root.join("To");
        fs::create_dir_all(&dst).unwrap();
        let raw = src.join("B.NEF");
        write(&raw, "raw");
        write(&src.join("B.xmp"), "raw packet");

        copy_files_blocking(
            vec![raw.to_string_lossy().into_owned()],
            dst.to_string_lossy().into_owned(),
            None,
        )
        .unwrap();

        let copied_xmp = rawtonic_metadata::existing_sidecar(&dst.join("B.NEF"));
        assert_eq!(
            copied_xmp.as_deref().map(read).as_deref(),
            Some("raw packet"),
            "B.xmp was silently dropped by copy_files_blocking; copied_xmp={copied_xmp:?}"
        );
    }

    #[test]
    fn copies_resolve_the_final_stem_for_pairs_and_numbered_names() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let copy = |names: &[&str], dest: &Path| {
            copy_files_blocking(
                names
                    .iter()
                    .map(|name| dir.join(name).to_string_lossy().into_owned())
                    .collect(),
                dest.to_string_lossy().into_owned(),
                None,
            )
        };
        for file in [
            "A.NEF",
            "A.JPG",
            "A.xmp",
            "A_copy_1.xmp",
            "B.ARW",
            "B.DNG",
            "B.xmp",
        ] {
            write(&dir.join(file), file);
        }
        copy(&["A.JPG", "A.NEF", "B.ARW", "B.DNG"], dir).unwrap();
        assert_eq!(read(&dir.join("A_copy_2.xmp")), "A.xmp");
        assert_eq!(read(&dir.join("A_copy_1.xmp")), "A_copy_1.xmp");
        assert_eq!(read(&dir.join("B_copy_1.xmp")), "B.xmp");
        assert!(rawtonic_metadata::existing_sidecar(&dir.join("A_copy_2.JPG")).is_none());
        let dest = dir.join("to");
        fs::create_dir(&dest).unwrap();
        copy(&["A.JPG"], &dest).unwrap();
        assert!(!dest.join("A.xmp").exists());
        write(&dir.join("other/A.xmp"), "jpeg packet");
        write(&dir.join("other/A.JPG"), "jpeg");
        let dest = dir.join("both");
        fs::create_dir(&dest).unwrap();
        copy(&["other/A.JPG", "A.NEF"], &dest).unwrap();
        assert_eq!(read(&dest.join("A.JPG.xmp")), "jpeg packet");
        assert_eq!(read(&dest.join("A.xmp")), "A.xmp");
    }

    #[test]
    fn failed_copy_reports_partner_once() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let dest = dir.join("to");
        let records = dir.join("records");
        write(&dest.join("A.JPG"), "jpeg");
        write(&dest.join("A.xmp"), "jpeg packet");
        write(&dir.join("A.NEF"), "raw");
        let error = copy_files_blocking(
            ["A.NEF", "missing/B.NEF"]
                .map(|name| dir.join(name).to_string_lossy().into_owned())
                .to_vec(),
            dest.to_string_lossy().into_owned(),
            Some(&records),
        )
        .unwrap_err();
        assert_eq!(read(&dest.join("A.JPG.xmp")), "jpeg packet");
        assert_eq!(
            error.renamed,
            [(
                dest.join("A.xmp").display().to_string(),
                dest.join("A.JPG.xmp").display().to_string()
            )]
        );
        assert_eq!(std::fs::read_dir(records).unwrap().count(), 0);
    }

    #[test]
    fn orphan_xmp_blocks_even_a_copy_without_metadata() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let dest = dir.join("to");
        write(&dest.join("A.xmp"), "unowned");
        write(&dir.join("A.NEF"), "raw");
        let error = copy_files_blocking(
            vec![dir.join("A.NEF").to_string_lossy().into_owned()],
            dest.to_string_lossy().into_owned(),
            None,
        )
        .unwrap_err();
        assert!(error.message.contains("already exists"), "{error:?}");
        assert!(!dest.join("A.NEF").exists());
        assert_eq!(read(&dest.join("A.xmp")), "unowned");
    }

    #[test]
    fn copy_checks_all_packets_first_and_restores_a_partner_on_failure() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let dest = dir.join("to");
        write(&dest.join("A.JPG"), "jpeg");
        write(&dest.join("A.xmp"), "jpeg packet");
        write(&dest.join("B.XMP"), "occupied");
        for file in ["A.NEF", "A.xmp", "B.NEF", "B.xmp"] {
            write(&dir.join(file), file);
        }
        let copy = |names: &[&str]| {
            copy_files_blocking(
                names
                    .iter()
                    .map(|name| dir.join(name).to_string_lossy().into_owned())
                    .collect(),
                dest.to_string_lossy().into_owned(),
                Some(&dir.join("records")),
            )
        };
        assert!(
            copy(&["A.NEF", "B.NEF"])
                .unwrap_err()
                .message
                .contains("already exists")
        );
        assert!(!dest.join("A.NEF").exists());
        assert_eq!(read(&dest.join("A.xmp")), "jpeg packet");
        assert!(copy(&["missing/A.NEF"]).is_err());
        assert_eq!(read(&dest.join("A.xmp")), "jpeg packet");
        assert!(!dest.join("A.JPG.xmp").exists());
        copy(&["A.NEF"]).unwrap();
        assert_eq!(read(&dest.join("A.JPG.xmp")), "jpeg packet");
        assert_eq!(read(&dest.join("A.xmp")), "A.xmp");
    }
}
