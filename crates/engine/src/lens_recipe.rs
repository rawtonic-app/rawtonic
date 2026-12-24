//! A recipe's lens parameters: what they were resolved for
//! (`lensProfileFor`) and resolving them for its lens choice — at save time
//! (`LensLookup`) and before an export of a recipe saved while its photo
//! could not be read (`resolve_unresolved`). Data in: the photo's EXIF is
//! passed by the caller.
use rawtonic_recipe::lens;
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;

/// How a save treats the lens parameters a recipe carries.
pub enum LensLookup<'a> {
    /// An editor save or a batch edit: the parameters, or their absence,
    /// stay as they are while they were resolved for the recipe's current
    /// lens choice (`lensProfileFor`, written here) — an unrelated edit, an
    /// undo. A recipe from before that key keeps them while its lens choice
    /// and parameters are those saved (`previous`). A changed choice (lens
    /// tool, paste, preset, preset Amount, the camera data's CA version) is
    /// resolved. So a Lensfun update — a renamed lens, a re-measured profile,
    /// a newly covered lens — reaches a saved edit only through a new choice.
    Keep { previous: Option<&'a Value> },
    /// Resolved again in the current database: Auto lens correction.
    Fresh,
}

/// What a recipe's lens parameters were resolved for (`lens_profile_stamp`).
pub const LENS_PROFILE_FOR: &str = lens::PROFILE_FOR.into_name();
/// `lensProfileFor` of a recipe whose lens could not be resolved yet.
pub const LENS_UNRESOLVED: &str = "unresolved";

/// What a recipe's lens parameters were resolved for, and the parameters:
/// the mode and the lens (chosen or detected), for the camera's own data its
/// CA version, then the parameters themselves (normalised; none when there
/// are none) and, where it has one, its geometry version. Parameters cleared or changed by anything but a resolution no
/// longer match it.
pub fn lens_profile_stamp(recipe: &Value) -> String {
    let field = |key: &str| {
        recipe
            .get(key)
            .filter(|v| !v.is_null())
            .cloned()
            .unwrap_or(Value::Null)
    };
    let mode = recipe
        .get(lens::CORRECTION_MODE.name())
        .and_then(Value::as_str)
        .unwrap_or("manual");
    let params = recipe
        .get(lens::DISTORTION_PARAMS.name())
        .filter(|p| !p.is_null())
        .map(|p| {
            serde_json::from_value::<crate::lens_correction::LensDistortionParams>(p.clone())
                .ok()
                .and_then(|params| serde_json::to_value(params).ok())
                .unwrap_or_else(|| p.clone())
        })
        .unwrap_or(Value::Null);
    let stamp = if mode == crate::embedded_lens::CAMERA_MODE {
        let mut stamp =
            serde_json::json!([mode, field(crate::embedded_lens::CA_VERSION_KEY), params]);
        // Recipes from before the geometry version keep their stamps.
        let geometry = field(crate::embedded_lens::GEOMETRY_VERSION_KEY);
        if !geometry.is_null()
            && let Some(stamp) = stamp.as_array_mut()
        {
            stamp.push(geometry);
        }
        stamp
    } else {
        serde_json::json!([
            mode,
            field(lens::MAKER.name()),
            field(lens::MODEL.name()),
            params
        ])
    };
    stamp.to_string()
}

/// Whether a recipe's `lensProfileFor` names this stamp: compared as JSON,
/// numbers to within a few ulps. serde_json's default float parsing reads
/// some saved parameters one ulp off (0.9999979138374329 as …328), so every
/// load of a saved recipe would otherwise count as a new lens choice and
/// its next save would resolve it in the current database.
fn stamp_matches(resolved: &str, stamp: &str) -> bool {
    fn same(a: &Value, b: &Value) -> bool {
        match (a, b) {
            (Value::Number(x), Value::Number(y)) => match (x.as_f64(), y.as_f64()) {
                (Some(x), Some(y)) => (x - y).abs() <= 8.0 * f64::EPSILON * x.abs().max(y.abs()),
                _ => x == y,
            },
            (Value::Array(x), Value::Array(y)) => {
                x.len() == y.len() && x.iter().zip(y).all(|(x, y)| same(x, y))
            }
            (Value::Object(x), Value::Object(y)) => {
                x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| same(v, w)))
            }
            _ => a == b,
        }
    }
    resolved == stamp
        || match (
            serde_json::from_str::<Value>(resolved),
            serde_json::from_str::<Value>(stamp),
        ) {
            (Ok(a), Ok(b)) => same(&a, &b),
            _ => false,
        }
}

/// A recipe handed to the editor: one saved before `lensProfileFor` gets it
/// in memory, so undo and redo carry it too (its parameters were resolved
/// for its lens choice when it was saved).
pub fn stamp_loaded_lens_profile(adjustments: &mut Value) {
    if adjustments.is_object() && adjustments.get(LENS_PROFILE_FOR).is_none() {
        adjustments[LENS_PROFILE_FOR] = serde_json::json!(lens_profile_stamp(adjustments));
    }
}

