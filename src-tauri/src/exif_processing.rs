//! Desktop glue for `rawtonic_export::exif_processing` (ADR 0009): editor
//! sidecars and the session catalog are read here (`session_bridge`), the
//! EXIF extraction and export metadata live in the crate.
pub use rawtonic_export::exif_processing::*;

use std::collections::HashMap;
use std::path::Path;
use std::{fs, io};

use crate::image_processing::ImageMetadata;
use jiff::Timestamp;
use rawtonic_export::sidecars::{forget_kept_sidecar, read_sidecar_file, read_sidecar_snapshot};

thread_local! {
    /// The sidecar a batch edit on this thread changes, as read for it
    /// (`reading_as`).
    static READ_AS: std::cell::RefCell<Option<(std::path::PathBuf, ImageMetadata)>> =
        const { std::cell::RefCell::new(None) };
}

/// Runs `edit` with `sidecar_path` read as `metadata` on this thread: what
/// was read for the edit (`file_management::edits::edit_sidecars`), so no
/// later read of it that fails is taken for "no edits". A camera TIFF's edit
/// is moved from its thumbnail to the full frame in it, written once with
/// the edit and not at all when the edit is refused.
pub(crate) fn reading_as<T>(
    sidecar_path: &Path,
    metadata: ImageMetadata,
    edit: impl FnOnce() -> T,
) -> T {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            READ_AS.with(|c| *c.borrow_mut() = None);
        }
    }
    READ_AS.with(|c| *c.borrow_mut() = Some((sidecar_path.to_path_buf(), metadata)));
    let _reset = Reset;
    edit()
}

/// The editor state of `sidecar_path` for reading: "no edits" when there is
/// none, and also when it cannot be read. What is written back starts from
/// `load_sidecar_to_change`.
pub fn load_sidecar(sidecar_path: &Path) -> ImageMetadata {
    load_sidecar_updating(sidecar_path, |_| false)
}

/// `load_sidecar` for a change that is written back: a sidecar that is there
/// but cannot be read (damaged, no permission, a drive that failed for a
/// moment) is an error, never "no edits", which would then replace it.
pub(crate) fn load_sidecar_to_change(
    sidecar_path: &Path,
) -> Result<(ImageMetadata, crate::session_bridge::SidecarBase), String> {
    use crate::session_bridge::SidecarBase;
    if let Some(value) = crate::session_bridge::read_editor_sidecar(sidecar_path)
        && value.is_object()
    {
        return Ok((
            rawtonic_export::sidecars::deserialize_editor_state(&value),
            SidecarBase::Library,
        ));
    }
    // Keep exactly the bytes that were parsed. A legacy EXIF repair can
    // ride along with this write, never a separate write ahead of it.
    let library = crate::photo_library::library_of(sidecar_path);
    let (metadata, _, text) = rawtonic_fs::source_reads::complete(|| {
        read_sidecar_snapshot(sidecar_path, library.as_deref())
    })
    .map_err(|error| unreadable_at(sidecar_path, error))?;
    let expected = text.map_err(|kind| unreadable_at(sidecar_path, io::Error::from(kind)))?;
    Ok((metadata, SidecarBase::File(expected)))
}

pub(crate) fn unreadable_at(path: &Path, error: impl std::fmt::Display) -> String {
    let mut message = unreadable_edits(error);
    if let Ok((_, digest)) = damaged_file(path) {
        message.push_str(&format!(" (damaged edit file {digest})"));
    }
    message
}

/// A temporary read failure, a symlink or a file already repaired must
/// never qualify for setting aside as a damaged edit.
pub(crate) fn damaged_file(path: &Path) -> io::Result<(rawtonic_fs::FileStamp, String)> {
    let stamp = rawtonic_fs::FileStamp::of_file(path)?;
    let bytes = fs::read(path)?;
    if serde_json::from_slice::<serde_json::Value>(&bytes).is_ok()
        || rawtonic_fs::FileStamp::of_file(path)? != stamp
    {
        return Err(io::Error::other("The edit file changed. Reload the photo."));
    }
    Ok((stamp, rawtonic_fs::sha256_hex(bytes)))
}

