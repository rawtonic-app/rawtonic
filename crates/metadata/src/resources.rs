//! Portable recipe resources. Only file-valued fields are rewritten; captions
//! and other user text are never interpreted as paths.
use rawtonic_recipe::resources;
use serde_json::Value;
use std::path::{Component, Path};

pub const PREFIX: &str = "rawtonic-resource:";

pub fn visit(value: &mut Value, f: &mut impl FnMut(&mut String)) {
    match value {
        Value::Object(map) => {
            for (key, child) in map {
                if resources::is_file_key(key) {
                    if let Value::String(path) = child {
                        f(path);
                    }
                } else {
                    visit(child, f);
                }
            }
        }
        Value::Array(values) => values.iter_mut().for_each(|v| visit(v, f)),
        _ => {}
    }
}

pub fn relative(value: &str) -> Option<&Path> {
    let path = Path::new(value.strip_prefix(PREFIX)?);
    (!path.as_os_str().is_empty()
        && !value.contains('\\')
        && path.components().all(|c| matches!(c, Component::Normal(_))))
    .then_some(path)
}

pub fn resolve(value: &mut Value, root: &Path) {
    visit(value, &mut |path| {
        if let Some(relative) = relative(path) {
            *path = root.join(relative).to_string_lossy().into_owned();
        }
    });
}

/// An editor envelope can contain arbitrary extensions. Only its recipes
/// and snapshots can own Rawtonic resource paths.
pub fn visit_sidecar_recipes(state: &mut Value, mut visit: impl FnMut(&mut Value)) {
    if let Some(map) = state.get_mut("adjustments").and_then(Value::as_object_mut) {
        let mut known_resources = Value::Object(serde_json::Map::new());
        for key in resources::FILE_KEYS
            .map(|key| key.name())
            .into_iter()
            .chain([
                "masks",
                "aiPatches",
                "appliedStyle",
                "developDefaultsSettings",
            ])
        {
            if let Some(value) = map.remove(key) {
                known_resources[key] = value;
            }
        }
        visit(&mut known_resources);
        if let Value::Object(known_resources) = known_resources {
            map.extend(known_resources);
        }
    }
    if let Some(snapshots) = state.get_mut("snapshots") {
        visit(snapshots);
    }
}

/// Store resource paths relative again after an editor saves resolved paths.
pub fn localize(value: &mut Value, root: &Path) {
    visit(value, &mut |path| {
        if let Ok(relative) = Path::new(path).strip_prefix(root.join("resources")) {
            *path = format!(
                "{PREFIX}resources/{}",
                relative.to_string_lossy().replace('\\', "/")
            );
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn moving_and_resaving_nested_resources_preserves_user_text() {
        let mut value = json!({"adjustments": {"lutPath": "rawtonic-resource:resources/look.cube",
            "masks": [{"cameraProfile": "rawtonic-resource:resources/camera.dcp"}]},
            "caption": "rawtonic-resource:resources/look.cube"});
        let stored = value.clone();
        // The resolved path is the folder joined with the relative one in
        // the platform's own form (`/moved/resources/look.cube`,
        // `\moved\resources\look.cube` on Windows).
        let moved = Path::new("/moved");
        resolve(&mut value, moved);
        assert_eq!(
            Path::new(value["adjustments"]["lutPath"].as_str().unwrap()),
            moved.join("resources/look.cube")
        );
        assert_eq!(
            Path::new(
                value["adjustments"]["masks"][0]["cameraProfile"]
                    .as_str()
                    .unwrap()
            ),
            moved.join("resources/camera.dcp")
        );
        assert_eq!(value["caption"], stored["caption"]);
        localize(&mut value, Path::new("/moved"));
        assert_eq!(value, stored);
        for path in [
            "rawtonic-resource:../outside",
            "rawtonic-resource:/outside",
            "rawtonic-resource:",
            "rawtonic-resource:C:\\outside",
        ] {
            assert!(relative(path).is_none());
        }
    }
}