pub fn resolve_lens_params_in_adjustments(
    adjustments: &mut Value,
    lookup: LensLookup,
    exif_data: &Option<HashMap<String, String>>,
    lens_db: Option<&crate::lens_correction::LensDatabase>,
    source: &Path,
) {
    if !adjustments.is_object() {
        return;
    }
    let stamp = lens_profile_stamp(adjustments);
    let keep = match lookup {
        LensLookup::Keep { previous } => {
            match adjustments.get(LENS_PROFILE_FOR).and_then(Value::as_str) {
                Some(resolved) => stamp_matches(resolved, &stamp),
                // Only a recipe saved before the key, or one resolved for
                // this very choice and these parameters, vouches for them;
                // never one marked unresolved.
                None => previous.is_some_and(|previous| {
                    match previous.get(LENS_PROFILE_FOR).and_then(Value::as_str) {
                        None => stamp_matches(&lens_profile_stamp(previous), &stamp),
                        Some(resolved) => stamp_matches(resolved, &stamp),
                    }
                }),
            }
        }
        LensLookup::Fresh => false,
    };
    if keep || resolve_lens_choice(adjustments, exif_data, lens_db, source) {
        let stamp = lens_profile_stamp(adjustments);
        adjustments[LENS_PROFILE_FOR] = serde_json::json!(stamp);
    } else {
        // Not resolved (no database or camera facts yet): marked, so every
        // later save tries again.
        adjustments[LENS_PROFILE_FOR] = serde_json::json!(LENS_UNRESOLVED);
    }
}

/// Resolves the recipe's lens choice; false when it could not (no camera
/// facts or no lens database yet), so it is tried again on the next save.
fn resolve_lens_choice(
    adjustments: &mut Value,
    exif_data: &Option<HashMap<String, String>>,
    lens_db: Option<&crate::lens_correction::LensDatabase>,
    source: &Path,
) -> bool {
    if let Some(map) = adjustments.as_object_mut() {
        let mode = map
            .get(lens::CORRECTION_MODE.name())
            .and_then(|v| v.as_str())
            .unwrap_or("manual");

        // The camera's own data: no lens database entry to resolve.
        if mode == crate::embedded_lens::CAMERA_MODE {
            let recipe = Value::Object(map.clone());
            if !crate::embedded_lens::recipe_params_known(source, &recipe) {
                return false;
            }
            // Neither facts registered for it nor the file to read them
            // from: not "no camera data", tried again later.
            if crate::source_facts::registered(&source.to_string_lossy()).is_none()
                && !readable(source)
            {
                return false;
            }
            match crate::embedded_lens::params_for_recipe(source, &recipe) {
                Some(params) => {
                    map.insert(
                        lens::DISTORTION_PARAMS.name().to_string(),
                        serde_json::to_value(params).unwrap_or_default(),
                    );
                }
                None => {
                    map.remove(lens::DISTORTION_PARAMS.name());
                }
            }
            return true;
        }
        // A polynomial distortion an import wrote (Capture One's Generic
        // profile): no lens to look up, the parameters are the correction.
        if mode == "manual" && imported_polynomial(map) {
            return true;
        }
        let Some(db) = lens_db else {
            return false;
        };

        if mode == "auto" {
            if let Some(exif) = exif_data {
                {
                    // Every lens fact of the photo (`lens_detect`): an
                    // ambiguous lens gets no automatic pick.
                    let facts = crate::lens_detect::LensFacts::from_exif(exif);
                    if let Some((detected_maker, detected_model)) =
                        crate::lens_detect::detect_lens(db, &facts).lens
                    {
                        map.insert(
                            lens::MAKER.name().to_string(),
                            serde_json::to_value(&detected_maker).unwrap(),
                        );
                        map.insert(
                            lens::MODEL.name().to_string(),
                            serde_json::to_value(&detected_model).unwrap(),
                        );
                    } else {
                        map.remove(lens::MAKER.name());
                        map.remove(lens::MODEL.name());
                    }
                }
            } else if readable(source) {
                // A file that opens without EXIF: nothing to detect, for good.
                map.remove(lens::MAKER.name());
                map.remove(lens::MODEL.name());
            } else {
                // Nothing to detect from yet (offline, no cached EXIF): not
                // a lookup that found nothing; tried again later.
                return false;
            }
        }

        {
            let has_valid_lens = match (
                map.get(lens::MAKER.name()).and_then(|v| v.as_str()),
                map.get(lens::MODEL.name()).and_then(|v| v.as_str()),
            ) {
                (Some(maker), Some(model)) if !maker.is_empty() && !model.is_empty() => {
                    // A photo that cannot be opened (offline, no access) has
                    // camera facts still to come: not resolved at a guessed
                    // focal length, tried again later. A file that opens but
                    // has no EXIF never gets them; it takes the fallback.
                    if exif_data.is_none() && !readable(source) {
                        return false;
                    }
                    if let Some(params) = lens_params_for_shot(db, maker, model, exif_data.as_ref())
                    {
                        map.insert(
                            lens::DISTORTION_PARAMS.name().to_string(),
                            serde_json::to_value(params).unwrap(),
                        );
                        true
                    } else {
                        false
                    }
                }
                _ => false,
            };

            if !has_valid_lens {
                map.remove(lens::DISTORTION_PARAMS.name());
            }
            // A lens named as before a database rename (a saved edit, a
            // preset, copied settings) resolves to the renamed entry
            // (`find_lens_by_display_name`) and takes its current name.
            if has_valid_lens
                && let (Some(maker), Some(model)) = (
                    map.get(lens::MAKER.name()).and_then(|v| v.as_str()),
                    map.get(lens::MODEL.name()).and_then(|v| v.as_str()),
                )
                && let Some((current, _)) =
                    crate::lens_correction::find_lens_by_display_name(db, maker, model)
                && current != model
            {
                map.insert(lens::MODEL.name().to_string(), serde_json::json!(current));
            }
        }
        return true;
    }
    false
}

