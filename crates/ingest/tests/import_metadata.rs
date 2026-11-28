use rawtonic_catalog::{Library, Mode};
use rawtonic_ingest::{
    batch::{BatchOptions, import_batch},
    metadata::ImportMetadata,
};
use rawtonic_metadata::Metadata;
use std::{fs, sync::atomic::AtomicBool};

#[test]
fn import_dialog_keywords_reach_every_photo_in_copy_and_add() {
    let d = tempfile::tempdir().unwrap();
    let sources = ["A.JPG", "C.JPG"].map(|name| {
        let file = d.path().join(name);
        fs::write(&file, name.as_bytes()).unwrap();
        file
    });
    let metadata: ImportMetadata = serde_json::from_value(serde_json::json!({
        "id": "rights",
        "name": "My rights",
        "creator": "Photographer",
        "copyright": "© {year}",
        "description": "",
        "iptc": { "usageTerms": "Editorial" },
        "keywords": ["Editorial", "shoot", "Places|Harbour"],
        "includeCreatorContact": false,
        "overwrite": [],
    }))
    .unwrap();
    let session = Library::create(&d.path().join("Session"), "Session", Mode::Session).unwrap();
    let catalog = Library::create(&d.path().join("Catalog"), "Catalog", Mode::Catalog).unwrap();
    let cancel = AtomicBool::new(false);
    let copied = import_batch(
        &session,
        &sources,
        &preset_options(&metadata),
        &cancel,
        |_| {},
    )
    .unwrap();
    let added = rawtonic_ingest::batch::add_batch_with_metadata(
        &catalog,
        &sources,
        None,
        |_| rawtonic_ingest::batch::Medium::Disk,
        &cancel,
        Some(&metadata),
        |_| {},
    )
    .unwrap();
    for (library, results) in [(&session, copied), (&catalog, added)] {
        assert_eq!(results.len(), sources.len());
        for result in results {
            assert!(result.error.is_none() && !result.skipped, "{result:?}");
            let saved = library.metadata(result.asset_id.as_ref().unwrap()).unwrap();
            assert_eq!(saved.keywords, metadata.keywords);
        }
    }
    for source in sources {
        assert!(!source.with_extension("xmp").exists());
    }
}

#[test]
fn preset_is_written_after_publish_keeps_existing_values_and_never_changes_sources() {
    let d = tempfile::tempdir().unwrap();
    let source = d.path().join("source.NEF");
    fs::write(&source, b"original raw bytes").unwrap();
    let source_xmp = source.with_extension("xmp");
    let original = Metadata {
        creator: "Camera owner".into(),
        keywords: vec!["existing".into()],
        ..Metadata::default()
    };
    rawtonic_metadata::write_xmp(&source_xmp, &original, None, None).unwrap();
    let raw_hash = rawtonic_ingest::sha256(&source).unwrap();
    let xmp_hash = rawtonic_ingest::sha256(&source_xmp).unwrap();
    let lib = Library::create(&d.path().join("Library"), "Library", Mode::Session).unwrap();
    let mut preset = ImportMetadata {
        creator: "Preset creator".into(),
        copyright: "© {year} Photographer".into(),
        keywords: vec!["existing".into(), "new".into()],
        ..ImportMetadata::default()
    };
    preset.iptc.insert("usageTerms".into(), "Editorial".into());
    preset
        .iptc
        .insert("creatorEmail".into(), "private@example.org".into());
    let options = BatchOptions {
        template: "{orig}",
        sequence_start: 1,
        backup: None,
        folder: None,
        roots: &[],
        pair_raw: None,
        album: None,
        metadata: Some(&preset),
    };
    let job =
        rawtonic_ingest::queue::create_job(&lib, std::slice::from_ref(&source), &options).unwrap();
    assert!(!lib.directory.join("Capture/source.xmp").exists());
    assert_eq!(lib.summary().unwrap().assets, 0);
    let results = rawtonic_ingest::queue::run_job(&lib, &job, &AtomicBool::new(false), |done| {
        let r = done.result;
        assert!(r.error.is_none(), "{r:?}");
        let dest = r.destination.as_ref().unwrap();
        assert_eq!(rawtonic_ingest::sha256(dest).unwrap(), raw_hash);
        let meta = lib.metadata(r.asset_id.as_ref().unwrap()).unwrap();
        assert_eq!(meta.creator, "Camera owner");
        assert_eq!(meta.keywords, ["existing", "new"]);
        assert_eq!(meta.iptc.get("usageTerms").unwrap(), "Editorial");
        assert!(!meta.iptc.contains_key("creatorEmail"));
        assert!(!meta.copyright.contains("{year}"));
        let xmp = fs::read_to_string(dest.with_extension("xmp")).unwrap();
        assert_eq!(rawtonic_metadata::read_xmp(&xmp).unwrap().0, meta);
    })
    .unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(rawtonic_ingest::sha256(&source).unwrap(), raw_hash);
    assert_eq!(rawtonic_ingest::sha256(&source_xmp).unwrap(), xmp_hash);
}

