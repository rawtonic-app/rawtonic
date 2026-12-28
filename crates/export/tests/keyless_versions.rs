//! Export preparation of saved RAW recipes that name no edge-fringe pass
//! (task FRG7): a never-edited photo's batch edit or Auto (settings, but no
//! lens mode and no `fringeVersion`) renders as it did before
//! `fringeVersion` 7, exactly as the same recipe stating version 6; only a
//! new recipe takes the newest. Own process: export preparation reads the
//! app's global develop defaults.

use std::path::Path;

use rawtonic_engine::edge_fringe;
use rawtonic_export::normalize::{Bitmaps, Defaults, RecipeSource, normalize};
use serde_json::{Value, json};

fn prepared(mut recipe: Value) -> Value {
    let source = RecipeSource::file(Path::new("/offline/never-edited.NEF"));
    normalize(&mut recipe, &source, Bitmaps::Own, Defaults::Render);
    recipe
}

#[test]
fn a_keyless_partial_recipe_exports_as_the_same_recipe_at_version_6() {
    for partial in [
        json!({"exposure": 0.7, "contrast": 20}),
        json!({"clarity": 30}),
        json!({"exposure": 0.2, "toneVersion": 5, "renderVersion": 2}),
    ] {
        let mut stated = partial.clone();
        stated[edge_fringe::VERSION_KEY] = json!(edge_fringe::KEYLESS_EDIT_VERSION);
        let keyless = prepared(partial.clone());
        assert_eq!(
            keyless[edge_fringe::VERSION_KEY],
            json!(edge_fringe::KEYLESS_EDIT_VERSION),
            "{partial}"
        );
        assert_eq!(keyless, prepared(stated), "{partial}");
    }
    assert_eq!(edge_fringe::KEYLESS_EDIT_VERSION, 6);
    // A new recipe (never edited, or a Reset's) takes the newest pass.
    for new in [Value::Null, json!({})] {
        assert_eq!(
            prepared(new)[edge_fringe::VERSION_KEY],
            json!(edge_fringe::VERSION)
        );
    }
    // A saved edit (with a lens mode) is left without the pass, as before.
    let saved = prepared(json!({"lensCorrectionMode": "manual", "exposure": 1}));
    assert!(saved.get(edge_fringe::VERSION_KEY).is_none());
}

/// The automatic lateral CA alike (task VKEY1): a keyless partial recipe
/// prepares as the same recipe stating the estimate pinned on 2026-11-29,
/// a new recipe takes the newest, a saved edit with a lens mode none.
#[test]
fn a_keyless_partial_recipe_exports_with_the_pinned_lateral_ca_estimate() {
    use rawtonic_engine::lateral_ca;
    for partial in [
        json!({"exposure": 0.7}),
        json!({"clarity": 30, "fringeVersion": 7}),
    ] {
        let mut stated = partial.clone();
        stated[lateral_ca::VERSION_KEY] = json!(lateral_ca::KEYLESS_EDIT_VERSION);
        let keyless = prepared(partial.clone());
        assert_eq!(
            keyless[lateral_ca::VERSION_KEY],
            json!(lateral_ca::KEYLESS_EDIT_VERSION),
            "{partial}"
        );
        assert_eq!(keyless, prepared(stated), "{partial}");
    }
    assert_eq!(lateral_ca::KEYLESS_EDIT_VERSION, 3);
    assert_eq!(
        prepared(json!({}))[lateral_ca::VERSION_KEY],
        json!(lateral_ca::VERSION)
    );
    let saved = prepared(json!({"lensCorrectionMode": "manual", "exposure": 1}));
    assert!(saved.get(lateral_ca::VERSION_KEY).is_none());
}