/// Whether `map` holds a polynomial distortion without a lens choice
/// (`lensDistortionParams` model 0, no maker and model): what the Capture One
/// import writes for its Generic profile's Distortion; the Lens tool shows it
/// as the imported correction.
fn imported_polynomial(map: &serde_json::Map<String, Value>) -> bool {
    let named = |key: &str| {
        map.get(key)
            .and_then(Value::as_str)
            .is_some_and(|v| !v.is_empty())
    };
    !named(lens::MAKER.name())
        && !named(lens::MODEL.name())
        && map
            .get(lens::DISTORTION_PARAMS.name())
            .and_then(|p| p.get("model"))
            .and_then(Value::as_u64)
            == Some(0)
}

/// The lens's profile for the photo whose EXIF map is `exif` (the Lens
/// tool's choice and every save look it up so: `shot_facts`).
pub fn lens_params_for_shot(
    db: &crate::lens_correction::LensDatabase,
    maker: &str,
    model: &str,
    exif: Option<&HashMap<String, String>>,
) -> Option<crate::lens_correction::LensDistortionParams> {
    let (focal_length, aperture, distance, camera_crop) = shot_facts(exif, db);
    crate::lens_correction::resolve_lens_params(
        db,
        maker,
        model,
        focal_length,
        aperture,
        distance,
        camera_crop,
    )
}

/// The leading number of an EXIF value as the maps store it ("f/8",
/// "75 mm", "6 EV", "50").
fn exif_number(exif: &HashMap<String, String>, key: &str) -> Option<f32> {
    let text = exif.get(key)?.trim();
    let text = text.strip_prefix("f/").unwrap_or(text);
    text.split(|c: char| c.is_whitespace() || c == 'm')
        .next()?
        .parse::<f32>()
        .ok()
        .filter(|v| v.is_finite() && *v > 0.0)
}

/// The f-number from EXIF ApertureValue (APEX Av, f-number = 2^(Av/2); Av 0
/// is f/1, negative values are wider).
fn apex_aperture(exif: &HashMap<String, String>) -> Option<f32> {
    let text = exif.get("ApertureValue")?.trim();
    let text = text.strip_prefix("f/").unwrap_or(text);
    let av = text.split_whitespace().next()?.parse::<f32>().ok()?;
    Some(2f32.powf(av / 2.0)).filter(|f| f.is_finite() && (0.5..=128.0).contains(f))
}

/// What a lens profile is looked up at: focal length (50 mm without one),
/// aperture, focus distance and the frame's crop factor. The aperture is
/// the FNumber; ApertureValue is APEX (f-number = 2^(Av/2)) and stands in
/// only without it. The crop factor is the frame's from the 35 mm
/// equivalent focal length where the photo states one, else the body's
/// (`lens_correction::body_crop_factor`). An equivalent equal to the focal
/// length says nothing: EXIF maps read before 2026-10-20 (kept in caches
/// and sidecars) copied the focal length into it, and a full-frame body's
/// crop factor is the body's anyway.
fn shot_facts(
    exif: Option<&HashMap<String, String>>,
    db: &crate::lens_correction::LensDatabase,
) -> (f32, Option<f32>, Option<f32>, Option<f32>) {
    let Some(exif) = exif else {
        return (50.0, None, None, None);
    };
    let focal_length = exif_number(exif, "FocalLength")
        .or_else(|| exif_number(exif, "FocalLengthIn35mmFilm"))
        .unwrap_or(50.0);
    let aperture = exif_number(exif, "FNumber").or_else(|| apex_aperture(exif));
    let distance = exif
        .get("SubjectDistance")
        .and_then(|d| d.replace(" m", "").trim().parse::<f32>().ok());
    let frame = exif_number(exif, "FocalLengthIn35mmFilm")
        .zip(exif_number(exif, "FocalLength"))
        .map(|(equivalent, focal)| equivalent / focal)
        .filter(|crop| (crop - 1.0).abs() > 1e-3);
    let field = |key: &str| exif.get(key).map(String::as_str).unwrap_or("");
    let camera_crop =
        crate::lens_correction::body_crop_factor(db, field("Make"), field("Model"), frame);
    (focal_length, aperture, distance, camera_crop)
}