#[test]
fn cancelled_import_does_not_apply_preset_or_publish() {
    let d = tempfile::tempdir().unwrap();
    let source = d.path().join("source.NEF");
    fs::write(&source, b"raw").unwrap();
    let lib = Library::create(&d.path().join("Library"), "Library", Mode::Session).unwrap();
    let preset = ImportMetadata {
        creator: "Creator".into(),
        ..ImportMetadata::default()
    };
    let options = BatchOptions {
        template: "{orig}",
        sequence_start: 1,
        backup: None,
        folder: None,
        roots: &[],
        pair_raw: None,
        album: None,
        metadata: Some(&preset),
    };
    assert!(
        import_batch(
            &lib,
            &[source],
            &options,
            &AtomicBool::new(true),
            |_| panic!("not published")
        )
        .unwrap()
        .is_empty()
    );
    assert_eq!(lib.summary().unwrap().assets, 0);
    assert_eq!(
        fs::read_dir(lib.directory.join("Capture")).unwrap().count(),
        0
    );
}

fn embedded_jpeg(path: &std::path::Path, metadata: &Metadata) {
    let mut packet = b"http://ns.adobe.com/xap/1.0/\0".to_vec();
    packet.extend(
        rawtonic_metadata::export_xmp(metadata, "Test")
            .unwrap()
            .as_bytes(),
    );
    let mut jpeg = vec![0xff, 0xd8, 0xff, 0xe1];
    jpeg.extend(u16::try_from(packet.len() + 2).unwrap().to_be_bytes());
    jpeg.extend(packet);
    jpeg.extend([0xff, 0xd9]);
    fs::write(path, jpeg).unwrap();
}

#[test]
fn embedded_rights_are_preserved_and_overwrite_is_explicit() {
    let d = tempfile::tempdir().unwrap();
    let source = d.path().join("embedded.jpg");
    let mut embedded = Metadata {
        creator: "Embedded creator".into(),
        copyright: "Embedded rights".into(),
        keywords: vec!["embedded".into()],
        ..Metadata::default()
    };
    embedded.set_iptc("usageTerms", "Embedded terms");
    embedded.set_iptc("creatorEmail", "existing@example.org");
    embedded_jpeg(&source, &embedded);
    let hash = rawtonic_ingest::sha256(&source).unwrap();
    let mut preset = ImportMetadata {
        creator: "Preset creator".into(),
        copyright: "Preset rights".into(),
        ..ImportMetadata::default()
    };
    preset
        .iptc
        .insert("usageTerms".into(), "Preset terms".into());
    for overwrite in [false, true] {
        if overwrite {
            preset
                .overwrite
                .extend(["creator".into(), "usageTerms".into()]);
        }
        let lib = Library::create(
            &d.path().join(format!("Library-{overwrite}")),
            "Library",
            Mode::Session,
        )
        .unwrap();
        let options = BatchOptions {
            template: "{orig}",
            sequence_start: 1,
            backup: None,
            folder: None,
            roots: &[],
            pair_raw: None,
            album: None,
            metadata: Some(&preset),
        };
        let results = import_batch(
            &lib,
            std::slice::from_ref(&source),
            &options,
            &AtomicBool::new(false),
            |_| {},
        )
        .unwrap();
        let meta = lib.metadata(results[0].asset_id.as_ref().unwrap()).unwrap();
        assert_eq!(
            meta.creator,
            if overwrite {
                "Preset creator"
            } else {
                "Embedded creator"
            }
        );
        assert_eq!(meta.copyright, "Embedded rights");
        assert_eq!(
            meta.iptc["usageTerms"],
            if overwrite {
                "Preset terms"
            } else {
                "Embedded terms"
            }
        );
        assert_eq!(meta.iptc["creatorEmail"], "existing@example.org");
        assert_eq!(meta.keywords, ["embedded"]);
    }
    assert_eq!(rawtonic_ingest::sha256(&source).unwrap(), hash);
}

#[test]
fn add_preset_sets_catalog_pending_without_writing_any_source_sidecar() {
    let d = tempfile::tempdir().unwrap();
    let source = d.path().join("source.jpg");
    fs::write(&source, b"photo").unwrap();
    let hash = rawtonic_ingest::sha256(&source).unwrap();
    let lib = Library::create(&d.path().join("Catalog"), "Catalog", Mode::Catalog).unwrap();
    let preset = ImportMetadata {
        creator: "Creator".into(),
        ..ImportMetadata::default()
    };
    let results = rawtonic_ingest::batch::add_batch_with_metadata(
        &lib,
        std::slice::from_ref(&source),
        None,
        |_| rawtonic_ingest::batch::Medium::Disk,
        &AtomicBool::new(false),
        Some(&preset),
        |done| {
            assert_eq!(
                lib.metadata(done.result.asset_id.as_ref().unwrap())
                    .unwrap()
                    .creator,
                "Creator"
            );
            assert!(!source.with_extension("xmp").exists());
        },
    )
    .unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(lib.summary().unwrap().xmp_pending, 1);
    assert_eq!(rawtonic_ingest::sha256(&source).unwrap(), hash);
}