/// What the user is told about saved edits that cannot be read; `error`
/// names the file. The webview knows it by its first words
/// (`UNREADABLE_EDITS_MARKER`, src/utils/unreadableEdits.ts).
pub(crate) fn unreadable_edits(error: impl std::fmt::Display) -> String {
    format!(
        "The saved edits cannot be read, so nothing was written over them ({error}). \
         Reload the photo to read them again."
    )
}

/// Loads editor metadata and optionally incorporates loose-file XMP.
pub(crate) fn load_sidecar_updating(
    sidecar_path: &Path,
    update: impl FnOnce(&mut ImageMetadata) -> bool,
) -> ImageMetadata {
    if let Some(metadata) = READ_AS.with(|c| {
        c.borrow()
            .as_ref()
            .filter(|(path, _)| path == sidecar_path)
            .map(|(_, metadata)| metadata.clone())
    }) {
        return metadata;
    }
    if let Some(value) = crate::session_bridge::read_editor_sidecar(sidecar_path)
        && value.is_object()
    {
        return rawtonic_export::sidecars::deserialize_editor_state(&value);
    }
    load_sidecar_file_updating(sidecar_path, update)
}

/// Physical fallback after the caller has already resolved database authority.
pub(crate) fn load_sidecar_file(sidecar_path: &Path) -> ImageMetadata {
    load_sidecar_file_updating(sidecar_path, |_| false)
}

fn load_sidecar_file_updating(
    sidecar_path: &Path,
    update: impl FnOnce(&mut ImageMetadata) -> bool,
) -> ImageMetadata {
    let library = crate::photo_library::library_of(sidecar_path);
    let (mut meta, healed, snapshot) = read_sidecar_snapshot(sidecar_path, library.as_deref());
    let synchronized = update(&mut meta);
    if (healed || synchronized)
        && let Ok(text) = &snapshot
    {
        let expected = text.as_deref().map(str::as_bytes);
        // Healing affects only the legacy EXIF cache in this file. Keep
        // unknown fields and library resource references in their disk form.
        let serialize = || {
            // A damaged file was read as "no edits": never written over.
            let current = expected
                .map(serde_json::from_slice::<serde_json::Value>)
                .transpose()?;
            if synchronized {
                return serde_json::to_vec_pretty(&meta);
            }
            let mut value = current.unwrap_or_default();
            value["exif"] = serde_json::to_value(&meta.exif)?;
            serde_json::to_vec_pretty(&value)
        };
        if let Ok(json) = serialize() {
            let written = {
                let _turn = crate::session_bridge::write_turn();
                if rawtonic_metadata::photo_ref::source_path_of_sidecar(sidecar_path).is_some_and(
                    |source| crate::session_bridge::file_replaced_since_open(&source).is_some(),
                ) {
                    return meta;
                }
                rawtonic_fs::write_if_unchanged(sidecar_path, expected, &json)
            };
            forget_kept_sidecar(sidecar_path);
            if matches!(written, Ok(false)) {
                // The edit we read has been superseded. Return the current
                // state and give any remaining repair another turn next load.
                return crate::session_bridge::read_editor_sidecar(sidecar_path)
                    .filter(serde_json::Value::is_object)
                    .map(|value| rawtonic_export::sidecars::deserialize_editor_state(&value))
                    .unwrap_or_else(|| read_sidecar_file(sidecar_path, library.as_deref()).0);
            }
        }
    }
    meta
}

/// The editor state of `sidecar_path` with the EXIF its photo shows in
/// `exif` (`shown_exif`), for reading; an edit writes what
/// `load_sidecar_for_edit` gives it.
pub fn load_sidecar_with_exif(sidecar_path: &Path, source_path: &Path) -> ImageMetadata {
    let mut meta = load_sidecar(sidecar_path);
    meta.exif = shown_exif(source_path, &meta);
    meta.exif_overrides = None;
    meta
}

