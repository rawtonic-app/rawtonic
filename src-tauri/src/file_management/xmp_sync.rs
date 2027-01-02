//! Ratings, labels and keywords exchanged with XMP sidecars.
//! Part of `file_management`, split by concern (ADR 0009).
use crate::image_processing::ImageMetadata;
use rawtonic_metadata::labels;
use std::collections::HashSet;
use std::path::Path;
use std::path::PathBuf;

pub fn extract_xmp_rating(content: &str) -> Option<u8> {
    if let Some(idx) = content.find("xmp:Rating=\"") {
        let start = idx + 12;
        let end = content[start..].find('"').map(|i| start + i)?;
        return content[start..end].parse().ok();
    }
    if let Some(idx) = content.find("<xmp:Rating>") {
        let start = idx + 12;
        let end = content[start..].find('<').map(|i| start + i)?;
        return content[start..end].parse().ok();
    }
    None
}

pub fn extract_xmp_label(content: &str) -> Option<String> {
    if let Some(idx) = content.find("xmp:Label=\"") {
        let start = idx + 11;
        let end = content[start..].find('"').map(|i| start + i)?;
        return Some(content[start..end].to_string());
    }
    if let Some(idx) = content.find("<xmp:Label>") {
        let start = idx + 11;
        let end = content[start..].find('<').map(|i| start + i)?;
        return Some(content[start..end].to_string());
    }
    None
}

pub fn extract_xmp_tags(content: &str) -> Vec<String> {
    let mut tags = Vec::new();
    if let Some(start_idx) = content.find("<dc:subject>")
        && let Some(end_idx) = content[start_idx..].find("</dc:subject>")
    {
        let subject_block = &content[start_idx..start_idx + end_idx];
        let mut current_idx = 0;
        while let Some(li_start) = subject_block[current_idx..].find("<rdf:li>") {
            let val_start = current_idx + li_start + 8;
            if let Some(li_end) = subject_block[val_start..].find("</rdf:li>") {
                tags.push(subject_block[val_start..val_start + li_end].to_string());
                current_idx = val_start + li_end + 9;
            } else {
                break;
            }
        }
    }
    tags
}

/// The XMP sidecar `image_path` has, never its RAW partner's
/// (`rawtonic_metadata::sidecars`).
pub fn resolve_xmp_path(image_path: &Path) -> Option<PathBuf> {
    rawtonic_metadata::existing_sidecar(image_path)
}

pub(super) fn load_sidecar_with_xmp(source: &Path, sidecar: &Path, enabled: bool) -> ImageMetadata {
    crate::exif_processing::load_sidecar_updating(sidecar, |metadata| {
        enabled && sync_metadata_from_xmp(source, metadata)
    })
}

fn sync_metadata_from_xmp(source_path: &Path, metadata: &mut ImageMetadata) -> bool {
    if crate::session_bridge::is_managed_source(source_path) {
        return false;
    }
    let actual_xmp = resolve_xmp_path(source_path);

    let mut changed = false;

    if let Some(xmp_file) = actual_xmp
        && let Ok(content) = rawtonic_metadata::read_xmp_text(&xmp_file)
        && rawtonic_metadata::check_xmp_input(&content).is_ok()
    {
        if metadata.rating == 0
            && let Some(rating) = extract_xmp_rating(&content)
            && rating != 0
        {
            metadata.rating = rating;
            if let Some(obj) = metadata.adjustments.as_object_mut() {
                obj.insert("rating".to_string(), serde_json::json!(rating));
            } else {
                metadata.adjustments = serde_json::json!({"rating": rating});
            }
            changed = true;
        }

        let xmp_label = extract_xmp_label(&content);
        let xmp_tags = extract_xmp_tags(&content);

        let mut current_tags = metadata.tags.clone().unwrap_or_default();
        let original_len = current_tags.len();
        let had_no_tags = metadata.tags.is_none();

        let mut seen: HashSet<String> = current_tags.iter().cloned().collect();
        current_tags.extend(xmp_tags.into_iter().filter(|tag| seen.insert(tag.clone())));

        if let Some(label) = xmp_label {
            let label_tag = labels::editor_tag(&label);
            if !current_tags.contains(&label_tag) {
                current_tags.retain(|t| !labels::is_editor_tag(t));
                current_tags.push(label_tag);
            }
        }

        if current_tags.len() != original_len || (had_no_tags && !current_tags.is_empty()) {
            metadata.tags = Some(current_tags);
            changed = true;
        }
    }
    changed
}