#[test]
fn add_keeps_sidecar_digest_for_the_normal_later_sync() {
    let d = tempfile::tempdir().unwrap();
    let source = d.path().join("source.jpg");
    fs::write(&source, b"photo").unwrap();
    let xmp = source.with_extension("xmp");
    let original = Metadata {
        creator: "Original creator".into(),
        ..Metadata::default()
    };
    rawtonic_metadata::write_xmp(&xmp, &original, None, None).unwrap();
    let hash = rawtonic_ingest::sha256(&xmp).unwrap();
    let lib = Library::create(&d.path().join("Catalog"), "Catalog", Mode::Catalog).unwrap();
    let preset = ImportMetadata {
        copyright: "Rights".into(),
        ..ImportMetadata::default()
    };
    let results = rawtonic_ingest::batch::add_batch_with_metadata(
        &lib,
        std::slice::from_ref(&source),
        None,
        |_| rawtonic_ingest::batch::Medium::Disk,
        &AtomicBool::new(false),
        Some(&preset),
        |_| {},
    )
    .unwrap();
    let id = results[0].asset_id.as_ref().unwrap();
    assert_eq!(lib.summary().unwrap().xmp_pending, 1);
    assert_eq!(rawtonic_ingest::sha256(&xmp).unwrap(), hash);
    lib.sync_xmp(id).unwrap();
    let read = rawtonic_metadata::read_xmp(&fs::read_to_string(xmp).unwrap())
        .unwrap()
        .0;
    assert_eq!(read.creator, "Original creator");
    assert_eq!(read.copyright, "Rights");
    assert_eq!(lib.summary().unwrap().xmp_pending, 0);
}

#[test]
fn independent_same_stem_photos_each_write_their_own_xmp() {
    for (jpeg_first, two_cards) in [(false, false), (true, false), (true, true)] {
        same_stem_import(jpeg_first, two_cards);
    }
}

#[test]
fn a_template_giving_unrelated_photos_the_same_stem_keeps_both_sidecars() {
    let d = tempfile::tempdir().unwrap();
    let jpeg = d.path().join("first.JPG");
    let raw = d.path().join("second.NEF");
    fs::write(&jpeg, b"jpeg").unwrap();
    fs::write(&raw, b"raw").unwrap();
    let lib = Library::create(&d.path().join("Library"), "Library", Mode::Session).unwrap();
    let mut preset = ImportMetadata::default();
    preset.ratings.insert(jpeg.clone(), 2);
    preset.ratings.insert(raw.clone(), 5);
    let options = BatchOptions {
        template: "Shoot",
        ..preset_options(&preset)
    };
    let results = import_batch(
        &lib,
        &[jpeg.clone(), raw.clone()],
        &options,
        &AtomicBool::new(false),
        |_| {},
    )
    .unwrap();
    assert_eq!(results.len(), 2);
    assert!(
        results
            .iter()
            .all(|r| r.error.is_none() && r.warning.is_none()),
        "{results:?}"
    );
    for (name, rating) in [("Shoot_1.xmp", 5), ("Shoot.xmp", 2)] {
        let packet = fs::read_to_string(lib.directory.join("Capture").join(name)).unwrap();
        assert_eq!(
            rawtonic_metadata::read_xmp(&packet).unwrap().0.rating,
            rating
        );
    }
    assert_eq!(lib.summary().unwrap().xmp_pending, 0);
    assert_eq!(fs::read(jpeg).unwrap(), b"jpeg");
    assert_eq!(fs::read(raw).unwrap(), b"raw");
}

/// The RAW is copied first whatever the order chosen, also from another
/// folder (a camera writing RAW to one card and JPEG to the other), so the
/// JPEG's XMP never takes the name the RAW's has.
fn same_stem_import(jpeg_first: bool, two_cards: bool) {
    let d = tempfile::tempdir().unwrap();
    let (raw_card, jpeg_card) = if two_cards {
        (d.path().join("card1"), d.path().join("card2"))
    } else {
        (d.path().to_path_buf(), d.path().to_path_buf())
    };
    fs::create_dir_all(&raw_card).unwrap();
    fs::create_dir_all(&jpeg_card).unwrap();
    let raw = raw_card.join("source.NEF");
    let jpeg = jpeg_card.join("source.JPG");
    fs::write(&raw, b"raw").unwrap();
    fs::write(&jpeg, b"jpeg").unwrap();
    let lib = Library::create(&d.path().join("Library"), "Library", Mode::Session).unwrap();
    let preset = ImportMetadata {
        creator: "Creator".into(),
        ..ImportMetadata::default()
    };
    let options = BatchOptions {
        template: "{orig}",
        sequence_start: 1,
        backup: None,
        folder: None,
        roots: &[],
        pair_raw: None,
        album: None,
        metadata: Some(&preset),
    };
    let sources = if jpeg_first { [jpeg, raw] } else { [raw, jpeg] };
    let results = import_batch(&lib, &sources, &options, &AtomicBool::new(false), |_| {}).unwrap();
    assert_eq!(results.len(), 2);
    assert!(results.iter().all(|r| r.error.is_none()));
    for result in &results {
        assert_eq!(
            lib.metadata(result.asset_id.as_ref().unwrap())
                .unwrap()
                .creator,
            "Creator"
        );
    }
    // The RAW's is `source.xmp`, the JPEG's `source.JPG.xmp`: neither
    // takes the other's.
    assert!(results.iter().all(|r| r.warning.is_none()), "{results:?}");
    let sidecars: Vec<_> = results
        .iter()
        .map(|r| r.sidecar.clone().unwrap().file_name().unwrap().to_owned())
        .collect();
    assert_eq!(sidecars, ["source.xmp", "source.JPG.xmp"]);
    assert!(
        results
            .iter()
            .all(|r| r.sidecar.as_ref().unwrap().is_file())
    );
    assert_eq!(lib.summary().unwrap().xmp_pending, 0);
}