/// The editor state of `sidecar_path` as an edit writes it back (only its
/// own EXIF overrides once written, `keep_own_exif`) and the EXIF its photo
/// shows (`shown_exif`), which lens detection reads. An error when it cannot
/// be read (`load_sidecar_to_change`).
pub fn load_sidecar_for_edit(
    sidecar_path: &Path,
    source_path: &Path,
) -> Result<(ImageMetadata, Option<HashMap<String, String>>), String> {
    // A batch reads the in-memory state supplied by reading_as. Its
    // outer edit already holds the matching SidecarBase.
    let meta = rawtonic_fs::source_reads::complete(|| load_sidecar(sidecar_path))
        .map_err(|error| unreadable_at(sidecar_path, error))?;
    let shown = shown_exif(source_path, &meta);
    Ok((meta, shown))
}

/// The EXIF `source_path` shows with the editor state `meta`
/// (`stated_exif`), with the maker note's lens; without EXIF in the state
/// the photo's (`read_rrexif_sidecar`: a virtual copy's master's edits, the
/// EXIF cache) or the original's, read now. None when nothing can be read
/// (a cloud-only file is never opened for it).
pub fn shown_exif(source_path: &Path, meta: &ImageMetadata) -> Option<HashMap<String, String>> {
    if let Some(shown) = stated_exif(source_path, meta) {
        return Some(with_maker_note_lens(source_path, shown));
    }
    if let Some(cached_exif) = read_rrexif_sidecar(source_path) {
        return Some(with_maker_note_lens(source_path, cached_exif));
    }
    if crate::file_management::is_cloud_placeholder(source_path) {
        // An original that is only in the cloud is never opened for its
        // EXIF (macOS would download it): None, as for a missing file.
        return None;
    }
    let source_path_str = source_path.to_string_lossy();
    let extracted_exif = if let Ok(mmap) = crate::file_management::read_file_mapped(source_path) {
        read_exif_data_mapped(&source_path_str, mmap)
    } else if let Ok(bytes) = std::fs::read(source_path) {
        read_exif_data(&source_path_str, &bytes)
    } else {
        HashMap::new()
    };
    (!extracted_exif.is_empty()).then_some(extracted_exif)
}

/// What an editor state with EXIF in it shows: its older copy of the read
/// map, else the original's EXIF (`original_exif`; for an original that
/// cannot be read, what its previews kept), with its own overrides on it
/// (`with_exif_overrides`). None for a state without EXIF.
fn stated_exif(source_path: &Path, meta: &ImageMetadata) -> Option<HashMap<String, String>> {
    if meta.exif.is_none() && meta.exif_overrides.is_none() {
        return None;
    }
    let base = meta
        .exif
        .clone()
        .or_else(|| original_exif(source_path))
        .or_else(|| crate::preview_proxy::cached_camera(source_path).1)
        .unwrap_or_default();
    Some(match &meta.exif_overrides {
        Some(overrides) => with_exif_overrides(overrides, &base),
        None => base,
    })
}

/// The EXIF read from `source_path` itself: the app's EXIF cache, else the
/// file's metadata (cached then). Never an editor state's map; None for a
/// cloud-only or unreadable original.
pub(crate) fn original_exif(source_path: &Path) -> Option<HashMap<String, String>> {
    if let Some(cached) = get_exif_from_rrcache(source_path) {
        return Some(cached);
    }
    if crate::file_management::is_cloud_placeholder(source_path) {
        return None;
    }
    let mmap = crate::file_management::read_file_mapped(source_path).ok()?;
    let map = rawtonic_export::exif_processing::read_exif_data_from_shared(
        &source_path.to_string_lossy(),
        std::sync::Arc::new(mmap),
    );
    if !map.is_empty() {
        save_exif_to_rrcache(source_path, map.clone());
    }
    Some(map)
}

