//! G42: the naming tokens `{creator}` and `{copyright}` of a photo in a
//! library follow the library: a field the user cleared stays empty, the
//! file's value (here its XMP sidecar's) does not come back.

use rawtonic_ingest::naming_capture;
use rawtonic_metadata::Metadata;

#[test]
fn a_cleared_creator_or_copyright_stays_empty_in_names() {
    let dir = tempfile::tempdir().unwrap();
    let photo = dir.path().join("a.arw");
    std::fs::write(&photo, b"synthetic original").unwrap();
    let file_rights = Metadata {
        creator: "Camera Artist".into(),
        copyright: "Camera Copyright".into(),
        ..Default::default()
    };
    std::fs::write(
        dir.path().join("a.xmp"),
        rawtonic_metadata::merge_xmp(None, &file_rights, None).unwrap(),
    )
    .unwrap();
    let rights = |library: Option<&Metadata>| {
        let capture = naming_capture(&photo, library);
        (capture.creator, capture.copyright)
    };
    let camera = (
        Some("Camera Artist".to_string()),
        Some("Camera Copyright".to_string()),
    );
    // No library, and a library that never filled the fields: the file's.
    assert_eq!(rights(None), camera);
    assert_eq!(rights(Some(&Metadata::default())), camera);
    // Cleared: empty, field by field.
    let mut cleared = Metadata::default();
    cleared.rights_cleared.creator = true;
    cleared.rights_cleared.copyright = true;
    assert_eq!(rights(Some(&cleared)), (None, None));
    cleared.rights_cleared.copyright = false;
    assert_eq!(
        rights(Some(&cleared)),
        (None, Some("Camera Copyright".to_string()))
    );
    // Text in the library wins.
    cleared.creator = "Ada".into();
    assert_eq!(
        rights(Some(&cleared)).0.as_deref(),
        Some("Ada"),
        "text beats a clear record"
    );
}