#[test]
fn capture_year_comes_from_exif_not_the_import_year() {
    let d = tempfile::tempdir().unwrap();
    let source = d.path().join("dated.NEF");
    // Minimal little-endian TIFF with IFD0 DateTime (camera file date).
    let mut tiff = b"II\x2a\0\x08\0\0\0\x01\0\x32\x01\x02\0\x14\0\0\0\x1a\0\0\0\0\0\0\0".to_vec();
    tiff.extend(b"2003:05:06 07:08:09\0");
    fs::write(&source, tiff).unwrap();
    let lib = Library::create(&d.path().join("Library"), "Library", Mode::Session).unwrap();
    let preset = ImportMetadata {
        copyright: "© {year}".into(),
        ..ImportMetadata::default()
    };
    let options = BatchOptions {
        template: "{orig}",
        sequence_start: 1,
        backup: None,
        folder: None,
        roots: &[],
        pair_raw: None,
        album: None,
        metadata: Some(&preset),
    };
    let results = import_batch(&lib, &[source], &options, &AtomicBool::new(false), |_| {}).unwrap();
    assert_eq!(
        lib.metadata(results[0].asset_id.as_ref().unwrap())
            .unwrap()
            .copyright,
        "© 2003"
    );
}

#[test]
fn damaged_embedded_xmp_does_not_block_copy_or_add_or_the_next_photo() {
    let d = tempfile::tempdir().unwrap();
    for (index, packet) in [b"<broken".as_slice(), &[0xff, 0xfe, 0x80]]
        .into_iter()
        .enumerate()
    {
        let source = d.path().join(format!("broken-{index}.jpg"));
        let mut payload = b"http://ns.adobe.com/xap/1.0/\0".to_vec();
        payload.extend(packet);
        let mut jpeg = vec![0xff, 0xd8, 0xff, 0xe1];
        jpeg.extend(u16::try_from(payload.len() + 2).unwrap().to_be_bytes());
        jpeg.extend(payload);
        jpeg.extend([0xff, 0xd9]);
        fs::write(&source, jpeg).unwrap();
        let next = d.path().join(format!("next-{index}.NEF"));
        fs::write(&next, b"next raw").unwrap();
        let sources = [source, next];
        let preset = ImportMetadata {
            creator: "Creator".into(),
            ..ImportMetadata::default()
        };
        for mode in [Mode::Session, Mode::Catalog] {
            let lib = Library::create(&d.path().join(format!("{mode:?}-{index}")), "Library", mode)
                .unwrap();
            let results = if mode == Mode::Session {
                let options = BatchOptions {
                    template: "{orig}",
                    sequence_start: 1,
                    backup: None,
                    folder: None,
                    roots: &[],
                    pair_raw: None,
                    album: None,
                    metadata: Some(&preset),
                };
                import_batch(&lib, &sources, &options, &AtomicBool::new(false), |_| {})
            } else {
                rawtonic_ingest::batch::add_batch_with_metadata(
                    &lib,
                    &sources,
                    None,
                    |_| rawtonic_ingest::batch::Medium::Disk,
                    &AtomicBool::new(false),
                    Some(&preset),
                    |_| {},
                )
            }
            .unwrap();
            assert_eq!(results.len(), 2);
            assert!(results.iter().all(|r| r.error.is_none()), "{results:?}");
            for r in results {
                assert_eq!(
                    lib.metadata(r.asset_id.as_ref().unwrap()).unwrap().creator,
                    "Creator"
                );
            }
            assert!(lib.unfinished_ingest_jobs().unwrap().is_empty());
        }
    }
}

#[test]
fn add_with_a_preset_leaves_published_unfinished_ingest_copies_to_their_job() {
    use rawtonic_catalog::ingest_jobs::{ItemState, SourceFile};
    let d = tempfile::tempdir().unwrap();
    let source = d.path().join("card.NEF");
    fs::write(&source, b"original").unwrap();
    let preset = ImportMetadata {
        creator: "Creator".into(),
        ..ImportMetadata::default()
    };
    for metadata in [None, Some(&preset)] {
        let lib = Library::create(
            &d.path().join(format!("Catalog-{}", metadata.is_some())),
            "Catalog",
            Mode::Catalog,
        )
        .unwrap();
        let planned = lib.directory.join("Capture/planned.NEF");
        fs::create_dir_all(planned.parent().unwrap()).unwrap();
        fs::write(&planned, b"original").unwrap();
        let job = lib
            .create_ingest_job(&serde_json::json!({}), &[(SourceFile::read(&source), None)])
            .unwrap();
        lib.set_ingest_item(&job, 0, ItemState::Copying, Some(&planned), None, None)
            .unwrap();
        let _ = rawtonic_ingest::batch::add_batch_with_metadata(
            &lib,
            &[planned],
            None,
            |_| rawtonic_ingest::batch::Medium::Disk,
            &AtomicBool::new(false),
            metadata,
            |_| {},
        )
        .unwrap();
        assert_eq!(
            lib.summary().unwrap().assets,
            0,
            "the copying job owns this file, preset or not"
        );
    }
}