/// Whether the photo can be read now, so the camera facts read from it (or
/// their absence) are final: it opens and is not a cloud file waiting to be
/// downloaded (reading that starts the download; as the app's
/// `preview_proxy::source_available`).
pub fn readable(source: &Path) -> bool {
    !rawtonic_fs::is_cloud_placeholder(source) && rawtonic_fs::source_reads::open(source).is_ok()
}

/// Whether the recipe was saved while its lens parameters could not be
/// resolved (`resolve_lens_params_in_adjustments`).
pub fn is_unresolved(recipe: &Value) -> bool {
    recipe.get(LENS_PROFILE_FOR).and_then(Value::as_str) == Some(LENS_UNRESOLVED)
}

/// Before rendering a recipe saved while its photo could not be read: its
/// lens parameters resolved now, from the photo's EXIF — with the current
/// detection and database (it stored no lens to keep): an Auto edit of an
/// ambiguous lens renders without a profile rather than with the guess an
/// earlier release made (decision LNS1, 2026-11-23; notes: parity-gaps/G71). An error when that
/// still cannot be done, rather than rendering missing or another lens's
/// parameters.
pub fn resolve_unresolved(
    recipe: &mut Value,
    exif_data: &Option<HashMap<String, String>>,
    lens_db: Option<&crate::lens_correction::LensDatabase>,
    source: &Path,
) -> Result<(), String> {
    if !is_unresolved(recipe) {
        return Ok(());
    }
    resolve_lens_params_in_adjustments(
        recipe,
        LensLookup::Keep { previous: None },
        exif_data,
        lens_db,
        source,
    );
    if is_unresolved(recipe) {
        return Err(format!(
            "{}: the lens correction could not be looked up (photo or lens database unavailable)",
            source.display()
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_offline_raf_cannot_resolve_a_pinned_frame_at_an_uncached_geometry() {
        use crate::lens_correction::LensDistortionParams;
        use crate::source_facts::{SourceFacts, forget, register};

        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("DSCF0001.RAF");
        let path = source.to_str().unwrap();
        assert!(!source.exists());

        let frame_zero = LensDistortionParams::ptlens(0.01, -0.02, 0.0, [0.0; 3]);
        let frame_three = LensDistortionParams::ptlens(0.02, -0.03, 0.0, [0.0; 3]);
        // The preview was refreshed at geometry 11. Its older geometry
        // entries describe frame 0, while the recipe develops frame 3.
        register(
            path,
            SourceFacts {
                version: 23,
                frames: Some(vec![0, 0, 0, 3]),
                camera_lens_geometry: [(10, Some(frame_zero.clone()))].into_iter().collect(),
                camera_lens: Some(frame_zero),
                camera_lens_frames: [(3, Some(frame_three.clone()))].into_iter().collect(),
                ..Default::default()
            },
        );
        let mut pinned = serde_json::json!({
            "lensCorrectionMode": "camera",
            crate::source_frame::KEY: 3,
            crate::embedded_lens::GEOMETRY_VERSION_KEY: 10,
        });
        let mut newer = pinned.clone();
        newer[crate::embedded_lens::GEOMETRY_VERSION_KEY] = serde_json::json!(11);
        for recipe in [&mut pinned, &mut newer] {
            resolve_lens_params_in_adjustments(recipe, LensLookup::Fresh, &None, None, &source);
        }
        let error = resolve_unresolved(&mut pinned, &None, None, &source);
        forget(path);

        assert!(
            error
                .unwrap_err()
                .contains("lens correction could not be looked up")
        );
        assert!(pinned.get("lensDistortionParams").is_none());
        assert!(!is_unresolved(&newer));
        assert_eq!(
            newer["lensDistortionParams"],
            serde_json::to_value(frame_three).unwrap()
        );
    }

    #[test]
    fn a_pasted_camera_lens_choice_resolves_offline_from_older_facts_of_unchanged_formats() {
        use crate::source_facts::{SourceFacts, forget, register};
        let params =
            crate::lens_correction::LensDistortionParams::ptlens(0.01, -0.02, 0.0, [0.0; 3]);
        // A new edit's Lens Correction (geometry version 1) pasted onto
        // offline photos whose previews were made before it (facts v6).
        let pasted = serde_json::json!({
            "lensCorrectionMode": "camera", "cameraCaVersion": 1,
            crate::embedded_lens::GEOMETRY_VERSION_KEY: 1,
        });
        for (name, resolves) in [
            ("DSCF0002.RAF", true),
            ("P1000002.RW2", true),
            ("DSC00002.ARW", false),
        ] {
            let source = Path::new("/offline/volume/Paste").join(name);
            register(
                &source.to_string_lossy(),
                SourceFacts {
                    version: 6,
                    camera_lens: Some(params.clone()),
                    ..Default::default()
                },
            );
            let mut recipe = pasted.clone();
            resolve_lens_params_in_adjustments(
                &mut recipe,
                LensLookup::Fresh,
                &None,
                None,
                &source,
            );
            forget(&source.to_string_lossy());
            assert_eq!(
                recipe[LENS_PROFILE_FOR] != LENS_UNRESOLVED,
                resolves,
                "{name}"
            );
            if resolves {
                assert_eq!(
                    recipe["lensDistortionParams"],
                    serde_json::to_value(&params).unwrap()
                );
            }
        }
    }

    #[test]
    fn the_camera_geometry_version_joins_the_stamp_only_where_set() {
        let old = serde_json::json!({"lensCorrectionMode": "camera", "cameraCaVersion": 1});
        // Stamps saved before the key still match their recipes.
        assert_eq!(lens_profile_stamp(&old), r#"["camera",1,null]"#);
        let mut new = old.clone();
        new[crate::embedded_lens::GEOMETRY_VERSION_KEY] = serde_json::json!(1);
        assert_eq!(lens_profile_stamp(&new), r#"["camera",1,null,1]"#);
    }
    use crate::lens_correction::{lenses_for_maker, load_lensfun_dir, resolve_lens_params};

    fn zoom_db(dir: &Path) -> (crate::lens_correction::LensDatabase, String) {
        std::fs::write(
            dir.join("lenses.xml"),
            r#"<lensdatabase><lens>
                <maker>Canon</maker><model>Canon RF 24-70mm F2.8L IS USM</model><mount>Canon RF</mount>
                <cropfactor>1.0</cropfactor>
                <calibration>
                    <distortion model="ptlens" focal="24" a="0.03" b="-0.09" c="0.06"/>
                    <distortion model="ptlens" focal="70" a="0.002" b="0.004" c="-0.003"/>
                </calibration>
            </lens></lensdatabase>"#,
        )
        .unwrap();
        let db = load_lensfun_dir(dir);
        let lenses = lenses_for_maker(&db, "Canon");
        let zoom = lenses[0].get_display_name(&lenses);
        (db, zoom)
    }

    /// A lens with vignetting at f/1.4, f/4, f/5.6 and f/8 on an APS-C body.
    fn apsc_db(dir: &Path) -> (crate::lens_correction::LensDatabase, String) {
        std::fs::write(
            dir.join("lenses.xml"),
            r#"<lensdatabase><camera>
                <maker>Canon</maker><model>Canon EOS M100</model><mount>Canon EF-M</mount>
                <cropfactor>1.6</cropfactor>
            </camera><lens>
                <maker>Canon</maker><model>Canon EF 50mm f/1.8 STM</model><mount>Canon EF</mount>
                <cropfactor>1.0</cropfactor>
                <calibration>
                    <distortion model="ptlens" focal="50" a="0.01" b="-0.02" c="0.01"/>
                    <vignetting model="pa" focal="50" aperture="1.4" distance="10" k1="-0.9" k2="0.2" k3="0"/>
                    <vignetting model="pa" focal="50" aperture="4" distance="10" k1="-0.6" k2="0.1" k3="0"/>
                    <vignetting model="pa" focal="50" aperture="5.6" distance="10" k1="-0.5" k2="0.1" k3="0"/>
                    <vignetting model="pa" focal="50" aperture="8" distance="10" k1="-0.2" k2="0.05" k3="0"/>
                </calibration>
            </lens></lensdatabase>"#,
        )
        .unwrap();
        let db = load_lensfun_dir(dir);
        let lenses = lenses_for_maker(&db, "Canon");
        let lens = lenses[0].get_display_name(&lenses);
        (db, lens)
    }

    fn resolved(
        db: &crate::lens_correction::LensDatabase,
        lens: &str,
        exif: &[(&str, &str)],
    ) -> serde_json::Value {
        let mut recipe = serde_json::json!({
            "lensCorrectionMode": "manual", "lensMaker": "Canon", "lensModel": lens,
        });
        let exif = exif
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect::<HashMap<_, _>>();
        resolve_lens_params_in_adjustments(
            &mut recipe,
            LensLookup::Fresh,
            &Some(exif),
            Some(db),
            Path::new("/photos/IMG_0001.CR2"),
        );
        recipe["lensDistortionParams"].clone()
    }

    /// A polynomial distortion an import wrote (Capture One's Generic
    /// profile, `lensCorrectionMode` manual without a lens choice) is the
    /// user's own correction: neither a fresh lookup, a save of a recipe
    /// that was never saved before, nor a paste drops its parameters.
    #[test]
    fn an_imported_polynomial_distortion_survives_every_save() {
        let dir = tempfile::tempdir().unwrap();
        let (db, _) = zoom_db(dir.path());
        let polynomial = serde_json::json!({
            "model": 0, "k1": -0.036, "k2": 0.0, "k3": 0.0, "zoom": 1.0, "exact_zoom": true
        });
        let imported = serde_json::json!({
            "lensCorrectionMode": "manual", "lensDistortionParams": polynomial,
        });
        let source = Path::new("/photos/IMG_0001.CR2");
        let exif = Some(HashMap::from([("Make".to_string(), "Canon".to_string())]));
        let saves = [
            LensLookup::Fresh,
            LensLookup::Keep { previous: None },
            LensLookup::Keep {
                previous: Some(&imported),
            },
        ];
        for lookup in saves {
            let mut recipe = imported.clone();
            resolve_lens_params_in_adjustments(&mut recipe, lookup, &exif, Some(&db), source);
            assert_eq!(recipe["lensDistortionParams"], polynomial);
            assert_ne!(recipe[LENS_PROFILE_FOR], LENS_UNRESOLVED);
        }
        // Without a lens database too (a photo opened before it loaded).
        let mut recipe = imported.clone();
        resolve_lens_params_in_adjustments(&mut recipe, LensLookup::Fresh, &exif, None, source);
        assert_eq!(recipe["lensDistortionParams"], polynomial);
    }

    /// The vignetting row is the FNumber's: ApertureValue is APEX (6 = f/8)
    /// and stands in, converted, only without an FNumber.
    #[test]
    fn the_lens_profile_is_looked_up_at_the_f_number() {
        let tmp = tempfile::tempdir().unwrap();
        let (db, lens) = apsc_db(tmp.path());
        let at = |aperture| {
            let params =
                resolve_lens_params(&db, "Canon", &lens, 50.0, Some(aperture), None, Some(1.6));
            serde_json::to_value(params.unwrap()).unwrap()
        };
        let base = [
            ("Make", "Canon"),
            ("Model", "Canon EOS M100"),
            ("FocalLength", "50"),
        ];
        let both = [
            base.as_slice(),
            &[("FNumber", "f/8"), ("ApertureValue", "f/6")],
        ]
        .concat();
        assert_eq!(resolved(&db, &lens, &both), at(8.0));
        let apex = [base.as_slice(), &[("ApertureValue", "f/6")]].concat();
        assert_eq!(resolved(&db, &lens, &apex), at(8.0));
        // Av 0 is f/1, not a missing aperture (which looks up at f/3.5).
        let wide = [base.as_slice(), &[("ApertureValue", "f/0")]].concat();
        assert_eq!(resolved(&db, &lens, &wide), at(1.0));
        assert_ne!(at(1.0), at(3.5));
        assert_ne!(at(8.0), at(5.6));
    }

    /// The profile is scaled to the body's crop factor: from the camera list
    /// when the EXIF map's 35 mm equivalent only repeats the focal length (as
    /// maps read before 2026-10-20 do for every CR2, CR3, RAF, ORF and RW2),
    /// from the equivalent where it states another frame.
    #[test]
    fn the_lens_profile_is_scaled_to_the_frames_crop_factor() {
        let tmp = tempfile::tempdir().unwrap();
        let (db, lens) = apsc_db(tmp.path());
        let at = |crop| {
            let params =
                resolve_lens_params(&db, "Canon", &lens, 50.0, Some(8.0), None, Some(crop));
            serde_json::to_value(params.unwrap()).unwrap()
        };
        let base = [
            ("Make", "Canon"),
            ("Model", "Canon EOS M100"),
            ("FNumber", "f/8"),
        ];
        let copied = [
            base.as_slice(),
            &[("FocalLength", "50"), ("FocalLengthIn35mmFilm", "50")],
        ]
        .concat();
        assert_eq!(resolved(&db, &lens, &copied), at(1.6));
        let stated = [
            base.as_slice(),
            &[("FocalLength", "50"), ("FocalLengthIn35mmFilm", "75 mm")],
        ]
        .concat();
        assert_eq!(resolved(&db, &lens, &stated), at(1.5));
        assert_ne!(at(1.6), at(1.0));
    }

    #[test]
    fn camera_data_of_a_photo_that_cannot_be_read_stays_unresolved() {
        let mut recipe = serde_json::json!({
            "lensCorrectionMode": crate::embedded_lens::CAMERA_MODE,
            "lensDistortionParams": {"k1": 0.01},
        });
        resolve_lens_params_in_adjustments(
            &mut recipe,
            LensLookup::Fresh,
            &None,
            None,
            Path::new("/offline/volume/Job/Capture/P1000999.RW2"),
        );
        assert!(is_unresolved(&recipe));
        assert_eq!(
            recipe["lensDistortionParams"]["k1"],
            serde_json::json!(0.01)
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_manual_lens_on_a_file_without_read_access_stays_unresolved() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let (db, zoom) = zoom_db(tmp.path());
        let locked = tmp.path().join("IMG_0003.CR3");
        std::fs::write(&locked, b"raw").unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        if std::fs::File::open(&locked).is_ok() {
            return; // running as root: every file opens
        }
        let mut recipe = serde_json::json!({
            "lensCorrectionMode": "manual", "lensMaker": "Canon", "lensModel": zoom,
        });
        resolve_lens_params_in_adjustments(
            &mut recipe,
            LensLookup::Keep { previous: None },
            &None,
            Some(&db),
            &locked,
        );
        assert!(is_unresolved(&recipe));
        assert!(recipe.get("lensDistortionParams").is_none());
    }

    #[test]
    fn auto_on_a_readable_file_without_exif_finds_no_profile_and_exports() {
        let tmp = tempfile::tempdir().unwrap();
        let (db, _) = zoom_db(tmp.path());
        let scan = tmp.path().join("scan.png");
        std::fs::write(&scan, b"no exif").unwrap();
        let mut recipe = serde_json::json!({
            "lensCorrectionMode": "auto", "lensMaker": "Canon", "lensModel": "old",
            "lensDistortionParams": {"k1": 0.01},
        });
        resolve_lens_params_in_adjustments(&mut recipe, LensLookup::Fresh, &None, Some(&db), &scan);
        assert!(!is_unresolved(&recipe));
        assert!(recipe.get("lensModel").is_none());
        assert!(recipe.get("lensDistortionParams").is_none());
        // A recipe left unresolved by an earlier offline save exports.
        let mut saved_offline = serde_json::json!({
            "lensCorrectionMode": "auto", "lensProfileFor": LENS_UNRESOLVED,
        });
        resolve_unresolved(&mut saved_offline, &None, Some(&db), &scan).unwrap();
        assert!(!is_unresolved(&saved_offline));
    }

    #[test]
    fn an_unresolved_recipe_is_resolved_before_it_renders_or_fails_clearly() {
        let tmp = tempfile::tempdir().unwrap();
        let (db, zoom) = zoom_db(tmp.path());
        let source = Path::new("/photos/IMG_0004.CR3");
        let mut recipe = serde_json::json!({
            "lensCorrectionMode": "manual", "lensMaker": "Canon", "lensModel": zoom,
            "lensProfileFor": LENS_UNRESOLVED,
        });
        // No lens database: an error, not a render without the correction.
        let mut no_db = recipe.clone();
        assert!(resolve_unresolved(&mut no_db, &None, None, source).is_err());

        let exif = Some(HashMap::from([(
            "FocalLength".to_string(),
            "24 mm".to_string(),
        )]));
        resolve_unresolved(&mut recipe, &exif, Some(&db), source).unwrap();
        let at_24 = resolve_lens_params(&db, "Canon", &zoom, 24.0, None, None, None).unwrap();
        assert_eq!(
            recipe["lensDistortionParams"],
            serde_json::to_value(at_24).unwrap()
        );
        assert!(!is_unresolved(&recipe));
        // A resolved recipe is left as it is.
        let before = recipe.clone();
        resolve_unresolved(&mut recipe, &None, None, source).unwrap();
        assert_eq!(recipe, before);
    }

    /// A saved edit read back from its sidecar or session (serde_json reads
    /// 0.9999979138374329 one ulp off) keeps its parameters when the
    /// database has re-measured the lens since: notes
    /// benchmark-results/lens-pinning-2026-10-31/REPORT.md.
    #[test]
    fn a_saved_edit_read_back_keeps_its_lens_parameters_after_a_database_update() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join("lenses.xml"),
            r#"<lensdatabase><lens>
                <maker>Sony</maker><model>FE 16-35mm f/2.8 GM</model><mount>Sony E</mount>
                <cropfactor>1.0</cropfactor>
                <calibration>
                    <distortion model="ptlens" focal="32" a="0.012" b="-0.030" c="0.040"/>
                    <tca model="poly3" focal="32" vr="1.0003" vb="0.9999972"/>
                </calibration>
            </lens></lensdatabase>"#,
        )
        .unwrap();
        let db = crate::lens_correction::load_lensfun_dir(tmp.path());
        let exif = Some(HashMap::from([
            ("Make".to_string(), "SONY".to_string()),
            ("LensModel".to_string(), "FE 16-35mm F2.8 GM".to_string()),
            ("FocalLength".to_string(), "32".to_string()),
        ]));
        // As the earlier database resolved them (exact values, as computed).
        let exact = |text: &str| serde_json::json!(text.parse::<f64>().unwrap());
        let params = serde_json::json!({"k1": exact("0.03443861846195967"),
            "k2": exact("-0.04139006873443622"), "k3": exact("0.04591815849754445"), "model": 1,
            "tca_vr": exact("1.0001007914543152"), "tca_vb": exact("0.9999979138374329"),
            "vig_k1": exact("-0.5930870989310151"), "vig_k2": exact("0.2407320427779709"),
            "vig_k3": exact("-0.12457150215351342")});
        let mut saved = serde_json::json!({"lensCorrectionMode": "auto", "lensMaker": "Sony",
            "lensModel": "FE 16-35mm f/2.8 GM", "lensDistortionParams": params});
        saved[LENS_PROFILE_FOR] = serde_json::json!(lens_profile_stamp(&saved));
        let mut read_back: Value = serde_json::from_str(&saved.to_string()).unwrap();
        read_back["exposure"] = serde_json::json!(0.3);
        let kept_params = read_back["lensDistortionParams"].clone();
        resolve_lens_params_in_adjustments(
            &mut read_back,
            LensLookup::Keep { previous: None },
            &exif,
            Some(&db),
            Path::new("/photos/DSC00009.ARW"),
        );
        assert_eq!(read_back["lensDistortionParams"], kept_params);
        // Auto lens correction takes the re-measured profile.
        resolve_lens_params_in_adjustments(
            &mut read_back,
            LensLookup::Fresh,
            &exif,
            Some(&db),
            Path::new("/photos/DSC00009.ARW"),
        );
        assert_ne!(read_back["lensDistortionParams"], kept_params);
        assert!(read_back["lensDistortionParams"].is_object());
        // Other parameters or another lens are not this stamp.
        assert!(!stamp_matches(LENS_UNRESOLVED, &lens_profile_stamp(&saved)));
        let mut other = saved.clone();
        other["lensDistortionParams"]["tca_vb"] = serde_json::json!(0.99999791383743);
        assert!(!stamp_matches(
            saved[LENS_PROFILE_FOR].as_str().unwrap(),
            &lens_profile_stamp(&other)
        ));
    }

    /// A saved Auto edit keeps the lens it was saved with when detection
    /// would now find another or none (EOS 650D, a shared Canon LensType:
    /// detection now offers candidates instead of Canon's 24-70 f/4L), so
    /// its export does not change; only Auto applied again detects anew.
    #[test]
    fn a_saved_auto_edit_keeps_its_lens_when_detection_changes() {
        let db = crate::lens_correction::embedded_lens_db();
        let exif = Some(HashMap::from([
            ("Make".to_string(), "Canon".to_string()),
            ("Model".to_string(), "Canon EOS 650D".to_string()),
            ("LensModel".to_string(), "24-70mm".to_string()),
            ("LensSpecification".to_string(), "24-70 mm".to_string()),
            ("FocalLength".to_string(), "24".to_string()),
            (
                crate::lens_detect::LENS_CANDIDATES.to_string(),
                "Sigma 24-70mm f/2.8 IF EX DG HSM; Tamron SP 24-70mm f/2.8 Di VC USD".to_string(),
            ),
        ]));
        let model = "EF 24-70mm f/4L IS USM (crop 1.6x)";
        let params = lens_params_for_shot(&db, "Canon", model, exif.as_ref()).unwrap();
        let mut saved = serde_json::json!({"lensCorrectionMode": "auto", "lensMaker": "Canon",
            "lensModel": model, "lensDistortionParams": serde_json::to_value(params).unwrap()});
        saved[LENS_PROFILE_FOR] = serde_json::json!(lens_profile_stamp(&saved));
        let mut read_back: Value = serde_json::from_str(&saved.to_string()).unwrap();
        let kept_params = read_back["lensDistortionParams"].clone();
        let source = Path::new("/photos/IMG_3517.CR2");
        resolve_lens_params_in_adjustments(
            &mut read_back,
            LensLookup::Keep { previous: None },
            &exif,
            Some(&db),
            source,
        );
        assert_eq!(read_back["lensModel"], saved["lensModel"]);
        assert_eq!(read_back["lensDistortionParams"], kept_params);
        resolve_lens_params_in_adjustments(
            &mut read_back,
            LensLookup::Fresh,
            &exif,
            Some(&db),
            source,
        );
        assert!(read_back.get("lensModel").is_none());
        assert!(read_back.get("lensDistortionParams").is_none());
    }
}
