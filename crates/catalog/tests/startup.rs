use rawtonic_catalog::{Library, Mode};
use rusqlite::Connection;
use serde_json::json;
use std::fs;

#[test]
fn reopening_catalog_with_unconvertible_verbatim_paths_needs_no_writer() {
    let temp = tempfile::tempdir().unwrap();
    let catalog = temp.path().join("Main.catalog");
    let photo = temp.path().join("photo.jpg");
    fs::write(&photo, b"synthetic photograph").unwrap();
    let lib = Library::create(&catalog, "Main", Mode::Catalog).unwrap();
    let id = lib.add_asset(&photo).unwrap().id;
    let mut observer = Connection::open(
        lib.directory
            .join(rawtonic_catalog::layout::database_name(Mode::Catalog)),
    )
    .unwrap();
    drop(lib);

    // A trailing dot needs verbatim spelling on Windows. No corresponding
    // file or folder is needed for the stored-path migration.
    let verbatim = r"\\?\C:\Folder.";
    observer
        .execute(
            "UPDATE roots SET volume_path=? WHERE external=1",
            [verbatim],
        )
        .unwrap();
    observer
        .execute(
            "INSERT INTO hot_folder(id,folder,template) VALUES(1,?,'')",
            [verbatim],
        )
        .unwrap();
    let cached_volume = r#"{"id":"test-drive","name":"Test drive","mount_point":"C:\\"}"#;
    observer
        .execute(
            "INSERT INTO folder_root_volumes(path,volume) VALUES(?,?)",
            [verbatim, cached_volume],
        )
        .unwrap();
    #[cfg(windows)]
    let obsolete = r"\\?\C:\Folder";
    #[cfg(windows)]
    observer
        .execute(
            "INSERT INTO folder_root_volumes(path,volume) VALUES(?,?)",
            [obsolete, cached_volume],
        )
        .unwrap();
    drop(Library::open(&catalog).unwrap());
    #[cfg(windows)]
    assert!(
        !observer
            .prepare("SELECT 1 FROM folder_root_volumes WHERE path=?")
            .unwrap()
            .exists([obsolete])
            .unwrap()
    );

    // An unchanged UPDATE can leave data_version alone. Holding the WAL
    // write lock also catches attempts to write the same value.
    let writer = observer
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .unwrap();
    let reopened = Library::open(&catalog).unwrap();
    assert_eq!(reopened.asset_at(&photo).unwrap().unwrap().id, id);
    let stored: (String, String) = writer
        .query_row(
            "SELECT volume_path, (SELECT folder FROM hot_folder) FROM roots WHERE external=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(stored, (verbatim.to_owned(), verbatim.to_owned()));
    let cached: String = writer
        .query_row(
            "SELECT volume FROM folder_root_volumes WHERE path=?",
            [verbatim],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(cached, cached_volume);
}

#[test]
fn path_verification_writes_only_missing_transitions_and_preserves_edits() {
    let temp = tempfile::tempdir().unwrap();
    let lib = Library::create(temp.path(), "Startup", Mode::Session).unwrap();
    let source = lib.directory.join("Capture/photo.arw");
    fs::write(&source, b"fixture original").unwrap();
    let asset = lib.add_asset(&source).unwrap();
    let state = json!({"rating":4,"tags":["kept"],"adjustments":{"exposure":0.5}});
    lib.save_editor_state(&asset.id, &state).unwrap();
    let saved = lib.editor_state(&asset.id).unwrap();
    let version = lib.primary_version(&asset.id).unwrap();
    let recipe = lib.recipe(&version).unwrap();
    let observer = Connection::open(lib.directory.join("session.sqlite")).unwrap();
    let data_version = || {
        observer
            .query_row("PRAGMA data_version", [], |r| r.get::<_, i64>(0))
            .unwrap()
    };

    let before = data_version();
    assert_eq!(lib.verify_paths().unwrap(), 0);
    assert_eq!(
        data_version(),
        before,
        "unchanged startup must not write SQLite"
    );

    fs::remove_file(&source).unwrap();
    assert_eq!(lib.verify_paths().unwrap(), 1);
    assert!(lib.asset(&asset.id).unwrap().missing);
    assert_ne!(data_version(), before);
    let missing_version = data_version();
    assert_eq!(lib.verify_paths().unwrap(), 1);
    assert_eq!(
        data_version(),
        missing_version,
        "unchanged missing state must not write"
    );

    fs::write(&source, b"fixture original").unwrap();
    assert_eq!(lib.verify_paths().unwrap(), 0);
    let restored = lib.asset(&asset.id).unwrap();
    assert!(!restored.missing);
    assert_eq!(restored.fingerprint, asset.fingerprint);
    assert_eq!(lib.editor_state(&asset.id).unwrap(), saved);
    assert_eq!(lib.recipe(&version).unwrap(), recipe);
    assert_eq!(fs::read(source).unwrap(), b"fixture original");
}

#[test]
fn startup_index_preserves_adoption_candidates_and_explicit_metadata_clears() {
    let temp = tempfile::tempdir().unwrap();
    let lib = Library::create(temp.path(), "Adoption", Mode::Session).unwrap();
    let mut entries = Vec::new();
    for name in ["untouched", "recipe_only", "edited", "explicit_clear"] {
        let path = lib.directory.join(format!("Capture/{name}.arw"));
        fs::write(&path, b"fixture").unwrap();
        entries.push(lib.add_asset(&path).unwrap());
    }
    let version = lib.primary_version(&entries[1].id).unwrap();
    lib.save_recipe(
        &version,
        &json!({"schema_version":1,"adjustments":{"exposure":0.5}}),
        None,
    )
    .unwrap();
    lib.save_editor_state(&entries[2].id, &json!({"rating":3,"adjustments":{}}))
        .unwrap();
    lib.set_metadata(&entries[3].id, &Default::default())
        .unwrap();

    let index = lib.index_entries().unwrap();
    assert_eq!(index.len(), entries.len());
    for (asset, expected) in entries.iter().zip([true, true, false, false]) {
        let entry = index.get(&asset.path).unwrap();
        assert_eq!(entry.id, asset.id);
        assert_eq!(entry.needs_metadata_adoption, expected);
    }
}

#[test]
fn bulk_editor_states_match_primary_heads_metadata_overrides_and_path_scope() {
    let temp = tempfile::tempdir().unwrap();
    let lib = Library::create(temp.path(), "Listing", Mode::Session).unwrap();
    let mut assets = Vec::new();
    for name in ["edited", "neutral", "outside_scope"] {
        let path = lib.directory.join(format!("Capture/{name}.arw"));
        fs::write(&path, b"fixture").unwrap();
        assets.push(lib.add_asset(&path).unwrap());
    }
    lib.save_editor_state(
        &assets[0].id,
        &json!({"version":1,"rating":4,"tags":["old"],"adjustments":{"exposure":0.5}}),
    )
    .unwrap();
    lib.set_metadata(&assets[0].id, &Default::default())
        .unwrap();
    // A non-primary recipe must not replace or duplicate the primary state.
    let db = Connection::open(lib.directory.join("session.sqlite")).unwrap();
    // The library's own connections index versions' AI facts (schema 17).
    db.create_scalar_function(
        "rawtonic_ai_facts",
        1,
        rusqlite::functions::FunctionFlags::SQLITE_UTF8,
        |_| Ok(0),
    )
    .unwrap();
    db.execute(
        "INSERT INTO versions(id,asset_id,name,is_primary) VALUES('copy',?,'Copy',0)",
        [&assets[0].id],
    )
    .unwrap();
    lib.save_recipe("copy", &json!({"schema_version":1,"editor_state":{"version":1,"rating":5,"adjustments":{"exposure":2}}}), None).unwrap();
    let paths = assets[..2].iter().map(|asset| asset.path.clone()).collect();
    let mut seen = std::collections::HashMap::new();
    lib.visit_editor_states(&paths, |path, state| {
        assert!(seen.insert(path.to_owned(), state).is_none());
    })
    .unwrap();
    assert_eq!(seen.len(), 2);
    for asset in &assets[..2] {
        assert_eq!(seen[&asset.path], lib.editor_state(&asset.id).unwrap());
    }
    assert!(seen[&assets[1].path].is_none());
    let state = seen[&assets[0].path].as_ref().unwrap();
    assert_eq!(state["rating"], 0);
    assert_eq!(state["tags"], json!([]));
    assert_eq!(state["adjustments"]["exposure"], 0.5);
}

/// A rating, keywords or label the library holds for a photograph never
/// edited (`rawtonic rate`, an adopted XMP) reach the app through the editor
/// state, without turning the photo into an edited one.
#[test]
fn library_metadata_of_an_unedited_photo_is_in_its_editor_state() {
    let temp = tempfile::tempdir().unwrap();
    let lib = Library::create(temp.path(), "Rated", Mode::Session).unwrap();
    let mut assets = Vec::new();
    for name in ["rated.arw", "plain.arw"] {
        let source = lib.directory.join("Capture").join(name);
        fs::write(&source, name).unwrap();
        assets.push(lib.add_asset(&source).unwrap());
    }
    let mut meta = lib.metadata(&assets[0].id).unwrap();
    meta.rating = 4;
    meta.label = "Green".into();
    meta.keywords = vec!["studio".into()];
    lib.set_metadata(&assets[0].id, &meta).unwrap();
    let mut flagged = lib.metadata(&assets[1].id).unwrap();
    flagged.flag = 1;
    lib.set_metadata(&assets[1].id, &flagged).unwrap();

    let state = lib.editor_state(&assets[0].id).unwrap().unwrap();
    assert_eq!(state["rating"], 4);
    assert_eq!(state["tags"], json!(["user:studio", "color:green"]));
    assert!(
        state["adjustments"].is_null(),
        "still opens as never edited"
    );
    assert!(lib.editor_state(&assets[1].id).unwrap().is_none());

    let paths = assets.iter().map(|asset| asset.path.clone()).collect();
    let mut seen = std::collections::HashMap::new();
    lib.visit_editor_states(&paths, |path, state| {
        seen.insert(path.to_owned(), state);
    })
    .unwrap();
    assert_eq!(seen[&assets[0].path].as_ref(), Some(&state));
    assert!(seen[&assets[1].path].is_none());
}

#[test]
fn listing_uses_scoped_external_paths_and_skips_adjustment_blobs() {
    let temp = tempfile::tempdir().unwrap();
    let lib = Library::create(&temp.path().join("Main.catalog"), "Main", Mode::Catalog).unwrap();
    let mask = "p".repeat(128 * 1024);
    let mut assets = Vec::new();
    for folder in ["first", "second"] {
        let dir = temp.path().join(folder);
        fs::create_dir(&dir).unwrap();
        let path = dir.join("same.arw");
        rawtonic_fs::atomic_write(&path, folder).unwrap();
        let asset = lib.add_asset(&path).unwrap();
        lib.save_editor_state(
            &asset.id,
            &json!({
                "version":1, "rating":4, "tags":[folder],
                "adjustments":{"aiPatches":[{"data":mask}]}
            }),
        )
        .unwrap();
        assets.push(asset);
    }
    let wanted = &assets[1];
    let mut seen = Vec::new();
    lib.visit_editor_states(&[wanted.path.clone()].into(), |path, state| {
        seen.push(path.to_owned());
        let state = state.unwrap();
        assert_eq!(state["rating"], 4);
        assert!(
            state["adjustments"]["aiPatches"][0]["data"]
                .as_str()
                .unwrap()
                .len()
                < 128
        );
    })
    .unwrap();
    assert_eq!(seen, std::slice::from_ref(&wanted.path));
    assert_eq!(
        lib.editor_state(&wanted.id).unwrap().unwrap()["adjustments"]["aiPatches"][0]["data"],
        mask
    );
}