#[test]
fn creator_only_preset_keeps_embedded_descriptive_fields_and_keywords() {
    let d = tempfile::tempdir().unwrap();
    let source = d.path().join("embedded.jpg");
    let mut embedded = Metadata {
        description: "Embedded caption".into(),
        keywords: vec!["existing".into()],
        ..Metadata::default()
    };
    embedded.set_iptc("city", "Harbour city");
    embedded.set_iptc("usageTerms", "Existing terms");
    embedded_jpeg(&source, &embedded);
    let lib = Library::create(&d.path().join("Library"), "Library", Mode::Session).unwrap();
    let preset = ImportMetadata {
        creator: "Creator".into(),
        ..ImportMetadata::default()
    };
    let options = BatchOptions {
        template: "{orig}",
        sequence_start: 1,
        backup: None,
        folder: None,
        roots: &[],
        pair_raw: None,
        album: None,
        metadata: Some(&preset),
    };
    let result = import_batch(&lib, &[source], &options, &AtomicBool::new(false), |_| {}).unwrap();
    let metadata = lib.metadata(result[0].asset_id.as_ref().unwrap()).unwrap();
    assert_eq!(metadata.description, "Embedded caption");
    assert_eq!(metadata.keywords, ["existing"]);
    assert_eq!(metadata.iptc["city"], "Harbour city");
    assert_eq!(metadata.iptc["usageTerms"], "Existing terms");
}

#[test]
fn add_preset_preserves_embedded_culling_and_explicit_sidecar_zero() {
    let d = tempfile::tempdir().unwrap();
    let source = d.path().join("rated.jpg");
    embedded_jpeg(
        &source,
        &Metadata {
            rating: 4,
            label: "Red".into(),
            ..Metadata::default()
        },
    );
    let preset = ImportMetadata {
        creator: "Creator".into(),
        ..ImportMetadata::default()
    };
    for sidecar in [false, true] {
        if sidecar {
            rawtonic_metadata::write_xmp(
                &source.with_extension("xmp"),
                &Metadata {
                    label: "Blue".into(),
                    ..Metadata::default()
                },
                None,
                None,
            )
            .unwrap();
        }
        let lib = Library::create(
            &d.path().join(format!("Catalog-{sidecar}")),
            "Catalog",
            Mode::Catalog,
        )
        .unwrap();
        let results = rawtonic_ingest::batch::add_batch_with_metadata(
            &lib,
            std::slice::from_ref(&source),
            None,
            |_| rawtonic_ingest::batch::Medium::Disk,
            &AtomicBool::new(false),
            Some(&preset),
            |_| {},
        )
        .unwrap();
        let id = results[0].asset_id.as_ref().unwrap();
        let metadata = lib.metadata(id).unwrap();
        assert_eq!(metadata.creator, "Creator");
        assert_eq!(metadata.rating, if sidecar { 0 } else { 4 });
        assert_eq!(metadata.label, if sidecar { "Blue" } else { "Red" });
        lib.record_facts(
            id,
            &rawtonic_ingest::capture::capture_facts(&source).unwrap(),
        )
        .unwrap();
        assert_eq!(
            lib.metadata(id).unwrap(),
            metadata,
            "later facts must not erase the preset or culling state"
        );
    }
}

#[test]
fn add_preset_adopts_exif_camera_rating_without_an_xmp_packet() {
    let d = tempfile::tempdir().unwrap();
    let source = d.path().join("rated.NEF");
    // TIFF IFD0 Rating (0x4746), SHORT, four stars.
    fs::write(
        &source,
        b"II\x2a\0\x08\0\0\0\x01\0\x46\x47\x03\0\x01\0\0\0\x04\0\0\0\0\0\0\0",
    )
    .unwrap();
    let preset = ImportMetadata {
        creator: "Creator".into(),
        ..ImportMetadata::default()
    };
    let lib = Library::create(&d.path().join("Catalog"), "Catalog", Mode::Catalog).unwrap();
    let result = rawtonic_ingest::batch::add_batch_with_metadata(
        &lib,
        &[source],
        None,
        |_| rawtonic_ingest::batch::Medium::Disk,
        &AtomicBool::new(false),
        Some(&preset),
        |_| {},
    )
    .unwrap();
    let metadata = lib.metadata(result[0].asset_id.as_ref().unwrap()).unwrap();
    assert_eq!(metadata.rating, 4);
    assert_eq!(metadata.creator, "Creator");
}