/// `metadata` (an editor state about to be written for `source_path`)
/// with only the user's own EXIF: an older copy of the read map
/// (`exif`) becomes the overrides it holds (`overrides_of_copy`, joined
/// with any it has already) and goes (SCW1). A copy is kept as it is
/// while the original cannot be read to tell them apart.
pub(crate) fn keep_own_exif(metadata: &mut ImageMetadata, source_path: &Path) {
    let Some(copy) = metadata.exif.take() else {
        return;
    };
    let Some(own) = original_exif(source_path) else {
        metadata.exif = Some(copy);
        return;
    };
    let mut overrides = overrides_of_copy(&copy, &own);
    overrides.extend(metadata.exif_overrides.take().unwrap_or_default());
    metadata.exif_overrides = (!overrides.is_empty()).then_some(overrides);
}

pub fn read_rrexif_sidecar(image_path: &Path) -> Option<HashMap<String, String>> {
    read_listing_exif(image_path, None)
}

/// A batch already looked up the primary recipe in SQLite. Some(None)
/// means it found no state for this photo, so the physical file decides.
pub(crate) fn read_listing_exif(
    image_path: &Path,
    catalog: Option<&Option<ImageMetadata>>,
) -> Option<HashMap<String, String>> {
    let primary = get_primary_sidecar_path(image_path);
    if primary.exists() {
        let loaded;
        let metadata = match catalog {
            Some(Some(meta)) => meta,
            known => {
                loaded = if known.is_some() {
                    load_sidecar_file(&primary)
                } else {
                    load_sidecar(&primary)
                };
                &loaded
            }
        };
        if let Some(shown) = stated_exif(image_path, metadata) {
            return Some(shown);
        }
    }

    if let Some(exif) = get_exif_from_rrcache(image_path) {
        return Some(exif);
    }

    let legacy = get_rrexif_path(image_path);
    if legacy.exists()
        && let Ok(content) = fs::read_to_string(&legacy)
        && let Ok(map) = serde_json::from_str::<HashMap<String, String>>(&content)
    {
        save_exif_to_rrcache(image_path, map.clone());
        let _ = fs::remove_file(&legacy);
        return Some(map);
    }

    None
}

pub fn try_get_exif_creation_date(path: &Path) -> Option<Timestamp> {
    try_capture_date_with(path, &|| read_rrexif_sidecar(path))
}

pub fn get_creation_date_from_path(path: &Path) -> Timestamp {
    capture_date_with(path, &|| read_rrexif_sidecar(path))
}

pub fn read_exif_data(path: &str, file_bytes: &[u8]) -> HashMap<String, String> {
    cached_exif_data(path, || read_exif_data_from_bytes(path, file_bytes))
}

/// `read_exif_data` of a mapped file, read in place
/// (`read_exif_data_from_shared`): a cold RAW is read only where its
/// metadata lies, not in full.
pub fn read_exif_data_mapped(path: &str, file: memmap2::Mmap) -> HashMap<String, String> {
    cached_exif_data(path, || {
        rawtonic_export::exif_processing::read_exif_data_from_shared(
            path,
            std::sync::Arc::new(file),
        )
    })
}

/// An EXIF map cached (sidecar, EXIF cache) before the maker note's lens
/// was read with it, of a RAW whose EXIF lens name does not identify the
/// lens: the maker note's lens added now, so lens detection sees it
/// (`needs_maker_note_lens`). Only the maker note is read; nothing is
/// written back, and a cloud-only original is not opened.
fn with_maker_note_lens(
    source_path: &Path,
    mut exif: HashMap<String, String>,
) -> HashMap<String, String> {
    if !rawtonic_export::exif_processing::needs_maker_note_lens(
        &source_path.to_string_lossy(),
        &exif,
    ) || crate::file_management::is_cloud_placeholder(source_path)
    {
        return exif;
    }
    if let Ok(mmap) = crate::file_management::read_file_mapped(source_path) {
        rawtonic_export::exif_processing::add_maker_note_lens_from_shared(
            &mut exif,
            std::sync::Arc::new(mmap),
        );
    }
    exif
}

