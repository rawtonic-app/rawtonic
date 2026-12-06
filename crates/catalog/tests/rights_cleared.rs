//! G42: a creator or copyright the user clears in the library stays cleared.
//! The catalog records the clear with the metadata (`RightsCleared`); a
//! library from before the record, or a field never filled, records nothing.

use rawtonic_catalog::{Library, Mode};
use rawtonic_metadata::Metadata;
use std::fs;

fn session() -> (tempfile::TempDir, Library, String) {
    let tmp = tempfile::tempdir().unwrap();
    let lib = Library::create(tmp.path(), "Rights", Mode::Session).unwrap();
    let photo = tmp.path().join("Capture/a.arw");
    fs::write(&photo, b"synthetic original").unwrap();
    let id = lib.add_asset(&photo).unwrap().id;
    (tmp, lib, id)
}

fn write(lib: &Library, id: &str, change: impl FnOnce(&mut Metadata)) {
    let mut meta = lib.metadata(id).unwrap();
    change(&mut meta);
    lib.set_metadata(id, &meta).unwrap();
}

#[test]
fn clearing_a_filled_field_is_recorded_and_refilling_forgets_it() {
    let (tmp, lib, id) = session();
    // Import copies the camera's values once: a write with text records nothing.
    write(&lib, &id, |m| {
        m.creator = "Camera Artist".into();
        m.copyright = "Camera Copyright".into();
    });
    assert!(lib.metadata(&id).unwrap().rights_cleared.is_none());

    write(&lib, &id, |m| m.copyright.clear());
    let meta = lib.metadata(&id).unwrap();
    assert!(meta.rights_cleared.copyright, "copyright cleared");
    assert!(!meta.rights_cleared.creator, "creator still has text");

    // The record survives a reopen and unrelated writes (rating, title).
    drop(lib);
    let lib = Library::open(tmp.path()).unwrap();
    write(&lib, &id, |m| {
        m.rating = 3;
        m.title = "Pier".into();
    });
    assert!(lib.metadata(&id).unwrap().rights_cleared.copyright);

    // Typing text again forgets it; clearing the other field is its own record.
    write(&lib, &id, |m| m.copyright = "Mine".into());
    assert!(lib.metadata(&id).unwrap().rights_cleared.is_none());
    write(&lib, &id, |m| m.creator.clear());
    let meta = lib.metadata(&id).unwrap();
    assert!(meta.rights_cleared.creator && !meta.rights_cleared.copyright);
}

#[test]
fn a_field_that_was_never_filled_records_no_clear() {
    let (_tmp, lib, id) = session();
    // A write that leaves creator and copyright empty (a library from before
    // the record, a camera without them): the camera's value still applies.
    write(&lib, &id, |m| m.title = "Pier".into());
    assert!(lib.metadata(&id).unwrap().rights_cleared.is_none());
    write(&lib, &id, |m| m.rating = 2);
    assert!(lib.metadata(&id).unwrap().rights_cleared.is_none());
}

#[test]
fn a_row_stored_before_the_record_reads_as_not_cleared_and_keeps_its_bytes() {
    let (_tmp, lib, id) = session();
    write(&lib, &id, |m| m.creator = "Ada".into());
    // The stored JSON of metadata without a clear has no new key.
    let json = serde_json::to_string(&lib.metadata(&id).unwrap()).unwrap();
    assert!(!json.contains("rights"), "{json}");
    let old: Metadata = serde_json::from_str(r#"{"creator":"Ada","copyright":""}"#).unwrap();
    assert!(old.rights_cleared.is_none());
    // Two metadata with the same text are equal whatever was cleared.
    let mut cleared = old.clone();
    cleared.rights_cleared.copyright = true;
    assert_eq!(old, cleared);
}

#[test]
fn use_xmp_taking_a_sidecar_without_creator_clears_it() {
    let (_tmp, lib, id) = session();
    write(&lib, &id, |m| {
        m.creator = "Ada".into();
        m.copyright = "© Ada".into();
    });
    lib.sync_xmp(&id).unwrap();
    let photo = lib.asset(&id).unwrap().path;
    let xmp = photo.with_extension("xmp");
    // Another editor rewrites the sidecar with a copyright but no creator.
    let packet = r#"<?xml version="1.0" encoding="UTF-8"?><x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:rights><rdf:Alt><rdf:li xml:lang="x-default">© Ada</rdf:li></rdf:Alt></dc:rights></rdf:Description></rdf:RDF></x:xmpmeta>"#;
    fs::write(&xmp, packet).unwrap();
    assert!(
        lib.sync_xmp(&id).is_err(),
        "changed elsewhere is a conflict"
    );
    lib.use_xmp(&id).unwrap();
    let meta = lib.metadata(&id).unwrap();
    assert_eq!(
        (meta.creator.as_str(), meta.copyright.as_str()),
        ("", "© Ada")
    );
    assert!(meta.rights_cleared.creator && !meta.rights_cleared.copyright);
}
