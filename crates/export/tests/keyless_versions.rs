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