#[test]
fn invalid_optional_exif_creator_does_not_block_import_or_resume() {
    let d = tempfile::tempdir().unwrap();
    let source = d.path().join("oversized.NEF");
    // A structurally valid TIFF Artist value beyond the catalog metadata limit.
    let creator = vec![b'A'; 1_000_002];
    let packet = rawtonic_metadata::export_xmp(
        &Metadata {
            copyright: "Existing embedded rights".into(),
            ..Metadata::default()
        },
        "Test",
    )
    .unwrap();
    let mut tiff = b"II\x2a\0\x08\0\0\0\x02\0\x3b\x01\x02\0".to_vec();
    tiff.extend((creator.len() as u32).to_le_bytes());
    tiff.extend(38_u32.to_le_bytes());
    tiff.extend([0xbc, 0x02, 0x01, 0x00]); // XMP tag 700, BYTE
    tiff.extend((packet.len() as u32).to_le_bytes());
    tiff.extend((38_u32 + creator.len() as u32).to_le_bytes());
    tiff.extend(0_u32.to_le_bytes());
    tiff.extend(creator);
    tiff.extend(packet.as_bytes());
    fs::write(&source, tiff).unwrap();
    let next = d.path().join("next.NEF");
    fs::write(&next, b"next raw").unwrap();
    let lib = Library::create(&d.path().join("Library"), "Library", Mode::Session).unwrap();
    let preset = ImportMetadata {
        creator: "Creator".into(),
        ..ImportMetadata::default()
    };
    let options = BatchOptions {
        template: "{orig}",
        sequence_start: 1,
        backup: None,
        folder: None,
        roots: &[],
        pair_raw: None,
        album: None,
        metadata: Some(&preset),
    };
    let job = rawtonic_ingest::queue::create_job(&lib, &[source, next], &options).unwrap();
    let results =
        rawtonic_ingest::queue::run_job(&lib, &job, &AtomicBool::new(false), |_| {}).unwrap();
    assert_eq!(results.len(), 2);
    assert!(results.iter().all(|r| r.error.is_none()), "{results:?}");
    for r in results {
        let metadata = lib.metadata(r.asset_id.as_ref().unwrap()).unwrap();
        assert_eq!(metadata.creator, "Creator");
        if r.source.file_name().unwrap() == "oversized.NEF" {
            assert_eq!(metadata.copyright, "Existing embedded rights");
        }
    }
    assert!(lib.unfinished_ingest_jobs().unwrap().is_empty());
    assert!(
        rawtonic_ingest::queue::run_job(&lib, &job, &AtomicBool::new(false), |_| {})
            .unwrap()
            .is_empty()
    );
}

fn preset_options(preset: &ImportMetadata) -> BatchOptions<'_> {
    BatchOptions {
        template: "{orig}",
        sequence_start: 1,
        backup: None,
        folder: None,
        roots: &[],
        pair_raw: None,
        album: None,
        metadata: Some(preset),
    }
}

/// A rating, label and keyword edit as the app makes it: in the turn, it
/// reads the photograph's metadata, changes it and writes it back.
fn rate(lib: &Library, id: &str) {
    let mut metadata = lib.metadata(id).unwrap();
    metadata.rating = 4;
    metadata.label = "Red".into();
    metadata.keywords.push("picked".into());
    lib.set_metadata(id, &metadata).unwrap();
}

#[test]
fn an_edit_that_has_the_turn_before_the_preset_is_kept() {
    let d = tempfile::tempdir().unwrap();
    let source = d.path().join("source.NEF");
    fs::write(&source, b"original raw bytes").unwrap();
    let hash = rawtonic_ingest::sha256(&source).unwrap();
    let lib = Library::create(&d.path().join("Library"), "Library", Mode::Session).unwrap();
    let preset = ImportMetadata {
        creator: "Preset creator".into(),
        keywords: vec!["preset".into()],
        ..ImportMetadata::default()
    };
    // The app's turn as a lock both writers take. The import asks for it
    // while the user's rating edit of the registered photograph holds it:
    // the edit is written while the import waits, then the turn is the
    // import's.
    static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let edits = std::cell::Cell::new(0);
    let directory = lib.directory.clone();
    let in_turn = || -> Box<dyn std::any::Any> {
        let edit = TURN.lock().unwrap();
        let other = Library::open(&directory).unwrap();
        let asset = other.assets(None).unwrap().pop().unwrap();
        rate(&other, &asset.id);
        edits.set(edits.get() + 1);
        drop(edit);
        Box::new(TURN.lock().unwrap())
    };
    let results = rawtonic_ingest::batch::import_batch_in_turn(
        &lib,
        std::slice::from_ref(&source),
        &preset_options(&preset),
        &AtomicBool::new(false),
        &in_turn,
        |_| {},
    )
    .unwrap();
    assert_eq!(edits.get(), 1, "the preset is written in the turn, once");
    let r = &results[0];
    assert!(r.error.is_none() && r.warning.is_none(), "{r:?}");
    let metadata = lib.metadata(r.asset_id.as_ref().unwrap()).unwrap();
    assert_eq!((metadata.rating, metadata.label.as_str()), (4, "Red"));
    assert_eq!(metadata.creator, "Preset creator");
    assert_eq!(metadata.keywords, ["picked", "preset"]);
    let xmp = fs::read_to_string(r.destination.as_ref().unwrap().with_extension("xmp")).unwrap();
    assert_eq!(rawtonic_metadata::read_xmp(&xmp).unwrap().0, metadata);
    assert_eq!(rawtonic_ingest::sha256(&source).unwrap(), hash);
}

