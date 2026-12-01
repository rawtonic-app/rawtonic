//! Library search and smart albums (G36/G37): every field, nested groups,
//! facets, smart albums kept current, the capture-facts pass, migration.
use rawtonic_catalog::{CaptureFacts, Field, Library, Mode, Rule, SMART};
use rawtonic_fs::Canonical;
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};

fn rule(value: Value) -> Rule {
    serde_json::from_value(value).unwrap()
}

/// File names, sorted (search results come in path order).
fn names(paths: Vec<PathBuf>) -> Vec<String> {
    let mut names: Vec<String> = paths
        .iter()
        .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[allow(clippy::too_many_arguments)] // one fixture photograph per call, field by field
fn facts(
    make: &str,
    model: &str,
    lens: &str,
    iso: u32,
    focal: f64,
    aperture: f64,
    exposure: f64,
    captured: &str,
) -> CaptureFacts {
    CaptureFacts {
        captured: Some(captured.into()),
        make: Some(make.into()),
        model: Some(model.into()),
        lens: Some(lens.into()),
        focal_length: Some(focal),
        aperture: Some(aperture),
        iso: Some(iso),
        exposure: Some(exposure),
        source_type: None,
        camera_rating: None,
        ..CaptureFacts::default()
    }
}

/// Four photographs with capture facts, ratings, labels, flags, keywords.
fn library(dir: &Path) -> (Library, Vec<String>) {
    let lib = Library::create(&dir.join("Job"), "Job", Mode::Session).unwrap();
    let capture = lib.directory.join("Capture");
    fs::create_dir_all(capture.join("Day 2")).unwrap();
    let files = [
        (
            "DSC00123.ARW",
            facts(
                "SONY",
                "ILCE-7RM4",
                "FE 24-70mm F2.8 GM",
                100,
                24.0,
                2.8,
                1.0 / 250.0,
                "2026-10-01 10:00:00",
            ),
        ),
        (
            "DSC00124.ARW",
            facts(
                "SONY",
                "ILCE-7RM4",
                "FE 85mm F1.4 GM",
                3200,
                85.0,
                1.4,
                1.0 / 60.0,
                "2026-10-01 18:30:00",
            ),
        ),
        (
            "IMG_0001.CR3",
            facts(
                "Canon",
                "Canon EOS R5",
                "RF24-105mm F4 L IS USM",
                800,
                105.0,
                4.0,
                0.5,
                "2026-09-15 12:00:00",
            ),
        ),
        ("Day 2/scan.jpg", CaptureFacts::default()),
    ];
    let mut ids = Vec::new();
    for (name, facts) in files {
        let path = capture.join(name);
        fs::write(&path, name.as_bytes()).unwrap();
        let id = lib.add_asset(&path).unwrap().id;
        lib.record_facts(&id, &facts).unwrap();
        ids.push(id);
    }
    let states = [
        json!({"rating":5,"tags":["user:wedding","user:Bride","color:red"],"adjustments":{}}),
        json!({"rating":3,"tags":["user:wedding","user:dance floor"],"adjustments":{}}),
        json!({"rating":0,"tags":["user:landscape","color:blue"],"adjustments":{}}),
        json!({"rating":1,"tags":[],"adjustments":{}}),
    ];
    for (id, state) in ids.iter().zip(states) {
        lib.save_editor_state(id, &state).unwrap();
    }
    lib.set_flags(&ids[..1], 1).unwrap();
    lib.set_flags(&ids[2..3], -1).unwrap();
    (lib, ids)
}

fn found(lib: &Library, value: Value) -> Vec<String> {
    names(lib.search(&rule(value)).unwrap())
}

/// "Contains the whole words": a word of a name is a space-separated word;
/// in a camera or lens name a word in square brackets is that word (as
/// Lightroom reads `[IF]`), in a file name brackets are part of it.
#[test]
fn whole_words_keep_brackets_in_file_names_and_drop_them_around_lens_words() {
    let tmp = tempfile::tempdir().unwrap();
    let lib = Library::create(&tmp.path().join("Job"), "Job", Mode::Session).unwrap();
    let capture = lib.directory.join("Capture");
    fs::create_dir_all(&capture).unwrap();
    for (name, lens) in [
        ("[FINAL] IMG_0001.CR3", "Zoom [IF] IMG[1]"),
        ("[[FINAL]] IMG_0001.CR3", "Zoom IMG1"),
        ("FINAL IMG_0001.CR3", ""),
    ] {
        let path = capture.join(name);
        fs::write(&path, name.as_bytes()).unwrap();
        let id = lib.add_asset(&path).unwrap().id;
        let facts = CaptureFacts {
            lens: (!lens.is_empty()).then(|| lens.into()),
            ..CaptureFacts::default()
        };
        lib.record_facts(&id, &facts).unwrap();
    }
    let words = |field: &str, value: &str| {
        found(&lib, json!({"field": field, "op": "words", "value": value}))
    };
    assert_eq!(words("filename", "[FINAL]"), ["[FINAL] IMG_0001.CR3"]);
    assert_eq!(words("filename", "[[FINAL]]"), ["[[FINAL]] IMG_0001.CR3"]);
    assert_eq!(words("filename", "FINAL"), ["FINAL IMG_0001.CR3"]);
    assert_eq!(words("lens", "IF"), ["[FINAL] IMG_0001.CR3"]);
    assert!(words("lens", "[IF]").is_empty());
    assert_eq!(words("lens", "IMG[1]"), ["[FINAL] IMG_0001.CR3"]);
    assert_eq!(words("lens", "IMG1"), ["[[FINAL]] IMG_0001.CR3"]);
}

#[test]
fn text_finds_part_of_any_word_in_any_searchable_field() {
    let d = tempfile::tempdir().unwrap();
    let (lib, _) = library(d.path());
    // Part of a file name (not a word start), like Lightroom's "contains".
    assert_eq!(
        found(&lib, json!({"field":"text","op":"contains","value":"0123"})),
        ["DSC00123.ARW"]
    );
    // Keywords, camera, lens and folder names are searchable; case is ignored.
    assert_eq!(
        found(
            &lib,
            json!({"field":"text","op":"contains","value":"BRIDE"})
        ),
        ["DSC00123.ARW"]
    );
    assert_eq!(
        found(
            &lib,
            json!({"field":"text","op":"contains","value":"eos r5"})
        ),
        ["IMG_0001.CR3"]
    );
    assert_eq!(
        found(&lib, json!({"field":"text","op":"contains","value":"85mm"})),
        ["DSC00124.ARW"]
    );
    assert_eq!(
        found(&lib, json!({"field":"text","op":"contains","value":"day"})),
        ["scan.jpg"]
    );
    // Every word must be there; words shorter than the index's trigrams too.
    assert_eq!(
        found(
            &lib,
            json!({"field":"text","op":"contains","value":"wedding 4"})
        ),
        ["DSC00123.ARW", "DSC00124.ARW"]
    );
    assert_eq!(
        found(
            &lib,
            json!({"field":"text","op":"contains","value":"wedding 85"})
        ),
        ["DSC00124.ARW"]
    );
    assert_eq!(
        found(
            &lib,
            json!({"field":"text","op":"containsAny","value":"bride landscape"})
        ),
        ["DSC00123.ARW", "IMG_0001.CR3"]
    );
    assert_eq!(
        found(
            &lib,
            json!({"field":"text","op":"notContains","value":"wedding"})
        ),
        ["IMG_0001.CR3", "scan.jpg"]
    );
    // Search syntax is text: quotes and FTS operators find nothing odd.
    assert!(
        found(
            &lib,
            json!({"field":"text","op":"contains","value":"\"OR\" * NEAR("})
        )
        .is_empty()
    );
    // A word most photographs hold is checked row by row instead of
    // through the index: the same result.
    assert_eq!(
        found(
            &lib,
            json!({"field":"text","op":"contains","value":"APTUR 0123"})
        ),
        ["DSC00123.ARW"]
    );
    assert_eq!(
        found(
            &lib,
            json!({"field":"text","op":"notContains","value":"apture"})
        )
        .len(),
        0
    );
    // The CLI's search is the same search.
    assert_eq!(lib.assets(Some("0123")).unwrap().len(), 1);
}

#[test]
fn every_field_compares_as_documented() {
    let d = tempfile::tempdir().unwrap();
    let (lib, _) = library(d.path());
    let cases: Vec<(Value, Vec<&str>)> = vec![
        (
            json!({"field":"camera","op":"is","value":"ilce-7rm4"}),
            vec!["DSC00123.ARW", "DSC00124.ARW"],
        ),
        (
            json!({"field":"make","op":"is","value":"Canon"}),
            vec!["IMG_0001.CR3"],
        ),
        (json!({"field":"camera","op":"empty"}), vec!["scan.jpg"]),
        (
            json!({"field":"lens","op":"contains","value":"GM 85"}),
            vec!["DSC00124.ARW"],
        ),
        // Whole words of the name (ignoring case): "85mm" is one, "85" is not.
        (
            json!({"field":"lens","op":"words","value":"85mm ge1.4 gm"}),
            vec![],
        ),
        (
            json!({"field":"lens","op":"words","value":"85mm f1.4 gm"}),
            vec!["DSC00124.ARW"],
        ),
        (json!({"field":"lens","op":"words","value":"85"}), vec![]),
        (
            json!({"field":"lens","op":"words","value":"GM"}),
            vec!["DSC00123.ARW", "DSC00124.ARW"],
        ),
        (
            json!({"field":"lens","op":"startsWith","value":"rf"}),
            vec!["IMG_0001.CR3"],
        ),
        (
            json!({"field":"lens","op":"endsWith","value":"usm"}),
            vec!["IMG_0001.CR3"],
        ),
        (
            json!({"field":"filename","op":"startsWith","value":"dsc"}),
            vec!["DSC00123.ARW", "DSC00124.ARW"],
        ),
        (
            json!({"field":"filename","op":"words","value":"DSC00123.arw"}),
            vec!["DSC00123.ARW"],
        ),
        (
            json!({"field":"filename","op":"words","value":"DSC00123"}),
            vec![],
        ),
        (
            json!({"field":"filename","op":"is","value":"scan.jpg"}),
            vec!["scan.jpg"],
        ),
        (
            json!({"field":"keyword","op":"is","value":"WEDDING"}),
            vec!["DSC00123.ARW", "DSC00124.ARW"],
        ),
        (
            json!({"field":"keyword","op":"isNot","value":"wedding"}),
            vec!["IMG_0001.CR3", "scan.jpg"],
        ),
        (
            json!({"field":"keyword","op":"contains","value":"floor"}),
            vec!["DSC00124.ARW"],
        ),
        (json!({"field":"keyword","op":"empty"}), vec!["scan.jpg"]),
        (
            json!({"field":"fileType","op":"is","value":"raw"}),
            vec!["DSC00123.ARW", "DSC00124.ARW", "IMG_0001.CR3"],
        ),
        (
            json!({"field":"fileType","op":"is","value":["jpeg","tiff"]}),
            vec!["scan.jpg"],
        ),
        (
            json!({"field":"fileType","op":"isNot","value":"jpeg"}),
            vec!["DSC00123.ARW", "DSC00124.ARW", "IMG_0001.CR3"],
        ),
        (
            json!({"field":"rating","op":"ge","value":3}),
            vec!["DSC00123.ARW", "DSC00124.ARW"],
        ),
        (
            json!({"field":"rating","op":"is","value":5}),
            vec!["DSC00123.ARW"],
        ),
        (json!({"field":"rating","op":"empty"}), vec!["IMG_0001.CR3"]),
        (
            json!({"field":"rating","op":"between","value":[1,3]}),
            vec!["DSC00124.ARW", "scan.jpg"],
        ),
        (
            json!({"field":"flag","op":"is","value":"picked"}),
            vec!["DSC00123.ARW"],
        ),
        (
            json!({"field":"flag","op":"is","value":["unflagged","rejected"]}),
            vec!["DSC00124.ARW", "IMG_0001.CR3", "scan.jpg"],
        ),
        (
            json!({"field":"label","op":"is","value":["red","none"]}),
            vec!["DSC00123.ARW", "DSC00124.ARW", "scan.jpg"],
        ),
        (
            json!({"field":"label","op":"notEmpty"}),
            vec!["DSC00123.ARW", "IMG_0001.CR3"],
        ),
        (
            json!({"field":"iso","op":"ge","value":800}),
            vec!["DSC00124.ARW", "IMG_0001.CR3"],
        ),
        (json!({"field":"iso","op":"empty"}), vec!["scan.jpg"]),
        (
            json!({"field":"focalLength","op":"between","value":[20,50]}),
            vec!["DSC00123.ARW"],
        ),
        (
            json!({"field":"aperture","op":"le","value":2.8}),
            vec!["DSC00123.ARW", "DSC00124.ARW"],
        ),
        (
            json!({"field":"aperture","op":"is","value":4}),
            vec!["IMG_0001.CR3"],
        ),
        // 1/250 s is 0.004 s; cameras write it as 1/250 or 10/2500.
        (
            json!({"field":"exposure","op":"is","value":0.004}),
            vec!["DSC00123.ARW"],
        ),
        (
            json!({"field":"exposure","op":"gt","value":0.004}),
            vec!["DSC00124.ARW", "IMG_0001.CR3"],
        ),
        (
            json!({"field":"captureDate","op":"is","value":"2026-10-01"}),
            vec!["DSC00123.ARW", "DSC00124.ARW"],
        ),
        (
            json!({"field":"captureDate","op":"lt","value":"2026-10-01"}),
            vec!["IMG_0001.CR3"],
        ),
        (
            json!({"field":"captureDate","op":"between","value":["2026-09-01","2026-09-30"]}),
            vec!["IMG_0001.CR3"],
        ),
        (
            json!({"field":"captureDate","op":"empty"}),
            vec!["scan.jpg"],
        ),
        (
            json!({"field":"offline","op":"is","value":false}),
            vec!["DSC00123.ARW", "DSC00124.ARW", "IMG_0001.CR3", "scan.jpg"],
        ),
        (
            json!({"field":"previousImport","op":"is","value":true}),
            vec![],
        ),
    ];
    for (value, expected) in cases {
        assert_eq!(found(&lib, value.clone()), expected, "{value}");
    }
}

#[test]
fn exact_exposure_excludes_camera_rounding() {
    let d = tempfile::tempdir().unwrap();
    let (lib, ids) = library(d.path());
    lib.record_facts(
        &ids[0],
        &CaptureFacts {
            exposure: Some(1.0 / 100.0),
            ..CaptureFacts::default()
        },
    )
    .unwrap();
    let seconds = (-6.6_f64).exp2();
    assert_eq!(
        found(&lib, json!({"field":"exposure","op":"is","value":seconds})),
        ["DSC00123.ARW"]
    );
    assert!(
        found(
            &lib,
            json!({"field":"exposureExact","op":"is","value":seconds})
        )
        .is_empty()
    );
    assert_eq!(
        found(
            &lib,
            json!({"field":"exposureExact","op":"is","value":(-6.65_f64).exp2()})
        ),
        ["DSC00123.ARW"]
    );
}

#[test]
fn groups_nest_with_all_any_and_none() {
    let d = tempfile::tempdir().unwrap();
    let (lib, _) = library(d.path());
    // Sony at 3 stars or more, or anything rejected — but no "Bride".
    let nested = json!({"combine":"all","rules":[
        {"combine":"any","rules":[
            {"combine":"all","rules":[
                {"field":"make","op":"is","value":"sony"},
                {"field":"rating","op":"ge","value":3}
            ]},
            {"field":"flag","op":"is","value":"rejected"}
        ]},
        {"combine":"none","rules":[{"field":"keyword","op":"is","value":"bride"}]}
    ]});
    assert_eq!(found(&lib, nested), ["DSC00124.ARW", "IMG_0001.CR3"]);
    // Empty groups: all/none match everything, any matches nothing.
    assert_eq!(found(&lib, json!({"combine":"all","rules":[]})).len(), 4);
    assert_eq!(found(&lib, json!({"combine":"none","rules":[]})).len(), 4);
    assert!(found(&lib, json!({"combine":"any","rules":[]})).is_empty());
}

#[test]
fn rules_that_cannot_be_evaluated_are_refused() {
    let d = tempfile::tempdir().unwrap();
    let (lib, _) = library(d.path());
    for bad in [
        json!({"field":"rating","op":"ge","value":7}),
        json!({"field":"rating","op":"contains","value":"x"}),
        json!({"field":"flag","op":"is","value":"maybe"}),
        json!({"field":"label","op":"is","value":"orange"}),
        json!({"field":"fileType","op":"is","value":"mp4"}),
        json!({"field":"captureDate","op":"is","value":"yesterday"}),
        json!({"field":"captureDate","op":"inLast","value":{"amount":0,"unit":"days"}}),
        json!({"field":"captureDate","op":"inLast","value":{"amount":2,"unit":"fortnights"}}),
        json!({"field":"iso","op":"between","value":[100]}),
        json!({"field":"folder","op":"contains","value":"../outside"}),
    ] {
        assert!(lib.search(&rule(bad.clone())).is_err(), "{bad}");
    }
    // Too deep.
    let mut deep = json!({"field":"rating","op":"ge","value":1});
    for _ in 0..20 {
        deep = json!({"combine":"all","rules":[deep]});
    }
    assert!(lib.search(&rule(deep)).is_err());
    // Unknown fields and operators are not even read.
    assert!(serde_json::from_value::<Rule>(json!({"field":"gps","op":"is","value":1})).is_err());
}

#[test]
fn relative_dates_count_back_from_today() {
    let d = tempfile::tempdir().unwrap();
    let (lib, ids) = library(d.path());
    let today = rawtonic_runtime::local_time::now().date();
    let day = |n: i64| {
        let date = today.checked_sub(jiff::Span::new().days(n)).unwrap();
        format!("{date} 09:00:00")
    };
    for (id, captured) in ids.iter().zip([day(0), day(6), day(7), day(400)]) {
        lib.record_facts(
            id,
            &CaptureFacts {
                captured: Some(captured),
                ..Default::default()
            },
        )
        .unwrap();
    }
    let last = |amount: u32, unit: &str| {
        found(
            &lib,
            json!({"field":"captureDate","op":"inLast","value":{"amount":amount,"unit":unit}}),
        )
    };
    assert_eq!(last(1, "days"), ["DSC00123.ARW"]);
    assert_eq!(last(7, "days"), ["DSC00123.ARW", "DSC00124.ARW"]);
    assert_eq!(last(1, "weeks"), ["DSC00123.ARW", "DSC00124.ARW"]);
    assert_eq!(last(1, "months").len(), 3);
    assert_eq!(last(2, "years").len(), 4);
    assert_eq!(
        found(
            &lib,
            json!({"field":"captureDate","op":"notInLast","value":{"amount":1,"unit":"years"}})
        ),
        ["scan.jpg"]
    );
}

#[test]
fn folders_albums_and_offline_photographs_scope_a_search() {
    let d = tempfile::tempdir().unwrap();
    let (lib, ids) = library(d.path());
    let capture = lib.directory.join("Capture");
    let inside = |op: &str| {
        found(
            &lib,
            json!({"field":"folder","op":op,"value":capture.to_string_lossy()}),
        )
    };
    assert_eq!(inside("contains").len(), 4);
    assert_eq!(
        inside("is"),
        ["DSC00123.ARW", "DSC00124.ARW", "IMG_0001.CR3"]
    );
    assert_eq!(inside("isNot"), ["scan.jpg"]);
    let day2 = capture.join("Day 2");
    assert_eq!(
        found(
            &lib,
            json!({"field":"folder","op":"is","value":day2.to_string_lossy()})
        ),
        ["scan.jpg"]
    );
    // A folder outside the library holds none of its photographs.
    assert!(found(&lib, json!({"field":"folder","op":"contains","value":d.path().join("elsewhere").to_string_lossy()})).is_empty());

    let album = lib.create_collection("Picks", None).unwrap();
    lib.add_to_collection(&album.id, &ids[1..3]).unwrap();
    let group = lib
        .create_collection_of_kind("Clients", None, rawtonic_catalog::GROUP)
        .unwrap();
    let inner = lib.create_collection("Inner", Some(&group.id)).unwrap();
    lib.add_to_collection(&inner.id, &ids[3..]).unwrap();
    assert_eq!(
        found(&lib, json!({"field":"album","op":"is","value":album.id})),
        ["DSC00124.ARW", "IMG_0001.CR3"]
    );
    assert_eq!(
        found(&lib, json!({"field":"album","op":"isNot","value":album.id})),
        ["DSC00123.ARW", "scan.jpg"]
    );
    assert_eq!(
        found(&lib, json!({"field":"album","op":"is","value":group.id})),
        ["scan.jpg"]
    );
    assert!(found(&lib, json!({"field":"album","op":"is","value":"gone"})).is_empty());

    fs::remove_file(capture.join("IMG_0001.CR3")).unwrap();
    lib.verify_paths().unwrap();
    assert_eq!(
        found(&lib, json!({"field":"offline","op":"is","value":true})),
        ["IMG_0001.CR3"]
    );
}

#[test]
fn smart_albums_stay_current_and_live_among_the_albums() {
    let d = tempfile::tempdir().unwrap();
    let (lib, ids) = library(d.path());
    let group = lib
        .create_collection_of_kind("Weddings", None, rawtonic_catalog::GROUP)
        .unwrap();
    let rules = rule(json!({"combine":"all","rules":[
        {"field":"keyword","op":"is","value":"wedding"},
        {"field":"rating","op":"ge","value":4}
    ]}));
    let smart = lib
        .create_smart_collection("Best of the wedding", Some(&group.id), &rules)
        .unwrap();
    assert_eq!((smart.kind.as_str(), smart.count), (SMART, 1));
    assert_eq!(
        names(lib.collection_paths(&smart.id).unwrap()),
        ["DSC00123.ARW"]
    );

    // A rating or keyword change shows at once: nothing to refresh.
    let mut meta = lib.metadata(&ids[1]).unwrap();
    meta.rating = 4;
    lib.set_metadata(&ids[1], &meta).unwrap();
    assert_eq!(
        names(lib.collection_paths(&smart.id).unwrap()),
        ["DSC00123.ARW", "DSC00124.ARW"]
    );
    lib.save_editor_state(
        &ids[0],
        &json!({"rating":5,"tags":["user:Bride"],"adjustments":{}}),
    )
    .unwrap();
    assert_eq!(
        names(lib.collection_paths(&smart.id).unwrap()),
        ["DSC00124.ARW"]
    );

    let listed = lib.collections().unwrap();
    let entry = listed.iter().find(|c| c.id == smart.id).unwrap();
    assert_eq!(
        (entry.count, entry.parent.as_deref(), entry.rules.as_ref()),
        (1, Some(group.id.as_str()), Some(&rules))
    );
    // A group holds smart albums too; a search of the group finds theirs.
    assert_eq!(
        found(&lib, json!({"field":"album","op":"is","value":group.id})),
        ["DSC00124.ARW"]
    );

    // Rules can be changed; photographs cannot be put into a smart album.
    lib.set_collection_rules(
        &smart.id,
        &rule(json!({"field":"make","op":"is","value":"canon"})),
    )
    .unwrap();
    assert_eq!(
        names(lib.collection_paths(&smart.id).unwrap()),
        ["IMG_0001.CR3"]
    );
    assert!(lib.add_to_collection(&smart.id, &ids[..1]).is_err());
    assert!(lib.set_collection_rules(&group.id, &rules).is_err());
    assert!(lib.create_collection_of_kind("x", None, SMART).is_err());

    // Smart albums refer to albums and to each other; a loop matches nothing
    // there instead of running forever.
    let other = lib
        .create_smart_collection("Loop", None, &Rule::album(&smart.id))
        .unwrap();
    lib.set_collection_rules(
        &smart.id,
        &rule(json!({"combine":"any","rules":[
            {"field":"album","op":"is","value":other.id},
            {"field":"rating","op":"is","value":1}
        ]})),
    )
    .unwrap();
    assert_eq!(
        names(lib.collection_paths(&other.id).unwrap()),
        ["scan.jpg"]
    );

    lib.rename_collection(&smart.id, "Renamed").unwrap();
    lib.move_collection(&smart.id, None, 0).unwrap();
    drop(lib);
    let lib = Library::open(&d.path().join("Job")).unwrap();
    let reopened = lib.collections().unwrap();
    assert_eq!(reopened[0].name, "Renamed");
    lib.delete_collection(&group.id).unwrap();
    assert_eq!(lib.assets(None).unwrap().len(), 4);
}

#[test]
fn facets_list_values_with_their_counts_within_a_search() {
    let d = tempfile::tempdir().unwrap();
    let (lib, _) = library(d.path());
    let all = lib
        .facets(&Rule::everything(), rawtonic_catalog::query::FACETS)
        .unwrap();
    let pairs = |field: Field| -> Vec<(String, usize)> {
        all[&field]
            .iter()
            .map(|v| (v.value.clone(), v.count))
            .collect()
    };
    let p = |v: &str, n: usize| (v.to_string(), n);
    assert_eq!(
        pairs(Field::Camera),
        [p("ILCE-7RM4", 2), p("EOS R5", 1), p("", 1)]
    );
    assert_eq!(pairs(Field::FileType), [p("raw", 3), p("jpeg", 1)]);
    assert_eq!(
        pairs(Field::Keyword),
        [
            p("wedding", 2),
            p("Bride", 1),
            p("dance floor", 1),
            p("landscape", 1),
            p("", 1)
        ]
    );
    assert_eq!(
        pairs(Field::Iso),
        [p("100", 1), p("800", 1), p("3200", 1), p("", 1)]
    );
    assert_eq!(
        pairs(Field::Aperture),
        [p("1.4", 1), p("2.8", 1), p("4", 1), p("", 1)]
    );
    assert_eq!(
        pairs(Field::Flag),
        [p("unflagged", 2), p("picked", 1), p("rejected", 1)]
    );
    assert_eq!(
        pairs(Field::Rating),
        [p("0", 1), p("1", 1), p("3", 1), p("5", 1)]
    );
    assert_eq!(
        pairs(Field::CaptureDate),
        [p("2026-10-01", 2), p("2026-09-15", 1), p("", 1)]
    );
    // Within a search: the values of what it finds.
    let sony = lib
        .facets(
            &rule(json!({"field":"make","op":"is","value":"sony"})),
            &[Field::Lens],
        )
        .unwrap();
    assert_eq!(sony[&Field::Lens].len(), 2);
}

/// The Library's metadata browser (G35): each column counts within the
/// other filters (search text, rating, another column's choice), a
/// virtual copy is an item of its own, a photograph without capture facts
/// is listed under "" (Unknown), and the keyword column gives the same
/// counts whether it walks the keyword index or looks up the few matched
/// photographs' keywords.
#[test]
fn browser_columns_count_within_the_other_filters_copies_and_unknowns() {
    let d = tempfile::tempdir().unwrap();
    let (lib, ids) = library(d.path());
    // A copy of the 5-star wedding photograph, rated 4, keyword "Groom".
    lib.save_copy_state(
        &ids[0],
        "c0ffee",
        &json!({"rating":4,"tags":["user:wedding","user:Groom"],"adjustments":{}}),
    )
    .unwrap();
    let column = |rules: Value, field: Field| -> Vec<(String, usize)> {
        lib.facets(&rule(rules), &[field]).unwrap()[&field]
            .iter()
            .map(|v| (v.value.clone(), v.count))
            .collect()
    };
    let p = |v: &str, n: usize| (v.to_string(), n);
    let everything = json!({"combine":"all","rules":[]});
    // Days, newest first; the scan without capture facts is Unknown; the
    // copy counts on its photograph's day.
    assert_eq!(
        column(everything.clone(), Field::CaptureDate),
        [p("2026-10-01", 3), p("2026-09-15", 1), p("", 1)]
    );
    assert_eq!(
        column(everything.clone(), Field::Lens),
        [
            p("FE 24-70mm F2.8 GM", 2),
            p("FE 85mm F1.4 GM", 1),
            p("RF24-105mm F4 L IS USM", 1),
            p("", 1)
        ]
    );
    // Rating ≥ 4 (the filter bar) and the search box: the copy (4) and its
    // photograph (5) on one day, one camera; the copy's own keyword.
    let filtered = json!({"combine":"all","rules":[
        {"field":"rating","op":"ge","value":4},
        {"field":"text","op":"contains","value":"DSC"}
    ]});
    assert_eq!(
        column(filtered.clone(), Field::CaptureDate),
        [p("2026-10-01", 2)]
    );
    assert_eq!(column(filtered.clone(), Field::Camera), [p("ILCE-7RM4", 2)]);
    assert_eq!(
        column(filtered, Field::Keyword),
        [p("wedding", 2), p("Bride", 1), p("Groom", 1)]
    );
    // Another column's choice (a day) narrows this one; Unknown chosen
    // finds the scan.
    let day = json!({"field":"captureDate","op":"is","value":"2026-10-01"});
    assert_eq!(
        column(day.clone(), Field::Lens),
        [p("FE 24-70mm F2.8 GM", 2), p("FE 85mm F1.4 GM", 1)]
    );
    assert_eq!(
        column(json!({"field":"camera","op":"empty"}), Field::CaptureDate),
        [p("", 1)]
    );
    // The keyword column by its walk (everything: 4 photographs, a few
    // keywords) and by lookups (one photograph among many keywords).
    assert_eq!(
        column(everything.clone(), Field::Keyword),
        [
            p("wedding", 3),
            p("Bride", 1),
            p("dance floor", 1),
            p("Groom", 1),
            p("landscape", 1),
            p("", 1)
        ]
    );
    let many: Vec<String> = (0..40).map(|n| format!("user:tag {n:02}")).collect();
    lib.save_editor_state(&ids[2], &json!({"rating":0,"tags":many,"adjustments":{}}))
        .unwrap();
    let one = json!({"field":"lens","op":"is","value":"FE 85mm F1.4 GM"});
    assert_eq!(
        column(one, Field::Keyword),
        [p("dance floor", 1), p("wedding", 1)]
    );
    let all = column(everything, Field::Keyword);
    assert_eq!(all.len(), 4 + 40 + 1);
    assert_eq!(all[0], p("wedding", 3));
    assert_eq!(all.last(), Some(&p("", 1)));
}

#[test]
fn the_facts_pass_reads_each_photograph_once_and_keeps_newer_records() {
    let d = tempfile::tempdir().unwrap();
    let lib = Library::create(&d.path().join("Job"), "Job", Mode::Session).unwrap();
    let capture = lib.directory.join("Capture");
    for name in ["A.ARW", "B.ARW", "C.ARW"] {
        fs::write(capture.join(name), name).unwrap();
        lib.add_asset(&capture.join(name)).unwrap();
    }
    assert_eq!(lib.facts_backlog().unwrap(), 3);
    let reads = std::cell::Cell::new(0);
    // B cannot be read now: it is tried again by a later pass.
    let read = |path: &Path| {
        reads.set(reads.get() + 1);
        (!path.ends_with("B.ARW")).then(|| CaptureFacts {
            model: Some(format!(
                "Model of {}",
                path.file_name().unwrap().to_string_lossy()
            )),
            iso: Some(400),
            ..Default::default()
        })
    };
    assert_eq!(
        lib.fill_all_facts(&AtomicBool::new(false), &read).unwrap(),
        2
    );
    assert_eq!(reads.get(), 3);
    assert_eq!(lib.facts_backlog().unwrap(), 1);
    let a = lib.asset_at(&capture.join("A.ARW")).unwrap().unwrap();
    let (facts, read_once) = lib.facts(&a.id).unwrap().unwrap();
    assert!(read_once);
    assert_eq!(
        (facts.model.as_deref(), facts.iso),
        (Some("Model of A.ARW"), Some(400))
    );
    assert_eq!(
        found(
            &lib,
            json!({"field":"camera","op":"is","value":"model of a.arw"})
        ),
        ["A.ARW"]
    );
    // A second pass reads only B; a cancelled pass reads nothing.
    assert_eq!(
        lib.fill_all_facts(&AtomicBool::new(true), &read).unwrap(),
        0
    );
    assert_eq!(
        lib.fill_all_facts(&AtomicBool::new(false), &|_: &Path| Some(
            CaptureFacts::default()
        ))
        .unwrap(),
        1
    );
    assert_eq!(lib.facts_backlog().unwrap(), 0);
    // Odd values a damaged file gives are dropped.
    lib.record_facts(
        &a.id,
        &CaptureFacts {
            captured: Some("2026-13-45 99:00:00".into()),
            iso: Some(0),
            aperture: Some(f64::NAN),
            exposure: Some(-1.0),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        lib.facts(&a.id).unwrap().unwrap().0,
        CaptureFacts::default()
    );
}

#[test]
fn a_schema_10_library_gets_its_keywords_search_and_albums_migrated() {
    let d = tempfile::tempdir().unwrap();
    let (lib, ids) = library(d.path());
    let album = lib.create_collection("Kept", None).unwrap();
    lib.add_to_collection(&album.id, &ids[..2]).unwrap();
    drop(lib);
    let db = rusqlite::Connection::open(d.path().join("Job/session.sqlite")).unwrap();
    db.execute_batch(concat!(
        include_str!("undo_0017.sql"),
        include_str!("undo_0016.sql"),
        include_str!("undo_0015.sql"),
        include_str!("undo_0014.sql"),
        include_str!("undo_0013.sql"),
        include_str!("undo_0012.sql"),
        include_str!("undo_0011.sql")
    ))
    .unwrap();
    drop(db);
    let lib = Library::open(&d.path().join("Job")).unwrap();
    // Keywords and search text come along; capture facts are read again.
    assert_eq!(
        found(&lib, json!({"field":"keyword","op":"is","value":"wedding"})).len(),
        2
    );
    assert_eq!(
        found(&lib, json!({"field":"text","op":"contains","value":"0123"})),
        ["DSC00123.ARW"]
    );
    assert_eq!(lib.facts_backlog().unwrap(), 4);
    assert_eq!(
        names(lib.collection_paths(&album.id).unwrap()),
        ["DSC00123.ARW", "DSC00124.ARW"]
    );
    assert_eq!(lib.collections().unwrap()[0].count, 2);
    let db = rusqlite::Connection::open(d.path().join("Job/session.sqlite")).unwrap();
    let broken: Vec<String> = db
        .prepare("PRAGMA foreign_key_check")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert!(broken.is_empty(), "{broken:?}");
}

/// Schema 41 (FTSR1, G72): the text index's entries get keys. An upgraded
/// library's index holds the same text for the same photographs and finds
/// the same ones, its entries are keyed by their photograph's key, and
/// later changes and removals reach the right entry.
#[test]
fn a_schema_40_library_keeps_its_text_search_when_the_index_gets_keys() {
    let d = tempfile::tempdir().unwrap();
    let (lib, ids) = library(d.path());
    let extra = lib.directory.join("Capture/Day 2/DSC00125.ARW");
    fs::write(&extra, "DSC00125").unwrap();
    lib.add_asset(&extra).unwrap();
    let searches = [
        "0123", "dsc", "wedding", "sony", "gm", "day 2", "bride", "eos r5", "scan",
    ];
    let search_all = |lib: &Library| -> Vec<Vec<String>> {
        searches
            .iter()
            .map(|w| found(lib, json!({"field":"text","op":"contains","value":w})))
            .collect()
    };
    let found_before = search_all(&lib);
    drop(lib);
    let db_path = d.path().join("Job/session.sqlite");
    let entries = |db: &rusqlite::Connection| -> Vec<(String, String)> {
        db.prepare("SELECT asset_id, content FROM asset_search ORDER BY asset_id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    };
    let matches = |db: &rusqlite::Connection| -> Vec<Vec<String>> {
        searches
            .iter()
            .map(|w| {
                db.prepare(
                    "SELECT asset_id FROM asset_search WHERE asset_search MATCH ? ORDER BY asset_id",
                )
                .unwrap()
                .query_map([format!("\"{w}\"")], |r| r.get(0))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap()
            })
            .collect()
    };
    let db = rusqlite::Connection::open(&db_path).unwrap();
    db.execute_batch(include_str!("undo_0041.sql")).unwrap();
    let (entries_before, matches_before) = (entries(&db), matches(&db));
    assert_eq!(entries_before.len(), 5);
    drop(db);

    let lib = Library::open(&d.path().join("Job")).unwrap();
    assert_eq!(search_all(&lib), found_before);
    let db = rusqlite::Connection::open(&db_path).unwrap();
    let version: u32 = db
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, rawtonic_catalog::DB_SCHEMA_VERSION);
    assert_eq!(entries(&db), entries_before);
    assert_eq!(matches(&db), matches_before);
    let count = |sql: &str| -> i64 { db.query_row(sql, [], |r| r.get(0)).unwrap() };
    assert_eq!(count("SELECT count(*) FROM search_keys"), 5);
    assert_eq!(
        count(
            "SELECT count(*) FROM asset_search s JOIN search_keys k ON k.id = s.rowid \
             AND k.asset_id = s.asset_id JOIN assets a ON a.id = k.asset_id"
        ),
        5
    );

    // A changed camera replaces its photograph's entry, and only that one.
    lib.record_facts(
        &ids[2],
        &facts(
            "NIKON CORPORATION",
            "NIKON Z 8",
            "NIKKOR Z 24-70mm f/2.8 S",
            64,
            24.0,
            2.8,
            0.01,
            "2026-09-15 12:00:00",
        ),
    )
    .unwrap();
    assert_eq!(
        found(
            &lib,
            json!({"field":"text","op":"contains","value":"nikkor"})
        ),
        ["IMG_0001.CR3"]
    );
    assert!(
        found(
            &lib,
            json!({"field":"text","op":"contains","value":"eos r5"})
        )
        .is_empty()
    );
    assert_eq!(
        found(&lib, json!({"field":"text","op":"contains","value":"0124"})),
        ["DSC00124.ARW"]
    );
    // A removed photograph takes its entry and key with it; a new one gets
    // its own.
    assert_eq!(lib.forget_at(&extra).unwrap(), 1);
    assert!(
        found(
            &lib,
            json!({"field":"text","op":"contains","value":"00125"})
        )
        .is_empty()
    );
    assert_eq!(count("SELECT count(*) FROM search_keys"), 4);
    assert_eq!(count("SELECT count(*) FROM asset_search"), 4);
    let path = lib.directory.join("Capture/DSC00126.ARW");
    fs::write(&path, "DSC00126").unwrap();
    lib.add_asset(&path).unwrap();
    assert_eq!(
        found(
            &lib,
            json!({"field":"text","op":"contains","value":"00126"})
        ),
        ["DSC00126.ARW"]
    );
    assert_eq!(
        count(
            "SELECT count(*) FROM asset_search s JOIN search_keys k ON k.id = s.rowid \
             AND k.asset_id = s.asset_id"
        ),
        5
    );
}

/// Timing run by hand (`--ignored --nocapture`) in a library of `FTSR1_N`
/// photographs (default 50 000, empty files): the facts pass's write of
/// 2 000 photographs (no file read), then the schema 41 upgrade (the text
/// index written anew with keys) of the library taken back to schema 40.
/// What it does not time: file reads, a library on a slow or network volume.
#[test]
#[ignore = "timing run by hand: FTSR1_N"]
fn timing_of_facts_writes_and_the_schema_41_upgrade() {
    let count: usize = std::env::var("FTSR1_N")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(50_000);
    let d = tempfile::tempdir().unwrap();
    let lib = Library::create(&d.path().join("Job"), "Job", Mode::Session).unwrap();
    let capture = lib.directory.join("Capture/Day 1");
    fs::create_dir_all(&capture).unwrap();
    for n in 0..count {
        let path = capture.join(format!("DSC{n:06}.ARW"));
        fs::write(&path, "").unwrap();
        let id = lib.add_asset(&path).unwrap().id;
        lib.record_facts(
            &id,
            &facts(
                "SONY",
                "ILCE-7RM4",
                "FE 24-70mm F2.8 GM",
                100,
                24.0,
                2.8,
                0.004,
                "2026-10-01 10:00:00",
            ),
        )
        .unwrap();
    }
    // The facts pass's write alone (no file read): 2 000 photographs spread
    // over the library get other facts, one write each.
    let ids: Vec<String> = (0..count)
        .step_by((count / 2_000).max(1))
        .map(|n| {
            lib.asset_at(&capture.join(format!("DSC{n:06}.ARW")))
                .unwrap()
                .unwrap()
                .id
        })
        .collect();
    let t = std::time::Instant::now();
    for id in &ids {
        lib.record_facts(
            id,
            &facts(
                "SONY",
                "ILCE-7RM5",
                "FE 85mm F1.4 GM",
                200,
                85.0,
                1.4,
                0.002,
                "2026-10-01 11:00:00",
            ),
        )
        .unwrap();
    }
    println!(
        "FTSR1 record_facts in a library of {count}: {:.3} ms/photo ({} photos)",
        t.elapsed().as_secs_f64() * 1000.0 / ids.len() as f64,
        ids.len()
    );
    drop(lib);
    let db = rusqlite::Connection::open(d.path().join("Job/session.sqlite")).unwrap();
    db.execute_batch(include_str!("undo_0041.sql")).unwrap();
    drop(db);
    let t = std::time::Instant::now();
    let lib = Library::open(&d.path().join("Job")).unwrap();
    println!(
        "FTSR1 upgrade of {count} photographs from schema 40 to the newest (index entries rebuilt; the later schemas' indexes were already present): {:?}",
        t.elapsed()
    );
    assert_eq!(
        found(
            &lib,
            json!({"field":"text","op":"contains","value":"000123"})
        ),
        ["DSC000123.ARW"]
    );
}

#[test]
fn a_none_group_keeps_photographs_without_the_value() {
    let d = tempfile::tempdir().unwrap();
    let (lib, _) = library(d.path());
    // scan.jpg has no ISO, no capture date and no lens: none of these rules
    // holds for it.
    assert_eq!(
        found(
            &lib,
            json!({"combine":"none","rules":[{"field":"iso","op":"ge","value":800}]})
        ),
        ["DSC00123.ARW", "scan.jpg"]
    );
    assert_eq!(
        found(
            &lib,
            json!({"combine":"none","rules":[{"field":"captureDate","op":"lt","value":"2026-10-01"}]})
        ),
        ["DSC00123.ARW", "DSC00124.ARW", "scan.jpg"]
    );
    assert_eq!(
        found(
            &lib,
            json!({"combine":"none","rules":[{"field":"lens","op":"startsWith","value":"FE"}]})
        ),
        ["IMG_0001.CR3", "scan.jpg"]
    );
}

#[test]
fn case_is_folded_beyond_ascii_whichever_way_a_word_is_found() {
    let d = tempfile::tempdir().unwrap();
    let lib = Library::create(&d.path().join("Job"), "Job", Mode::Session).unwrap();
    let capture = lib.directory.join("Capture");
    for name in [
        "École 1.jpg",
        "École 2.jpg",
        "Hafen.jpg",
        "ΟΣΟΣ 1.jpg",
        "οσος 2.jpg",
    ] {
        fs::write(capture.join(name), name).unwrap();
        lib.add_asset(&capture.join(name)).unwrap();
    }
    let search = |lib: &Library, text: &str| {
        found(lib, json!({"field":"text","op":"contains","value":text}))
    };
    // "éco": two of five photographs (through the index) …
    assert_eq!(search(&lib, "éco"), ["École 1.jpg", "École 2.jpg"]);
    // Greek: the final sigma folds the same in both ways a word is found.
    assert_eq!(search(&lib, "οσος"), ["ΟΣΟΣ 1.jpg", "οσος 2.jpg"]);
    for gone in ["Hafen.jpg", "École 1.jpg"] {
        lib.forget_at(&capture.join(gone)).unwrap();
    }
    // … and of three, most hold "οσος": checked row by row, same result.
    assert_eq!(search(&lib, "ΟΣΟΣ"), ["ΟΣΟΣ 1.jpg", "οσος 2.jpg"]);
    assert_eq!(search(&lib, "οσοσ"), Vec::<String>::new());
    fs::write(capture.join("Hafen.jpg"), "Hafen.jpg").unwrap();
    lib.add_asset(&capture.join("Hafen.jpg")).unwrap();
    fs::write(capture.join("École 1.jpg"), "École 1.jpg").unwrap();
    lib.add_asset(&capture.join("École 1.jpg")).unwrap();
    // "éco": two of five again; with the Greek ones gone, two of three.
    for gone in ["ΟΣΟΣ 1.jpg", "οσος 2.jpg"] {
        lib.forget_at(&capture.join(gone)).unwrap();
    }
    assert_eq!(search(&lib, "éco"), ["École 1.jpg", "École 2.jpg"]);
    assert_eq!(search(&lib, "ÉC"), ["École 1.jpg", "École 2.jpg"]);
    assert_eq!(
        found(
            &lib,
            json!({"field":"filename","op":"startsWith","value":"écol"})
        )
        .len(),
        2
    );
    // … and the same once they are few (through the index).
    for i in 0..6 {
        let name = format!("Other {i}.jpg");
        fs::write(capture.join(&name), &name).unwrap();
        lib.add_asset(&capture.join(&name)).unwrap();
    }
    assert_eq!(search(&lib, "éco"), ["École 1.jpg", "École 2.jpg"]);
    let id = lib
        .asset_at(&capture.join("Hafen.jpg"))
        .unwrap()
        .unwrap()
        .id;
    let mut meta = lib.metadata(&id).unwrap();
    meta.keywords = vec!["Ärger".into()];
    lib.set_metadata(&id, &meta).unwrap();
    assert_eq!(
        found(&lib, json!({"field":"keyword","op":"is","value":"ärger"})),
        ["Hafen.jpg"]
    );
}

#[test]
fn a_smart_album_of_a_folder_moves_with_its_session() {
    let d = tempfile::tempdir().unwrap();
    let (lib, _) = library(d.path());
    // The folder as the filter sends it: joined natively, as a folder path
    // arrives (`Capture\Day 2` on Windows).
    let day2 = lib.directory.join("Capture").join("Day 2");
    let rules = rule(json!({"field":"folder","op":"is","value":day2.to_string_lossy()}));
    let smart = lib.create_smart_collection("Day 2", None, &rules).unwrap();
    assert_eq!(smart.count, 1);
    // Kept relative to the library, in the stored form (never a native
    // separator: the rule is read back with `directory.join`), and a folder
    // outside it stays absolute.
    let kept = lib
        .collections()
        .unwrap()
        .into_iter()
        .find(|c| c.id == smart.id)
        .unwrap();
    assert_eq!(
        kept.rules,
        Some(rule(
            json!({"field":"folder","op":"is","value":"Capture/Day 2"})
        ))
    );
    let outside = d.path().join("elsewhere").to_string_lossy().into_owned();
    lib.set_collection_rules(
        &smart.id,
        &rule(json!({"combine":"any","rules":[
            {"field":"folder","op":"contains","value":outside},
            {"field":"folder","op":"is","value":day2.to_string_lossy()}
        ]})),
    )
    .unwrap();
    drop(lib);
    let moved = d.path().join("Moved");
    fs::rename(d.path().join("Job"), &moved).unwrap();
    let lib = Library::open(&moved).unwrap();
    assert_eq!(
        names(lib.collection_paths(&smart.id).unwrap()),
        ["scan.jpg"]
    );
    let kept = lib
        .collections()
        .unwrap()
        .into_iter()
        .find(|c| c.id == smart.id)
        .unwrap();
    assert_eq!(
        kept.rules,
        Some(rule(json!({"combine":"any","rules":[
            {"field":"folder","op":"contains","value":outside},
            {"field":"folder","op":"is","value":"Capture/Day 2"}
        ]})))
    );
}

#[test]
fn a_folder_above_the_library_holds_its_photographs_with_subfolders() {
    let d = tempfile::tempdir().unwrap();
    let (lib, _) = library(d.path());
    let above = d.path().canonical().unwrap().to_string_lossy().into_owned();
    assert_eq!(
        found(
            &lib,
            json!({"field":"folder","op":"contains","value":above})
        )
        .len(),
        4
    );
    assert!(
        found(
            &lib,
            json!({"field":"folder","op":"notContains","value":above})
        )
        .is_empty()
    );
    // Directly in it: none (they are in the library's folders).
    assert!(found(&lib, json!({"field":"folder","op":"is","value":above})).is_empty());
}

#[test]
fn the_library_folder_itself_is_a_folder_rule_that_moves_with_it() {
    let d = tempfile::tempdir().unwrap();
    let (lib, ids) = library(d.path());
    let root = lib.directory.to_string_lossy().into_owned();
    let rules = rule(json!({"field":"folder","op":"contains","value":root}));
    let smart = lib
        .create_smart_collection("Everything", None, &rules)
        .unwrap();
    assert_eq!(smart.count, 4);
    assert_eq!(
        smart.rules,
        Some(rule(json!({"field":"folder","op":"contains","value":"."})))
    );
    // Photographs are not taken out of a smart album by hand.
    assert!(lib.remove_from_collection(&smart.id, &ids[..1]).is_err());
    drop(lib);
    fs::rename(d.path().join("Job"), d.path().join("Moved")).unwrap();
    let lib = Library::open(&d.path().join("Moved")).unwrap();
    assert_eq!(lib.collection_paths(&smart.id).unwrap().len(), 4);
}

#[test]
fn a_keyword_in_two_spellings_counts_its_photograph_once() {
    let d = tempfile::tempdir().unwrap();
    let (lib, ids) = library(d.path());
    let mut meta = lib.metadata(&ids[2]).unwrap();
    meta.keywords = vec!["Ärger".into(), "ärger".into()];
    lib.set_metadata(&ids[2], &meta).unwrap();
    let facets = lib.facets(&Rule::everything(), &[Field::Keyword]).unwrap();
    let arger: Vec<_> = facets[&Field::Keyword]
        .iter()
        .filter(|v| v.value.to_lowercase() == "ärger")
        .map(|v| v.count)
        .collect();
    assert_eq!(arger, [1]);
}

#[test]
fn camera_spellings_differing_in_case_are_one_value() {
    let d = tempfile::tempdir().unwrap();
    let (lib, ids) = library(d.path());
    lib.record_facts(
        &ids[3],
        &CaptureFacts {
            model: Some("ilce-7rm4".into()),
            ..Default::default()
        },
    )
    .unwrap();
    let facets = lib.facets(&Rule::everything(), &[Field::Camera]).unwrap();
    let cameras: Vec<_> = facets[&Field::Camera]
        .iter()
        .map(|v| (v.value.as_str(), v.count))
        .collect();
    // As many as choosing it finds.
    assert_eq!(cameras, [("ILCE-7RM4", 3), ("EOS R5", 1)]);
    assert_eq!(
        found(
            &lib,
            json!({"field":"camera","op":"is","value":"ILCE-7RM4"})
        )
        .len(),
        3
    );
}

#[test]
fn a_listed_focal_length_or_aperture_selects_what_it_counts() {
    let d = tempfile::tempdir().unwrap();
    let (lib, ids) = library(d.path());
    for (id, focal, aperture) in [(&ids[0], 50.0, 2.85), (&ids[1], 50.5, 2.75)] {
        lib.record_facts(
            id,
            &CaptureFacts {
                focal_length: Some(focal),
                aperture: Some(aperture),
                ..Default::default()
            },
        )
        .unwrap();
    }
    let facets = lib
        .facets(&Rule::everything(), &[Field::FocalLength, Field::Aperture])
        .unwrap();
    for field in [Field::FocalLength, Field::Aperture] {
        for listed in &facets[&field] {
            if listed.value.is_empty() {
                continue;
            }
            let name = if field == Field::FocalLength {
                "focalLength"
            } else {
                "aperture"
            };
            let value: f64 = listed.value.parse().unwrap();
            assert_eq!(
                found(&lib, json!({"field":name,"op":"is","value":value})).len(),
                listed.count,
                "{field:?} {}",
                listed.value
            );
        }
    }
    assert_eq!(
        found(&lib, json!({"field":"focalLength","op":"is","value":50})),
        ["DSC00123.ARW"]
    );
    // Typed values compare with the stored ones.
    assert_eq!(
        found(&lib, json!({"field":"focalLength","op":"is","value":50.5})),
        ["DSC00124.ARW"]
    );
    assert!(
        !found(&lib, json!({"field":"focalLength","op":"gt","value":50.5}))
            .contains(&"DSC00124.ARW".to_string())
    );
    assert_eq!(
        found(&lib, json!({"field":"aperture","op":"is","value":2.85})),
        ["DSC00123.ARW"]
    );
    assert!(
        !found(&lib, json!({"field":"aperture","op":"isNot","value":2.85}))
            .contains(&"DSC00123.ARW".to_string())
    );
}

#[test]
fn the_focal_length_list_counts_whole_millimetres_in_order() {
    let d = tempfile::tempdir().unwrap();
    let lib = Library::create(&d.path().join("Job"), "Job", Mode::Session).unwrap();
    let capture = lib.directory.join("Capture");
    fs::create_dir_all(&capture).unwrap();
    // A zoom and a prime at the same focal length are one value (as in
    // Lightroom's and Capture One's lists): the photograph is listed once.
    let shots: [(&str, Option<f64>); 12] = [
        ("zoom24.ARW", Some(24.0)),
        ("zoom69.ARW", Some(68.7)),
        ("prime50.ARW", Some(50.0)),
        ("zoom50.ARW", Some(50.0)),
        ("prime50jitter.ARW", Some(50.3)),
        ("zoom49.6.ARW", Some(49.6)),
        ("prime85.ARW", Some(85.0)),
        ("zoom105.ARW", Some(105.0)),
        ("phone4.ARW", Some(4.3)),
        // No focal length read, and values no lens has: all unknown.
        ("nofocal.HEIC", None),
        ("zero.ARW", Some(0.0)),
        ("negative.ARW", Some(-5.0)),
    ];
    for (name, focal) in shots {
        let path = capture.join(name);
        fs::write(&path, name.as_bytes()).unwrap();
        let id = lib.add_asset(&path).unwrap().id;
        lib.record_facts(
            &id,
            &CaptureFacts {
                focal_length: focal,
                ..Default::default()
            },
        )
        .unwrap();
    }
    let facets = lib
        .facets(&Rule::everything(), &[Field::FocalLength])
        .unwrap();
    let listed: Vec<(&str, usize)> = facets[&Field::FocalLength]
        .iter()
        .map(|v| (v.value.as_str(), v.count))
        .collect();
    // Whole millimetres as photographers read them, numbers ascending,
    // the photographs without one last; each counts what choosing it finds.
    assert_eq!(
        listed,
        [
            ("4", 1),
            ("24", 1),
            ("50", 4),
            ("69", 1),
            ("85", 1),
            ("105", 1),
            ("", 3)
        ]
    );
    for (value, count) in &listed {
        let rule = if value.is_empty() {
            json!({"field":"focalLength","op":"empty","value":null})
        } else {
            json!({"field":"focalLength","op":"is","value":value.parse::<f64>().unwrap()})
        };
        assert_eq!(found(&lib, rule).len(), *count, "focal length {value:?}");
    }
    assert_eq!(
        found(&lib, json!({"field":"focalLength","op":"is","value":50})),
        [
            "prime50.ARW",
            "prime50jitter.ARW",
            "zoom49.6.ARW",
            "zoom50.ARW"
        ]
    );
}

#[test]
fn details_are_the_searchable_text_without_keywords() {
    let d = tempfile::tempdir().unwrap();
    let (lib, ids) = library(d.path());
    let mut meta = lib.metadata(&ids[0]).unwrap();
    meta.title = "Ceremony".into();
    meta.iptc.insert("city".into(), "Ascona".into());
    lib.set_metadata(&ids[0], &meta).unwrap();
    let details = |text: &str| {
        found(
            &lib,
            json!({"field":"details","op":"contains","value":text}),
        )
    };
    assert_eq!(details("ceremony ascona"), ["DSC00123.ARW"]);
    assert_eq!(details("sony 0123"), ["DSC00123.ARW"]);
    // Its keyword "wedding" is no detail (the text search finds it).
    assert!(details("wedding").is_empty());
    assert_eq!(
        found(
            &lib,
            json!({"field":"text","op":"contains","value":"wedding ceremony"})
        ),
        ["DSC00123.ARW"]
    );
}

#[test]
fn smart_albums_naming_their_own_group_stay_small() {
    let d = tempfile::tempdir().unwrap();
    let (lib, _) = library(d.path());
    let group = lib
        .create_collection_of_kind("G", None, rawtonic_catalog::GROUP)
        .unwrap();
    let rules = rule(json!({"field":"album","op":"is","value":group.id}));
    for i in 0..8 {
        lib.create_smart_collection(&format!("S{i}"), Some(&group.id), &rules)
            .unwrap();
    }
    let started = std::time::Instant::now();
    let albums = lib.collections().unwrap();
    assert!(albums.iter().all(|a| a.count == 0));
    assert!(found(&lib, json!({"field":"album","op":"is","value":group.id})).is_empty());
    assert!(started.elapsed() < std::time::Duration::from_secs(2));
}

#[test]
fn keywords_with_spaces_around_them_are_listed_as_they_select() {
    let d = tempfile::tempdir().unwrap();
    let (lib, ids) = library(d.path());
    let mut meta = lib.metadata(&ids[3]).unwrap();
    meta.keywords = vec!["\t harbour\u{a0}".into()];
    lib.set_metadata(&ids[3], &meta).unwrap();
    let facets = lib.facets(&Rule::everything(), &[Field::Keyword]).unwrap();
    let listed = facets[&Field::Keyword]
        .iter()
        .find(|v| v.value.contains("harbour"))
        .unwrap();
    assert_eq!((listed.value.as_str(), listed.count), ("harbour", 1));
    assert_eq!(
        found(
            &lib,
            json!({"field":"keyword","op":"is","value":listed.value})
        ),
        ["scan.jpg"]
    );
}

/// Unix only by nature: Windows drops a trailing space from a name given in
/// the plain form the library uses (`Day ` is `Day`).
#[cfg(not(windows))]
#[test]
fn folder_names_are_taken_verbatim() {
    let d = tempfile::tempdir().unwrap();
    let lib = Library::create(&d.path().join("Job"), "Job", Mode::Session).unwrap();
    let capture = lib.directory.join("Capture");
    for folder in ["Day", "Day "] {
        fs::create_dir_all(capture.join(folder)).unwrap();
        let photo = capture.join(folder).join(format!("{}.jpg", folder.len()));
        fs::write(&photo, folder).unwrap();
        lib.add_asset(&photo).unwrap();
    }
    let in_folder = |name: &str| {
        let path = capture.join(name).to_string_lossy().into_owned();
        found(&lib, json!({"field":"folder","op":"is","value":path}))
    };
    assert_eq!(in_folder("Day"), ["3.jpg"]);
    assert_eq!(in_folder("Day "), ["4.jpg"]);
}

/// The rating the camera wrote into a file becomes the photograph's while
/// nobody has set its metadata, and never replaces a rating anyone gave,
/// a sidecar's or one set before the file was read.
#[test]
fn the_camera_rating_is_taken_only_while_nobody_set_the_metadata() {
    let d = tempfile::tempdir().unwrap();
    let lib = Library::create(&d.path().join("Job"), "Job", Mode::Session).unwrap();
    let capture = lib.directory.join("Capture");
    for name in ["A.RW2", "B.RW2", "C.RW2", "D.RW2"] {
        fs::write(capture.join(name), name).unwrap();
    }
    // C has an XMP sidecar with no rating: what the photographer kept.
    fs::write(
        capture.join("C.xmp"),
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:subject><rdf:Bag><rdf:li>pier</rdf:li></rdf:Bag></dc:subject></rdf:Description></rdf:RDF></x:xmpmeta>"#,
    )
    .unwrap();
    let id = |name: &str| {
        let path = capture.join(name);
        let planned = lib
            .plan_add(
                &path,
                rawtonic_catalog::Contents::read_sidecars(&path).unwrap(),
            )
            .unwrap();
        lib.insert_planned(vec![planned]).unwrap().remove(0).0
    };
    let (a, b, c, dd) = (id("A.RW2"), id("B.RW2"), id("C.RW2"), id("D.RW2"));
    // B was rated 1 and D rated, then set back to none, before the pass.
    for (asset, rating) in [(&b, 1), (&dd, 2), (&dd, 0)] {
        let mut meta = lib.metadata(asset).unwrap();
        meta.rating = rating;
        lib.set_metadata(asset, &meta).unwrap();
    }
    let camera = |_: &Path| {
        Some(CaptureFacts {
            model: Some("DC-S5M2".into()),
            camera_rating: Some(3),
            ..Default::default()
        })
    };
    assert_eq!(
        lib.fill_all_facts(&AtomicBool::new(false), &camera)
            .unwrap(),
        4
    );
    let rating = |asset: &str| lib.asset(asset).unwrap().rating;
    assert_eq!(
        [rating(&a), rating(&b), rating(&c), rating(&dd)],
        [3, 1, 0, 0]
    );
    assert_eq!(lib.metadata(&a).unwrap().rating, 3);
    assert_eq!(
        found(&lib, json!({"field":"rating","op":"ge","value":3})),
        ["A.RW2"]
    );
    // Facts recorded again (an ingest's) do not replace a later rating.
    let mut meta = lib.metadata(&a).unwrap();
    meta.rating = 5;
    lib.set_metadata(&a, &meta).unwrap();
    lib.record_facts(&a, &camera(Path::new("A.RW2")).unwrap())
        .unwrap();
    assert_eq!(rating(&a), 5);
}

/// A library read before the reader found larger CR3s' metadata, late
/// TIFF IFDs and the camera's rating reads again the photographs that may
/// gain from it: those read without a capture date, whatever their
/// metadata (a partly read file someone rated), and those whose metadata
/// nobody set.
#[test]
fn a_schema_12_library_reads_undated_and_unrated_facts_again() {
    let d = tempfile::tempdir().unwrap();
    let lib = Library::create(&d.path().join("Job"), "Job", Mode::Session).unwrap();
    let capture = lib.directory.join("Capture");
    let mut ids = Vec::new();
    for name in ["Empty.CR3", "Read.ARW", "Rated.ARW", "Partial.TIF"] {
        fs::write(capture.join(name), name).unwrap();
        ids.push(lib.add_asset(&capture.join(name)).unwrap().id);
    }
    lib.record_facts(&ids[0], &CaptureFacts::default()).unwrap();
    for (id, captured) in [
        (&ids[1], Some("2024-05-01 10:00:00")),
        (&ids[2], Some("2024-05-01 10:00:00")),
        (&ids[3], None),
    ] {
        lib.record_facts(
            id,
            &CaptureFacts {
                captured: captured.map(Into::into),
                model: Some("ILCE-7M4".into()),
                ..Default::default()
            },
        )
        .unwrap();
    }
    for id in &ids[2..] {
        let mut meta = lib.metadata(id).unwrap();
        meta.rating = 2;
        lib.set_metadata(id, &meta).unwrap();
    }
    assert_eq!(lib.facts_backlog().unwrap(), 0);
    drop(lib);
    let db = rusqlite::Connection::open(d.path().join("Job/session.sqlite")).unwrap();
    db.execute_batch(concat!(
        include_str!("undo_0017.sql"),
        include_str!("undo_0016.sql"),
        include_str!("undo_0015.sql"),
        include_str!("undo_0014.sql"),
        include_str!("undo_0013.sql")
    ))
    .unwrap();
    drop(db);
    let lib = Library::open(&d.path().join("Job")).unwrap();
    // The empty one, the one nobody rated and the rated undated one
    // (schemas 13, 14); the rated one with its date too since schema 22
    // reads every dated photograph again for its bracket and burst facts.
    assert_eq!(lib.facts_backlog().unwrap(), 4);
    let read = |i: usize| lib.facts(&ids[i]).unwrap().unwrap().1;
    assert_eq!(
        [read(0), read(1), read(2), read(3)],
        [false, false, false, false]
    );
    // Read again, the rated one keeps its rating.
    lib.fill_all_facts(&AtomicBool::new(false), &|_: &Path| {
        Some(CaptureFacts {
            captured: Some("2024-05-02 11:00:00".into()),
            iso: Some(800),
            camera_rating: Some(4),
            ..Default::default()
        })
    })
    .unwrap();
    assert_eq!(lib.asset(&ids[3]).unwrap().rating, 2);
    assert_eq!(lib.facts(&ids[3]).unwrap().unwrap().0.iso, Some(800));
}

/// A schema 13 library (read before the reader followed TIFF-based files'
/// late IFDs) reads its undated photographs again, also those someone
/// rated or whose camera rating it took, and only those; their ratings
/// stay.
#[test]
fn a_schema_13_library_reads_undated_facts_again() {
    let d = tempfile::tempdir().unwrap();
    let lib = Library::create(&d.path().join("Job"), "Job", Mode::Session).unwrap();
    let capture = lib.directory.join("Capture");
    let mut ids = Vec::new();
    for name in ["Merged.dng", "Dated.dng", "Rated.dng", "Scan.png"] {
        fs::write(capture.join(name), name).unwrap();
        ids.push(lib.add_asset(&capture.join(name)).unwrap().id);
    }
    for (id, captured) in [
        (&ids[0], None),
        (&ids[1], Some("2024-05-01 10:00:00")),
        (&ids[2], None),
        (&ids[3], None),
    ] {
        lib.record_facts(
            id,
            &CaptureFacts {
                captured: captured.map(Into::into),
                ..Default::default()
            },
        )
        .unwrap();
    }
    let mut meta = lib.metadata(&ids[2]).unwrap();
    meta.rating = 3;
    lib.set_metadata(&ids[2], &meta).unwrap();
    assert_eq!(lib.facts_backlog().unwrap(), 0);
    drop(lib);
    let db = rusqlite::Connection::open(d.path().join("Job/session.sqlite")).unwrap();
    db.execute_batch(concat!(
        include_str!("undo_0017.sql"),
        include_str!("undo_0016.sql"),
        include_str!("undo_0015.sql"),
        include_str!("undo_0014.sql")
    ))
    .unwrap();
    drop(db);
    // Schema 14 alone: only the undated ones.
    let db = rusqlite::Connection::open(d.path().join("Job/session.sqlite")).unwrap();
    db.execute_batch(include_str!("../migrations/0014.sql"))
        .unwrap();
    let unread: Vec<String> = db
        .prepare("SELECT id FROM assets WHERE facts_read=0 ORDER BY rowid")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(unread, [ids[0].clone(), ids[2].clone(), ids[3].clone()]);
    db.execute_batch("PRAGMA user_version=13").unwrap();
    drop(db);
    // Schema 17 then reads every DNG and PNG again (for a digital source
    // type), so all four are read.
    let lib = Library::open(&d.path().join("Job")).unwrap();
    assert_eq!(lib.facts_backlog().unwrap(), 4);
    lib.fill_all_facts(&AtomicBool::new(false), &|path: &Path| {
        Some(CaptureFacts {
            captured: path
                .to_string_lossy()
                .ends_with(".dng")
                .then(|| "2024-07-14 06:15:30".into()),
            iso: Some(200),
            ..Default::default()
        })
    })
    .unwrap();
    assert_eq!(lib.facts_backlog().unwrap(), 0);
    let facts = lib.facts(&ids[0]).unwrap().unwrap().0;
    assert_eq!(
        (facts.captured.as_deref(), facts.iso),
        (Some("2024-07-14 06:15:30"), Some(200))
    );
    assert_eq!(lib.asset(&ids[2]).unwrap().rating, 3);
    // Read again and still undated, it is not read once more.
    drop(lib);
    let lib = Library::open(&d.path().join("Job")).unwrap();
    assert_eq!(lib.facts_backlog().unwrap(), 0);
}

/// A metadata writer that reads a photograph's metadata, changes its label
/// and writes it back takes turns with the pass: the camera's rating is not
/// taken between its read and its write (which would put back the rating it
/// read), so what the pass announces is what the catalog holds.
#[test]
fn the_camera_rating_waits_for_a_metadata_write_in_progress() {
    static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let d = tempfile::tempdir().unwrap();
    let lib = Library::create(&d.path().join("Job"), "Job", Mode::Session).unwrap();
    let photo = lib.directory.join("Capture/A.RW2");
    fs::write(&photo, "A").unwrap();
    let id = lib.add_asset(&photo).unwrap().id;
    let (has_read, read) = std::sync::mpsc::channel();
    let writer = {
        let (directory, id) = (lib.directory.clone(), id.clone());
        std::thread::spawn(move || {
            let lib = Library::open(&directory).unwrap();
            let _turn = TURN.lock().unwrap();
            let mut meta = lib.metadata(&id).unwrap();
            has_read.send(()).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(200));
            meta.label = "red".into();
            lib.set_metadata(&id, &meta).unwrap();
        })
    };
    read.recv().unwrap();
    let camera = |_: &Path| {
        Some(CaptureFacts {
            camera_rating: Some(3),
            ..Default::default()
        })
    };
    let (_, recorded, rated) = lib
        .fill_facts(
            &mut 0,
            16,
            std::time::Duration::ZERO,
            &AtomicBool::new(false),
            &camera,
            &|| TURN.lock().unwrap(),
        )
        .unwrap();
    writer.join().unwrap();
    assert_eq!(recorded, 1);
    // Labelled first, the photograph is no longer untouched.
    let meta = lib.metadata(&id).unwrap();
    assert_eq!((meta.rating, meta.label.as_str()), (0, "red"));
    assert!(rated.is_empty(), "announced {rated:?}, the catalog holds 0");
}

/// A photograph whose only metadata is its camera's rating is still
/// untouched: an XMP sidecar that appears later (written by another
/// program) is adopted over the camera's rating.
#[test]
fn a_sidecar_found_after_the_camera_rating_is_adopted() {
    let d = tempfile::tempdir().unwrap();
    let lib = Library::create(&d.path().join("Job"), "Job", Mode::Session).unwrap();
    let photo = lib.directory.join("Capture/E.RW2");
    fs::write(&photo, "E").unwrap();
    let id = lib.add_asset(&photo).unwrap().id;
    let camera = |_: &Path| {
        Some(CaptureFacts {
            camera_rating: Some(3),
            ..Default::default()
        })
    };
    lib.fill_all_facts(&AtomicBool::new(false), &camera)
        .unwrap();
    assert_eq!(lib.asset(&id).unwrap().rating, 3);
    assert!(lib.is_untouched(&id).unwrap());
    fs::write(
        photo.with_extension("xmp"),
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmp:Rating="2"/></rdf:RDF></x:xmpmeta>"#,
    )
    .unwrap();
    let contents = rawtonic_catalog::Contents::read_sidecars(&photo).unwrap();
    assert!(lib.adopt_contents(&id, &contents).unwrap());
    assert_eq!(lib.asset(&id).unwrap().rating, 2);
    // Adopted metadata is the library's: no longer untouched.
    assert!(!lib.is_untouched(&id).unwrap());

    // A pick flag set after the camera's rating is the user's: a sidecar
    // found later does not replace it.
    let photo = lib.directory.join("Capture/F.RW2");
    fs::write(&photo, "F").unwrap();
    let id = lib.add_asset(&photo).unwrap().id;
    lib.fill_all_facts(&AtomicBool::new(false), &camera)
        .unwrap();
    lib.set_flags(std::slice::from_ref(&id), 1).unwrap();
    assert!(!lib.is_untouched(&id).unwrap());
    fs::copy(capture_xmp(&lib, "E"), photo.with_extension("xmp")).unwrap();
    let contents = rawtonic_catalog::Contents::read_sidecars(&photo).unwrap();
    assert!(!lib.adopt_contents(&id, &contents).unwrap());
    assert_eq!(lib.asset(&id).unwrap().flag, 1);
}

fn capture_xmp(lib: &Library, stem: &str) -> PathBuf {
    lib.directory.join(format!("Capture/{stem}.xmp"))
}

/// A hierarchical keyword (`Animals|Dogs`) is found by its own path and by
/// each parent's (Lightroom's keyword list filter), level by level and
/// ignoring case; the value list counts each parent once per photograph.
#[test]
fn a_parent_keyword_finds_and_counts_the_photographs_under_it() {
    let d = tempfile::tempdir().unwrap();
    let (lib, ids) = library(d.path());
    for (i, keywords) in [
        (0, vec!["Animals|Dogs", "Animals|Cats"]),
        (1, vec!["animals|dogs|Beagle"]),
        (2, vec!["Animalsx", "places > asia"]),
    ] {
        let mut meta = lib.metadata(&ids[i]).unwrap();
        meta.keywords = keywords.into_iter().map(String::from).collect();
        lib.set_metadata(&ids[i], &meta).unwrap();
    }
    let is = |value: &str| found(&lib, json!({"field":"keyword","op":"is","value":value}));
    assert_eq!(is("Animals"), ["DSC00123.ARW", "DSC00124.ARW"]);
    assert_eq!(is("ANIMALS|Dogs"), ["DSC00123.ARW", "DSC00124.ARW"]);
    assert_eq!(is("Animals|Dogs|beagle"), ["DSC00124.ARW"]);
    assert_eq!(is("Dogs"), Vec::<String>::new());
    // A keyword written before hierarchies keeps selecting itself only.
    assert_eq!(is("places > asia"), ["IMG_0001.CR3"]);
    assert_eq!(is("places"), Vec::<String>::new());
    assert_eq!(
        found(
            &lib,
            json!({"field":"keyword","op":"isNot","value":"animals"})
        ),
        ["IMG_0001.CR3", "scan.jpg"]
    );
    // Text search finds a level anywhere in the path.
    assert_eq!(
        found(
            &lib,
            json!({"field":"text","op":"contains","value":"beagle"})
        ),
        ["DSC00124.ARW"]
    );
    let facets = lib.facets(&Rule::everything(), &[Field::Keyword]).unwrap();
    let count = |value: &str| {
        facets[&Field::Keyword]
            .iter()
            .filter(|v| v.value.to_lowercase() == value.to_lowercase())
            .map(|v| v.count)
            .collect::<Vec<_>>()
    };
    assert_eq!(count("animals"), [2]);
    assert_eq!(count("animals|dogs"), [2]);
    assert_eq!(count("animals|cats"), [1]);
    assert_eq!(count("animals|dogs|beagle"), [1]);
    assert_eq!(count("animalsx"), [1]);
    assert_eq!(count("places > asia"), [1]);
    // One spelling per value (the first in byte order, as before).
    let animals: Vec<&str> = facets[&Field::Keyword]
        .iter()
        .filter(|v| v.value.eq_ignore_ascii_case("animals"))
        .map(|v| v.value.as_str())
        .collect();
    assert_eq!(animals, ["Animals"]);
}

/// A virtual copy's own keywords (in its recorded state, not the keyword
/// index) are found for a library-wide rename, children included.
#[test]
fn copies_with_a_keyword_of_their_own_are_found() {
    let d = tempfile::tempdir().unwrap();
    let (lib, ids) = library(d.path());
    lib.save_copy_state(
        &ids[1],
        "a1b2c3",
        &json!({"tags":["user:Animals|Dogs","color:red"],"adjustments":{}}),
    )
    .unwrap();
    lib.save_copy_state(
        &ids[2],
        "d4e5f6",
        &json!({"tags":["user:Animalsx"],"adjustments":{}}),
    )
    .unwrap();
    let found = lib.copies_with_keyword("animals").unwrap();
    assert_eq!(found.len(), 1);
    assert!(found[0].0.ends_with("DSC00124.ARW"));
    assert_eq!(found[0].1, "a1b2c3");
    assert!(lib.copies_with_keyword("Animals|Cats").unwrap().is_empty());
}

/// Smart albums and searches list a virtual copy by its own rating, colour
/// label and keywords, as Lightroom evaluates them per copy (measured,
/// notes: benchmark-results/smr5-2026-11-24); what the copy shares with its
/// photograph (capture facts, file, folder, flag) selects both. Regular
/// albums hold photographs, so a copy is never in one.
#[test]
fn virtual_copies_are_found_by_their_own_rating_label_and_keywords() {
    let d = tempfile::tempdir().unwrap();
    let (lib, ids) = library(d.path());
    // The rejected, unrated, blue Canon photograph's copy: five stars,
    // purple, keyword People.
    lib.save_copy_state(
        &ids[2],
        "aaaaa1",
        &json!({"rating":5,"tags":["user:People","color:purple"],"adjustments":{}}),
    )
    .unwrap();
    // The five-star, red, picked wedding photograph's copy: two stars, no
    // label or keywords of its own.
    lib.save_copy_state(
        &ids[0],
        "bbbbb2",
        &json!({"rating":2,"tags":[],"adjustments":{}}),
    )
    .unwrap();
    let items = |value: Value| names(lib.search_items(&rule(value)).unwrap());
    assert_eq!(
        items(json!({"field":"rating","op":"ge","value":4})),
        ["DSC00123.ARW", "IMG_0001.CR3?vc=aaaaa1"]
    );
    assert_eq!(
        items(json!({"field":"rating","op":"is","value":2})),
        ["DSC00123.ARW?vc=bbbbb2"]
    );
    assert_eq!(
        items(json!({"field":"label","op":"is","value":["purple"]})),
        ["IMG_0001.CR3?vc=aaaaa1"]
    );
    assert_eq!(
        items(json!({"field":"label","op":"is","value":["red"]})),
        ["DSC00123.ARW"]
    );
    assert_eq!(
        items(json!({"field":"label","op":"empty"})),
        ["DSC00123.ARW?vc=bbbbb2", "DSC00124.ARW", "scan.jpg"]
    );
    assert_eq!(
        items(json!({"field":"keyword","op":"is","value":"people"})),
        ["IMG_0001.CR3?vc=aaaaa1"]
    );
    assert_eq!(
        items(json!({"field":"keyword","op":"is","value":"wedding"})),
        ["DSC00123.ARW", "DSC00124.ARW"]
    );
    assert_eq!(
        items(json!({"field":"keyword","op":"empty"})),
        ["DSC00123.ARW?vc=bbbbb2", "scan.jpg"]
    );
    assert_eq!(
        items(json!({"field":"text","op":"contains","value":"people"})),
        ["IMG_0001.CR3?vc=aaaaa1"]
    );
    assert_eq!(
        items(json!({"field":"text","op":"contains","value":"bride"})),
        ["DSC00123.ARW"]
    );
    // Shared with the photograph: capture facts, flag, file name.
    assert_eq!(
        items(json!({"field":"make","op":"words","value":"Canon"})),
        ["IMG_0001.CR3", "IMG_0001.CR3?vc=aaaaa1"]
    );
    assert_eq!(
        items(json!({"field":"flag","op":"is","value":["rejected"]})),
        ["IMG_0001.CR3", "IMG_0001.CR3?vc=aaaaa1"]
    );
    assert_eq!(
        items(json!({"combine":"all","rules":[
            {"field":"rating","op":"ge","value":3},
            {"field":"filename","op":"contains","value":"IMG"}]})),
        ["IMG_0001.CR3?vc=aaaaa1"]
    );
    // A regular album holds the photograph only; a smart album naming a
    // smart album lists the copies that one lists.
    let album = lib.create_collection("Picks", None).unwrap();
    lib.add_to_collection(&album.id, &ids[2..3]).unwrap();
    assert_eq!(
        names(lib.collection_item_paths(&album.id).unwrap()),
        ["IMG_0001.CR3"]
    );
    let best = lib
        .create_smart_collection(
            "Best",
            None,
            &rule(json!({"field":"rating","op":"ge","value":4})),
        )
        .unwrap();
    assert_eq!(best.count, 2);
    let nested = lib
        .create_smart_collection(
            "Best Canon",
            None,
            &rule(json!({"combine":"all","rules":[
                {"field":"album","op":"is","value":best.id},
                {"field":"camera","op":"words","value":"R5"}]})),
        )
        .unwrap();
    assert_eq!(
        names(lib.collection_item_paths(&nested.id).unwrap()),
        ["IMG_0001.CR3?vc=aaaaa1"]
    );
    let counts: Vec<(String, u32)> = lib
        .collections()
        .unwrap()
        .into_iter()
        .map(|c| (c.name, c.count))
        .collect();
    assert!(counts.contains(&("Best".into(), 2)), "{counts:?}");
    assert!(counts.contains(&("Best Canon".into(), 1)), "{counts:?}");
    // Photograph-only searches are unchanged.
    assert_eq!(
        found(&lib, json!({"field":"rating","op":"ge","value":4})),
        ["DSC00123.ARW"]
    );
}

/// A virtual copy is a library item of its own beyond rating, label and
/// keywords, as in Lightroom (notes: benchmark-results/smr5-2026-11-24,
/// smr6-2026-11-25): its own pick flag (a new copy starts with its
/// photograph's), membership of a regular album without its photograph,
/// Lightroom's copy status (`virtualCopy`), and the value lists count it.
#[test]
fn virtual_copies_have_their_own_flags_albums_status_and_counts() {
    let d = tempfile::tempdir().unwrap();
    let (lib, ids) = library(d.path());
    // Copies of the rejected Canon photograph and of the picked wedding one.
    lib.save_copy_state(
        &ids[2],
        "aaaaa1",
        &json!({"rating":5,"tags":["user:People"],"adjustments":{}}),
    )
    .unwrap();
    lib.save_copy_state(
        &ids[0],
        "bbbbb2",
        &json!({"rating":2,"tags":[],"adjustments":{}}),
    )
    .unwrap();
    let items = |value: Value| names(lib.search_items(&rule(value)).unwrap());
    let picked = || items(json!({"field":"flag","op":"is","value":["picked"]}));
    // Each copy starts with its photograph's flag.
    assert_eq!(picked(), ["DSC00123.ARW", "DSC00123.ARW?vc=bbbbb2"]);
    // Picking the rejected photograph's copy picks the copy only.
    let before = lib
        .set_item_flags(&[
            (ids[2].clone(), Some("aaaaa1".into()), 1),
            (ids[0].clone(), Some("bbbbb2".into()), 0),
        ])
        .unwrap();
    assert_eq!(
        before,
        [
            (ids[2].clone(), Some("aaaaa1".into()), -1),
            (ids[0].clone(), Some("bbbbb2".into()), 1)
        ]
    );
    assert_eq!(picked(), ["DSC00123.ARW", "IMG_0001.CR3?vc=aaaaa1"]);
    assert_eq!(
        items(json!({"field":"flag","op":"is","value":["rejected"]})),
        ["IMG_0001.CR3"]
    );
    assert_eq!(
        (
            lib.copy_flag(&ids[2], "aaaaa1").unwrap(),
            lib.metadata(&ids[2]).unwrap().flag
        ),
        (1, -1)
    );
    let flags = lib.flags().unwrap();
    let flag_of = |name: &str| {
        flags
            .iter()
            .find(|(path, _)| path.file_name().unwrap().to_string_lossy() == name)
            .map(|(_, flag)| *flag)
    };
    assert_eq!(flag_of("IMG_0001.CR3?vc=aaaaa1"), Some(1));
    assert_eq!(flag_of("IMG_0001.CR3"), Some(-1));
    assert_eq!(flag_of("DSC00123.ARW?vc=bbbbb2"), None);
    // A copy the library does not record changes nothing, nor do the others.
    assert!(
        lib.set_item_flags(&[
            (ids[1].clone(), None, 1),
            (ids[1].clone(), Some("ccccc3".into()), 1)
        ])
        .is_err()
    );
    assert_eq!(lib.metadata(&ids[1]).unwrap().flag, 0);
    // A regular album holds a copy without its photograph.
    let album = lib.create_collection("Selects", None).unwrap();
    lib.add_items_to_collection(
        &album.id,
        &[
            (ids[2].clone(), Some("aaaaa1".into())),
            (ids[1].clone(), None),
        ],
    )
    .unwrap();
    let members = || names(lib.collection_item_paths(&album.id).unwrap());
    let count = || {
        lib.collections()
            .unwrap()
            .into_iter()
            .find(|c| c.id == album.id)
            .unwrap()
            .count
    };
    assert_eq!(members(), ["DSC00124.ARW", "IMG_0001.CR3?vc=aaaaa1"]);
    assert_eq!(count(), 2);
    assert!(
        lib.add_items_to_collection(&album.id, &[(ids[1].clone(), Some("../x".into()))])
            .is_err()
    );
    // A smart album naming the album lists the same items.
    assert_eq!(
        items(json!({"field":"album","op":"is","value":album.id})),
        ["DSC00124.ARW", "IMG_0001.CR3?vc=aaaaa1"]
    );
    // Removing the photograph leaves the copy, and the reverse.
    lib.remove_items_from_collection(&album.id, &[(ids[2].clone(), None)])
        .unwrap();
    assert_eq!(members(), ["DSC00124.ARW", "IMG_0001.CR3?vc=aaaaa1"]);
    lib.remove_items_from_collection(&album.id, &[(ids[2].clone(), Some("aaaaa1".into()))])
        .unwrap();
    assert_eq!(members(), ["DSC00124.ARW"]);
    // A copy the library forgets (its sidecar in the Trash) is not
    // listed; recorded again (the Trash's Undo) it has its flag and albums.
    lib.add_items_to_collection(&album.id, &[(ids[2].clone(), Some("aaaaa1".into()))])
        .unwrap();
    assert!(lib.remove_copy(&ids[2], "aaaaa1").unwrap());
    assert_eq!((members(), count()), (vec!["DSC00124.ARW".to_string()], 1));
    assert!(!picked().contains(&"IMG_0001.CR3?vc=aaaaa1".to_string()));
    lib.save_copy_state(
        &ids[2],
        "aaaaa1",
        &json!({"rating":5,"tags":["user:People"],"adjustments":{}}),
    )
    .unwrap();
    assert_eq!(members(), ["DSC00124.ARW", "IMG_0001.CR3?vc=aaaaa1"]);
    assert_eq!((lib.copy_flag(&ids[2], "aaaaa1").unwrap(), count()), (1, 2));
    lib.remove_items_from_collection(&album.id, &[(ids[2].clone(), Some("aaaaa1".into()))])
        .unwrap();
    // Copy status: virtual copies only, or every photograph that is not one.
    assert_eq!(
        items(json!({"field":"virtualCopy","op":"is","value":true})),
        ["DSC00123.ARW?vc=bbbbb2", "IMG_0001.CR3?vc=aaaaa1"]
    );
    assert_eq!(
        items(json!({"field":"virtualCopy","op":"isNot","value":true})),
        ["DSC00123.ARW", "DSC00124.ARW", "IMG_0001.CR3", "scan.jpg"]
    );
    assert_eq!(
        items(json!({"combine":"all","rules":[
            {"field":"virtualCopy","op":"is","value":false},
            {"field":"rating","op":"ge","value":5}]})),
        ["DSC00123.ARW"]
    );
    // The value lists count copies as items of their own.
    let facets = lib
        .facets(
            &Rule::everything(),
            &[Field::Rating, Field::Camera, Field::Keyword],
        )
        .unwrap();
    let count_of = |field: Field, value: &str| {
        facets[&field]
            .iter()
            .find(|v| v.value == value)
            .map_or(0, |v| v.count)
    };
    assert_eq!(
        count_of(Field::Rating, "5"),
        2,
        "{:?}",
        facets[&Field::Rating]
    );
    assert_eq!(count_of(Field::Rating, "2"), 1);
    assert_eq!(
        count_of(Field::Camera, "ILCE-7RM4"),
        3,
        "{:?}",
        facets[&Field::Camera]
    );
    assert_eq!(
        count_of(Field::Keyword, "People"),
        1,
        "{:?}",
        facets[&Field::Keyword]
    );
    assert_eq!(count_of(Field::Keyword, "wedding"), 2);
    // The copy of the wedding photograph has no keywords of its own.
    assert_eq!(count_of(Field::Keyword, ""), 2);
    // Library and search count the same items.
    let total: usize = facets[&Field::Rating].iter().map(|v| v.count).sum();
    assert_eq!(total, lib.search_item_count(&Rule::everything()).unwrap());
}

/// A camera's RAW (whose decoder gives the catalogue's clean names) and its
/// JPEG (whose EXIF states what the camera writes) are one camera: one
/// value in the Camera and Make lists, one match for a camera rule (notes:
/// benchmark-results/smr5-2026-11-24). A library whose photographs were
/// named before gets the one names when it opens.
#[test]
fn a_bodys_raw_and_jpeg_are_one_camera() {
    let d = tempfile::tempdir().unwrap();
    let lib = Library::create(&d.path().join("Job"), "Job", Mode::Session).unwrap();
    let capture = lib.directory.join("Capture");
    fs::create_dir_all(&capture).unwrap();
    for (name, make, model) in [
        ("DSC_0001.NEF", "Nikon", "D750"),
        ("DSC_0001.JPG", "NIKON CORPORATION", "NIKON D750"),
        ("IMG_0002.JPG", "Canon", "Canon EOS 6D"),
        ("IMG_0002.CR2", "Canon", "EOS 6D"),
        ("phone.HEIC", "Apple", "iPhone 99"),
    ] {
        let path = capture.join(name);
        fs::write(&path, name.as_bytes()).unwrap();
        let id = lib.add_asset(&path).unwrap().id;
        let facts = CaptureFacts {
            make: Some(make.into()),
            model: Some(model.into()),
            ..CaptureFacts::default()
        };
        lib.record_facts(&id, &facts).unwrap();
    }
    let check = |lib: &Library| {
        assert_eq!(
            found(lib, json!({"field":"camera","op":"is","value":"D750"})),
            ["DSC_0001.JPG", "DSC_0001.NEF"]
        );
        assert_eq!(
            found(lib, json!({"field":"camera","op":"is","value":"EOS 6D"})),
            ["IMG_0002.CR2", "IMG_0002.JPG"]
        );
        assert_eq!(
            found(lib, json!({"field":"make","op":"is","value":"Nikon"})),
            ["DSC_0001.JPG", "DSC_0001.NEF"]
        );
        let facets = lib.facets(&Rule::everything(), &[Field::Camera]).unwrap();
        let values = |field: Field| -> Vec<(String, usize)> {
            let mut list: Vec<_> = facets[&field]
                .iter()
                .map(|v| (v.value.clone(), v.count))
                .collect();
            list.sort();
            list
        };
        assert_eq!(
            values(Field::Camera),
            [
                ("D750".to_string(), 2),
                ("EOS 6D".to_string(), 2),
                ("iPhone 99".to_string(), 1)
            ]
        );
    };
    check(&lib);
    // Words of the names a camera's files state still find it (rules
    // saved before one name per camera; Lightroom matches the EXIF model).
    for (value, expected) in [
        (
            json!({"field":"camera","op":"contains","value":"NIKON"}),
            vec!["DSC_0001.JPG", "DSC_0001.NEF"],
        ),
        (
            json!({"field":"camera","op":"startsWith","value":"nikon d"}),
            vec!["DSC_0001.JPG", "DSC_0001.NEF"],
        ),
        (
            json!({"field":"camera","op":"startsWith","value":"Canon EOS"}),
            vec!["IMG_0002.CR2", "IMG_0002.JPG"],
        ),
        (
            json!({"field":"camera","op":"words","value":"Canon"}),
            vec!["IMG_0002.CR2", "IMG_0002.JPG"],
        ),
        (
            json!({"field":"make","op":"contains","value":"corporation"}),
            vec!["DSC_0001.JPG", "DSC_0001.NEF"],
        ),
        (
            json!({"field":"camera","op":"endsWith","value":"D750"}),
            vec!["DSC_0001.JPG", "DSC_0001.NEF"],
        ),
        (
            json!({"field":"camera","op":"notContains","value":"NIKON"}),
            vec!["IMG_0002.CR2", "IMG_0002.JPG", "phone.HEIC"],
        ),
        (
            json!({"field":"camera","op":"contains","value":"D75"}),
            vec!["DSC_0001.JPG", "DSC_0001.NEF"],
        ),
        (
            json!({"field":"camera","op":"startsWith","value":"D7"}),
            vec!["DSC_0001.JPG", "DSC_0001.NEF"],
        ),
        (
            json!({"field":"camera","op":"contains","value":"NIKON 6D"}),
            vec![],
        ),
    ] {
        assert_eq!(found(&lib, value.clone()), expected, "{value}");
    }
    // Albums saved with the names a camera's files state, as the lists
    // offered them before one name per camera.
    let jpeg_camera = lib
        .create_smart_collection(
            "NIKON D750",
            None,
            &rule(json!({"field":"camera","op":"is","value":"NIKON D750"})),
        )
        .unwrap();
    let jpeg_make = lib
        .create_smart_collection(
            "not NIKON CORPORATION",
            None,
            &rule(json!({"field":"make","op":"isNot","value":"NIKON CORPORATION"})),
        )
        .unwrap();
    drop(lib);
    // As a library recorded them before: each file's own names, no naming.
    let db = rusqlite::Connection::open(d.path().join("Job/session.sqlite")).unwrap();
    // The text index's triggers fold as the library does.
    db.create_scalar_function(
        "rawtonic_fold",
        1,
        rusqlite::functions::FunctionFlags::SQLITE_UTF8,
        |ctx| Ok(ctx.get::<String>(0)?.to_lowercase()),
    )
    .unwrap();
    db.execute_batch(
        "UPDATE assets SET make='NIKON CORPORATION', camera='NIKON D750' WHERE rel_path LIKE '%DSC_0001.JPG';
         UPDATE assets SET make='Canon', camera='Canon EOS 6D' WHERE rel_path LIKE '%IMG_0002.JPG';
         DELETE FROM camera_naming;",
    )
    .unwrap();
    drop(db);
    let lib = Library::open(&d.path().join("Job")).unwrap();
    check(&lib);
    assert_eq!(
        names(lib.collection_paths(&jpeg_camera.id).unwrap()),
        ["DSC_0001.JPG", "DSC_0001.NEF"]
    );
    assert_eq!(
        names(lib.collection_paths(&jpeg_make.id).unwrap()),
        ["IMG_0002.CR2", "IMG_0002.JPG", "phone.HEIC"]
    );
    // The text index holds the new names, and still follows later facts.
    assert!(
        found(
            &lib,
            json!({"field":"text","op":"contains","value":"corporation"})
        )
        .is_empty()
    );
    assert_eq!(
        found(
            &lib,
            json!({"field":"text","op":"contains","value":"nikon d750"})
        ),
        ["DSC_0001.JPG", "DSC_0001.NEF"]
    );
    let phone = lib
        .asset_at(&lib.directory.join("Capture/phone.HEIC"))
        .unwrap()
        .unwrap();
    lib.record_facts(
        &phone.id,
        &CaptureFacts {
            make: Some("Apple".into()),
            model: Some("iPhone 98".into()),
            ..CaptureFacts::default()
        },
    )
    .unwrap();
    assert_eq!(
        found(
            &lib,
            json!({"field":"text","op":"contains","value":"iphone 98"})
        ),
        ["phone.HEIC"]
    );
}