fn cached_exif_data(
    path: &str,
    read: impl FnOnce() -> HashMap<String, String>,
) -> HashMap<String, String> {
    let source_path = Path::new(path);

    if let Some(cached_exif) = read_rrexif_sidecar(source_path) {
        return with_maker_note_lens(source_path, cached_exif);
    }

    let exif_map = read();
    if !exif_map.is_empty() {
        save_exif_to_rrcache(source_path, exif_map.clone());
    }

    exif_map
}

pub fn persist_exif_if_missing(source_path: &Path, source_path_str: &str, file_bytes: &[u8]) {
    if read_rrexif_sidecar(source_path).is_some() {
        return;
    }

    let exif_map = read_exif_data_from_bytes(source_path_str, file_bytes);
    if exif_map.is_empty() {
        return;
    }

    save_exif_to_rrcache(source_path, exif_map);
}

#[cfg(test)]
mod sidecar_write_tests {
    use super::*;

    fn legacy_sidecar(path: &Path) {
        let legacy = serde_json::json!({
            "version": 1, "rating": 2, "adjustments": {"exposure": 1},
            "exif": {"Comment": "x".repeat(850)}, "unknown": {"future": true}
        });
        rawtonic_fs::atomic_write(path, legacy.to_string()).unwrap();
    }

    #[test]
    fn sidecar_heal_keeps_a_save_committed_after_the_read() {
        let dir = tempfile::tempdir().unwrap();
        let sidecar = dir.path().join("photo.raf.rrdata");
        legacy_sidecar(&sidecar);
        let newer = br#"{"version":1,"rating":5,"adjustments":{"exposure":2}}"#;

        let loaded = load_sidecar_file_updating(&sidecar, |_| {
            crate::session_bridge::write_editor_sidecar(&sidecar, newer).unwrap();
            false
        });

        assert_eq!(fs::read(&sidecar).unwrap(), newer);
        assert_eq!(loaded.rating, 5);
    }

    #[test]
    fn sidecar_heal_shortens_exif_when_the_file_is_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let sidecar = dir.path().join("photo.raf.rrdata");
        legacy_sidecar(&sidecar);

        rawtonic_export::sidecars::with_sidecars_kept(|| {
            let read = || rawtonic_export::sidecars::read_sidecar_text(&sidecar).unwrap();
            let before = read();
            load_sidecar_file(&sidecar);
            let after = read();
            assert_ne!(before, after);
            assert_eq!(&*after, fs::read_to_string(&sidecar).unwrap());
        });

        let saved: serde_json::Value =
            serde_json::from_slice(&fs::read(&sidecar).unwrap()).unwrap();
        assert_eq!(saved["rating"], 2);
        assert_eq!(saved["adjustments"]["exposure"], 1);
        assert_eq!(saved["unknown"], serde_json::json!({"future": true}));
        assert!(saved["exif"]["Comment"].as_str().unwrap().len() <= 500);
    }

    /// WQA7: reading a rated photo's EXIF wrote the whole map (maker note,
    /// the RAW's own XMP packet) into its sidecar beside the original.
    #[test]
    fn reading_exif_leaves_the_photos_sidecar_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let photo = dir.path().join("photo.nef");
        fs::write(&photo, b"original").unwrap();
        let sidecar = get_primary_sidecar_path(&photo);
        let rated = br#"{"version":1,"rating":3,"adjustments":null,"tags":null}"#;
        rawtonic_fs::atomic_write(&sidecar, rated).unwrap();
        let exif = HashMap::from([("MakerNote".to_string(), "0x4e696b6f6e".repeat(400))]);

        let path = photo.to_string_lossy();
        assert_eq!(cached_exif_data(&path, || exif.clone()), exif);
        // Read again from the app's cache, not from the file.
        assert_eq!(cached_exif_data(&path, || unreachable!("read twice")), exif);

        assert_eq!(fs::read(&sidecar).unwrap(), rated);
        assert_eq!(fs::read(&photo).unwrap(), b"original");
    }
}