#[test]
fn a_resumed_unfinished_photo_reapplies_explicit_overwrites_and_keeps_other_edits() {
    let d = tempfile::tempdir().unwrap();
    let source = d.path().join("source.NEF");
    fs::write(&source, b"original raw bytes").unwrap();
    let hash = rawtonic_ingest::sha256(&source).unwrap();
    let lib = Library::create(&d.path().join("Library"), "Library", Mode::Session).unwrap();
    let mut preset = ImportMetadata {
        creator: "Preset creator".into(),
        copyright: "Preset rights".into(),
        ..ImportMetadata::default()
    };
    preset.overwrite.insert("creator".into());
    let job = rawtonic_ingest::queue::create_job(
        &lib,
        std::slice::from_ref(&source),
        &preset_options(&preset),
    )
    .unwrap();
    let first =
        rawtonic_ingest::queue::run_job(&lib, &job, &AtomicBool::new(false), |_| {}).unwrap();
    let id = first[0].asset_id.clone().unwrap();
    // Cut off after the copy was registered, before the job knew it was
    // done; meanwhile the user edits the photograph.
    let item = &lib.ingest_job(&job).unwrap().items[0];
    lib.set_ingest_item(
        &job,
        item.position,
        rawtonic_catalog::ingest_jobs::ItemState::Copying,
        first[0].destination.as_deref(),
        None,
        None,
    )
    .unwrap();
    lib.set_ingest_job_state(&job, rawtonic_catalog::ingest_jobs::JobState::Interrupted)
        .unwrap();
    let mut edited = lib.metadata(&id).unwrap();
    edited.creator = "User creator".into();
    edited.copyright = "User rights".into();
    edited.rating = 3;
    lib.set_metadata(&id, &edited).unwrap();
    let resumed =
        rawtonic_ingest::queue::run_job(&lib, &job, &AtomicBool::new(false), |_| {}).unwrap();
    assert_eq!(resumed[0].asset_id.as_deref(), Some(id.as_str()));
    let metadata = lib.metadata(&id).unwrap();
    // By design: the unfinished photograph gets the import's explicit
    // overwrite again; fill-empty fields and other edits stay.
    assert_eq!(metadata.creator, "Preset creator");
    assert_eq!(metadata.copyright, "User rights");
    assert_eq!(metadata.rating, 3);
    assert!(lib.unfinished_ingest_jobs().unwrap().is_empty());
    assert_eq!(rawtonic_ingest::sha256(&source).unwrap(), hash);
}

fn full_of_keywords(path: &std::path::Path) -> rawtonic_metadata::Metadata {
    let metadata = Metadata {
        keywords: (0..rawtonic_metadata::MAX_KEYWORDS)
            .map(|i| format!("k{i}"))
            .collect(),
        ..Metadata::default()
    };
    rawtonic_metadata::write_xmp(path, &metadata, None, None).unwrap();
    metadata
}

#[test]
fn keywords_beyond_the_limit_are_a_warning_and_the_photo_is_imported_once() {
    let d = tempfile::tempdir().unwrap();
    let source = d.path().join("full.NEF");
    fs::write(&source, b"original raw bytes").unwrap();
    let card = full_of_keywords(&source.with_extension("xmp"));
    let next = d.path().join("next.NEF");
    fs::write(&next, b"next raw").unwrap();
    let hashes = [&source, &next].map(|p| rawtonic_ingest::sha256(p).unwrap());
    let lib = Library::create(&d.path().join("Library"), "Library", Mode::Session).unwrap();
    let preset = ImportMetadata {
        creator: "Preset creator".into(),
        keywords: vec!["preset".into()],
        ..ImportMetadata::default()
    };
    let job = rawtonic_ingest::queue::create_job(
        &lib,
        &[source.clone(), next.clone()],
        &preset_options(&preset),
    )
    .unwrap();
    let results =
        rawtonic_ingest::queue::run_job(&lib, &job, &AtomicBool::new(false), |_| {}).unwrap();
    assert_eq!(results.len(), 2);
    assert!(results.iter().all(|r| r.error.is_none()), "{results:?}");
    let full = lib.metadata(results[0].asset_id.as_ref().unwrap()).unwrap();
    assert_eq!(
        full.keywords, card.keywords,
        "its own keywords stay as they were"
    );
    assert_eq!(
        full.creator, "Preset creator",
        "the rest of the preset applies"
    );
    assert_eq!(
        results[0].warning.as_deref(),
        Some("Import keywords not applied: the photograph would have more than 10000 keywords")
    );
    let other = lib.metadata(results[1].asset_id.as_ref().unwrap()).unwrap();
    assert_eq!(other.keywords, ["preset"]);
    assert!(results[1].warning.is_none());
    // Done: nothing is left for a resume to stop at.
    assert!(lib.unfinished_ingest_jobs().unwrap().is_empty());
    assert!(
        rawtonic_ingest::queue::run_job(&lib, &job, &AtomicBool::new(false), |_| {})
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        [&source, &next].map(|p| rawtonic_ingest::sha256(p).unwrap()),
        hashes
    );
}