/// An old Library batch edit can have a geometry pin without a lens mode.
/// Export preparation must honor that pin when the source is offline.
#[test]
fn a_saved_raf_without_a_lens_mode_requires_its_pinned_geometry_offline() {
    use rawtonic_engine::lens_correction::LensDistortionParams;
    use rawtonic_engine::source_facts::{SourceFacts, forget, register};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("batch-edited.RAF");
    let key = path.to_str().unwrap();
    let pinned = LensDistortionParams::ptlens(0.02, -0.03, 0.0, [0.0; 3]);
    let older = LensDistortionParams::ptlens(0.01, -0.02, 0.0, [0.0; 3]);
    let saved = json!({"exposure": 0.7, "cameraGeometryVersion": 11, "sourceFrameVersion": 3});
    let prepare = |mut recipe: Value| {
        let result = normalize(
            &mut recipe,
            &RecipeSource::file(&path),
            Bitmaps::Own,
            Defaults::Render,
        );
        (recipe, result.lens)
    };
    let cache = |version, params| {
        register(
            key,
            SourceFacts {
                version,
                frames: Some(vec![0, 0, 0, 3]),
                camera_lens_frames: [(3, Some(params))].into_iter().collect(),
                ..Default::default()
            },
        );
    };
    cache(23, pinned.clone());
    let (recipe, result) = prepare(saved.clone());
    result.unwrap();
    assert_eq!(recipe["cameraGeometryVersion"], 11);
    assert_eq!(recipe["lensDistortionParams"], json!(pinned));

    cache(22, older.clone());
    let (new, result) = prepare(json!({"sourceFrameVersion": 3}));
    result.unwrap();
    assert_eq!(new["cameraGeometryVersion"], 10);
    assert_eq!(new["lensDistortionParams"], json!(older));

    let explicit = json!({
        "exposure": 0.7,
        "cameraGeometryVersion": 11,
        "sourceFrameVersion": 3,
        "lensCorrectionMode": "camera",
        "lensDistortionParams": pinned,
        "toneVersion": 30,
    });
    let (kept, result) = prepare(explicit.clone());
    result.unwrap();
    assert_eq!(kept, explicit);

    let (recipe, result) = prepare(saved);
    forget(key);
    let error = result.unwrap_err();
    assert!(error.contains("geometry 11, frame 3"));
    assert!(error.contains("Reconnect the original"));
    assert_eq!(recipe["cameraGeometryVersion"], 11);
    assert!(recipe.get("lensDistortionParams").is_none());
}

#[test]
fn saved_tone_sliders_are_translated_once_before_rendering() {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("../../engine/tests/data/tone_read.json")).unwrap();
    for case in cases {
        let source = RecipeSource::file(Path::new(if case["raw"] == true {
            "a.NEF"
        } else {
            "a.jpg"
        }));
        let mut recipe = json!({"whites":74,"blacks":-100,"shadows":61,"highlights":-31});
        recipe["masks"] = json!([{"id":"layer","adjustments":recipe.clone()}]);
        if !case["version"].is_null() {
            recipe["toneVersion"] = case["version"].clone();
        }
        if !case["mapper"].is_null() {
            recipe["toneMapper"] = case["mapper"].clone();
        }
        for _ in 0..2 {
            normalize(&mut recipe, &source, Bitmaps::Own, Defaults::Render);
            assert_eq!(recipe["toneVersion"], 30, "{case}");
            for settings in [&recipe, &recipe["masks"][0]["adjustments"]] {
                for (i, key) in ["whites", "blacks", "shadows"].iter().enumerate() {
                    assert!(
                        (settings[*key].as_f64().unwrap() - case["expected"][i].as_f64().unwrap())
                            .abs()
                            < 1e-6,
                        "{case} {key}"
                    );
                }
                assert_eq!(settings["highlights"], -31);
            }
            recipe = serde_json::from_slice(&serde_json::to_vec(&recipe).unwrap()).unwrap();
        }
    }
}

#[test]
fn taking_back_a_saved_style_restores_translated_sliders() {
    let mut recipe = prepared(json!({
        "toneVersion":16,"whites":74,"developDefaultsSettings":{"toneVersion":20,"shadows":61},
        "appliedStyle":{"id":"one","amount":100,"changes":[
            {"path":["toneVersion"],"from":16,"to":16},
            {"path":["whites"],"from":0,"to":74,"full":74}
        ]}
    }));
    assert_eq!(recipe["developDefaultsSettings"]["shadows"], 50.0);
    assert_eq!(recipe["appliedStyle"]["changes"][0]["full"], 50.0);
    rawtonic_engine::applied_style::revert(&mut recipe);
    assert_eq!(recipe["whites"], 0);
    assert_eq!(recipe["toneVersion"], 30);
}