pub fn sync_metadata_to_xmp(source_path: &Path, metadata: &ImageMetadata, create_if_missing: bool) {
    // Managed libraries already commit and synchronize through the DB adapter.
    // A second writer would invalidate its conflict hash and overwrite its recipe.
    if crate::session_bridge::is_managed_source(source_path) {
        return;
    }
    let Some(path) = rawtonic_metadata::sidecar_path(source_path) else {
        return;
    };
    if !path.exists() && !create_if_missing {
        return;
    }
    let result = (|| -> anyhow::Result<()> {
        let existing = if path.exists() {
            Some(rawtonic_metadata::read_xmp_text(&path)?)
        } else {
            None
        };
        // An empty file (a crash can leave one) holds nothing.
        let (mut meta, recipe) = existing
            .as_deref()
            .filter(|packet| !packet.is_empty())
            .map(rawtonic_metadata::read_xmp)
            .transpose()?
            .unwrap_or_default();
        meta.rating = metadata.rating;
        meta.label.clear();
        meta.keywords.clear();
        for tag in metadata.tags.as_deref().unwrap_or_default() {
            if let Some(label) = labels::from_editor_tag(tag) {
                meta.label = label;
            } else {
                // XMP keywords without the editor's marker for typed keywords.
                let keyword = tag
                    .strip_prefix(crate::tagging::USER_TAG_PREFIX)
                    .unwrap_or(tag);
                if !meta.keywords.iter().any(|k| k == keyword) {
                    meta.keywords.push(keyword.to_string());
                }
            }
        }
        let expected = existing
            .as_ref()
            .map(|s| rawtonic_fs::sha256_hex(s.as_bytes()));
        rawtonic_metadata::write_xmp(&path, &meta, recipe.as_ref(), expected.as_deref())?;
        Ok(())
    })();
    if let Err(error) = result {
        log::error!("XMP sync failed for {}: {error}", path.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An empty XMP file beside a photo outside a library (a crash can leave
    /// one) gets the rating instead of failing at every write.
    #[test]
    fn an_empty_xmp_file_gets_the_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let photo = dir.path().join("A.ARW");
        std::fs::write(&photo, "raw").unwrap();
        let xmp = dir.path().join("A.xmp");
        std::fs::write(&xmp, "").unwrap();
        let metadata = ImageMetadata {
            rating: 3,
            ..ImageMetadata::default()
        };
        sync_metadata_to_xmp(&photo, &metadata, false);
        let packet = std::fs::read_to_string(&xmp).unwrap();
        assert_eq!(rawtonic_metadata::read_xmp(&packet).unwrap().0.rating, 3);
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_raw_partner_prevents_jpeg_xmp_sync_from_overwriting_raw_xmp() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("archive");
        let folder = dir.path().join("shoot");
        std::fs::create_dir_all(&archive).unwrap();
        std::fs::create_dir_all(&folder).unwrap();

        let real_raw = archive.join("A.NEF");
        std::fs::write(&real_raw, "raw bytes").unwrap();
        std::os::unix::fs::symlink(&real_raw, folder.join("A.NEF")).unwrap();

        let raw_xmp = folder.join("A.xmp");
        let raw_meta = rawtonic_metadata::Metadata {
            rating: 5,
            keywords: vec!["hero".into()],
            ..Default::default()
        };
        rawtonic_metadata::write_xmp(&raw_xmp, &raw_meta, None, None).unwrap();

        let jpeg = folder.join("A.JPG");
        std::fs::write(&jpeg, "jpeg bytes").unwrap();

        let jpeg_edit = ImageMetadata {
            rating: 1,
            ..ImageMetadata::default()
        };
        sync_metadata_to_xmp(&jpeg, &jpeg_edit, true);

        let raw_packet = std::fs::read_to_string(&raw_xmp).unwrap();
        let (raw_after, _) = rawtonic_metadata::read_xmp(&raw_packet).unwrap();
        assert_eq!(
            raw_after.rating, 5,
            "sync_metadata_to_xmp on A.JPG overwrote symlinked A.NEF's A.xmp (rating became {}, keywords={:?})",
            raw_after.rating, raw_after.keywords
        );
        let jpeg_xmp = folder.join("A.JPG.xmp");
        assert!(
            jpeg_xmp.is_file(),
            "A.JPG beside symlinked A.NEF should write A.JPG.xmp, not A.xmp"
        );
    }
}