#[test]
fn add_reports_keywords_beyond_the_limit_and_adds_the_photo() {
    let d = tempfile::tempdir().unwrap();
    let source = d.path().join("full.jpg");
    fs::write(&source, b"photo").unwrap();
    let sidecar = source.with_extension("xmp");
    let card = full_of_keywords(&sidecar);
    let hashes = [&source, &sidecar].map(|p| rawtonic_ingest::sha256(p).unwrap());
    let lib = Library::create(&d.path().join("Catalog"), "Catalog", Mode::Catalog).unwrap();
    let preset = ImportMetadata {
        creator: "Preset creator".into(),
        keywords: vec!["preset".into()],
        ..ImportMetadata::default()
    };
    let results = rawtonic_ingest::batch::add_batch_with_metadata(
        &lib,
        std::slice::from_ref(&source),
        None,
        |_| rawtonic_ingest::batch::Medium::Disk,
        &AtomicBool::new(false),
        Some(&preset),
        |_| {},
    )
    .unwrap();
    let r = &results[0];
    assert!(r.error.is_none(), "{r:?}");
    assert!(
        r.warning
            .as_deref()
            .unwrap()
            .contains("more than 10000 keywords")
    );
    let metadata = lib.metadata(r.asset_id.as_ref().unwrap()).unwrap();
    assert_eq!(metadata.keywords, card.keywords);
    assert_eq!(metadata.creator, "Preset creator");
    assert_eq!(
        [&source, &sidecar].map(|p| rawtonic_ingest::sha256(p).unwrap()),
        hashes
    );
}

/// Ratings given in the import dialog (task IMPD): only the rated
/// photographs get one, written to the copy's catalog record and XMP after
/// the verified copy; the card's files and sidecars stay as they were, and
/// unrated photographs get no sidecar from a ratings-only import.
#[test]
fn ratings_from_the_import_dialog_reach_only_the_rated_copies() {
    let d = tempfile::tempdir().unwrap();
    let card = d.path().join("DCIM/100TEST");
    fs::create_dir_all(&card).unwrap();
    let rated = card.join("IMG_0001.NEF");
    let unrated = card.join("IMG_0002.NEF");
    fs::write(&rated, b"rated raw bytes").unwrap();
    fs::write(&unrated, b"unrated raw bytes").unwrap();
    let hashes = [&rated, &unrated].map(|p| rawtonic_ingest::sha256(p).unwrap());
    let lib = Library::create(&d.path().join("Library"), "Library", Mode::Session).unwrap();
    // Exactly what the dialog sends (`metadata` of `session_ingest`).
    let json = format!(
        r#"{{"ratings":{{{:?}:4}}}}"#,
        rated.to_string_lossy().into_owned()
    );
    let preset: ImportMetadata = serde_json::from_str(&json).unwrap();
    assert_eq!(preset.ratings.get(&rated), Some(&4));
    let results = import_batch(
        &lib,
        &[rated.clone(), unrated.clone()],
        &preset_options(&preset),
        &AtomicBool::new(false),
        |_| {},
    )
    .unwrap();
    assert_eq!(results.len(), 2);
    for r in &results {
        assert!(r.error.is_none(), "{r:?}");
        let dest = r.destination.as_ref().unwrap();
        let meta = lib.metadata(r.asset_id.as_ref().unwrap()).unwrap();
        if r.source == rated {
            assert_eq!(meta.rating, 4);
            let xmp = fs::read_to_string(dest.with_extension("xmp")).unwrap();
            assert_eq!(rawtonic_metadata::read_xmp(&xmp).unwrap().0.rating, 4);
        } else {
            assert_eq!(meta.rating, 0);
            assert!(!dest.with_extension("xmp").exists());
        }
    }
    assert_eq!(
        [&rated, &unrated].map(|p| rawtonic_ingest::sha256(p).unwrap()),
        hashes
    );
    assert!(!rated.with_extension("xmp").exists());
    assert!(!unrated.with_extension("xmp").exists());
}

#[test]
fn an_import_rating_replaces_the_camera_rating_and_must_be_one_to_five() {
    let d = tempfile::tempdir().unwrap();
    let source = d.path().join("IMG_0003.NEF");
    fs::write(&source, b"camera rated").unwrap();
    rawtonic_metadata::write_xmp(
        &source.with_extension("xmp"),
        &Metadata {
            rating: 2,
            ..Metadata::default()
        },
        None,
        None,
    )
    .unwrap();
    let lib = Library::create(&d.path().join("Library"), "Library", Mode::Session).unwrap();
    let mut preset = ImportMetadata {
        creator: "Photographer".into(),
        ..ImportMetadata::default()
    };
    preset.ratings.insert(source.clone(), 6);
    assert!(preset.validate().is_err());
    preset.ratings.insert(source.clone(), 5);
    let results = import_batch(
        &lib,
        std::slice::from_ref(&source),
        &preset_options(&preset),
        &AtomicBool::new(false),
        |_| {},
    )
    .unwrap();
    let meta = lib.metadata(results[0].asset_id.as_ref().unwrap()).unwrap();
    assert_eq!((meta.rating, meta.creator.as_str()), (5, "Photographer"));
}
