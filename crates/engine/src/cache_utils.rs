use image::DynamicImage;
use rawtonic_recipe::effects;
use rawtonic_recipe::geometry;
use rawtonic_recipe::lens;
use rawtonic_recipe::masks;
use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

pub const GEOMETRY_KEYS: &[&str] = &[
    geometry::TRANSFORM_DISTORTION.name(),
    geometry::PERSPECTIVE_FOCAL_LENGTH.name(),
    geometry::TRANSFORM_VERTICAL.name(),
    geometry::TRANSFORM_HORIZONTAL.name(),
    geometry::TRANSFORM_ROTATE.name(),
    geometry::TRANSFORM_ASPECT.name(),
    geometry::TRANSFORM_SCALE.name(),
    geometry::TRANSFORM_X_OFFSET.name(),
    geometry::TRANSFORM_Y_OFFSET.name(),
    lens::DISTORTION_AMOUNT.name(),
    lens::VIGNETTE_AMOUNT.name(),
    lens::MANUAL_VIGNETTE_AMOUNT.name(),
    lens::MANUAL_VIGNETTE_MIDPOINT.name(),
    lens::TCA_AMOUNT.name(),
    lens::DISTORTION_PARAMS.into_name(),
    lens::CORRECTION_MODE.into_name(),
    lens::MAKER.into_name(),
    lens::MODEL.into_name(),
    lens::DISTORTION_ENABLED.name(),
    lens::TCA_ENABLED.name(),
    lens::AUTO_CHROMATIC_ABERRATION.name(),
    lens::AUTO_CA_VERSION.name(),
    "fringeVersion",
    lens::VIGNETTE_ENABLED.name(),
    geometry::GUIDED_PERSPECTIVE.into_name(),
];

pub fn calculate_geometry_hash(adjustments: &serde_json::Value) -> u64 {
    let mut hasher = DefaultHasher::new();

    if let Some(patches) = adjustments.get("aiPatches") {
        patches.to_string().hash(&mut hasher);
    }
    if let Some(eyes) = adjustments.get("redEyes") {
        eyes.to_string().hash(&mut hasher);
    }
    if let Some(spots) = adjustments.get("spots") {
        spots.to_string().hash(&mut hasher);
    }
    if let Some(retouch) = adjustments.get("faceRetouch") {
        retouch.to_string().hash(&mut hasher);
    }

    for key in GEOMETRY_KEYS {
        if let Some(val) = adjustments.get(key) {
            key.hash(&mut hasher);
            val.to_string().hash(&mut hasher);
        }
    }
    // The frame of the RAW developed (ADR 0020): a base of another frame is
    // another base (absent on edits from before it, whose hash stays).
    if let Some(frame) = adjustments.get(crate::source_frame::KEY) {
        crate::source_frame::KEY.hash(&mut hasher);
        frame.to_string().hash(&mut hasher);
    }
    hash_resampling(adjustments, &mut hasher);
    hash_negative(adjustments, &mut hasher);

    hasher.finish()
}

/// The film negative conversion runs on the base (`negative::apply_for_recipe`);
/// recipes without it leave the hash as it was.
fn hash_negative(adjustments: &serde_json::Value, hasher: &mut DefaultHasher) {
    if let Some(negative) = crate::negative::settings(adjustments) {
        crate::negative::KEY.hash(hasher);
        serde_json::to_string(&negative)
            .unwrap_or_default()
            .hash(hasher);
    }
}

/// The warps' and straightening's resampling differs by render version
/// (`GeometryParams::keep_negative`); version 1 leaves the hash as it was.
fn hash_resampling(adjustments: &serde_json::Value, hasher: &mut DefaultHasher) {
    let render = crate::recipe_versions::RenderVersion::of(adjustments);
    if render.keeps_negative() {
        (crate::image_processing::RENDER_VERSION_KEY, render.get()).hash(hasher);
    }
}

pub fn calculate_patched_warped_hash(adjustments: &serde_json::Value) -> u64 {
    let mut hasher = DefaultHasher::new();

    calculate_geometry_hash(adjustments).hash(&mut hasher);

    let effects_visible = adjustments
        .get("sectionVisibility")
        .and_then(|v| v.get("effects"))
        .and_then(|s| s.as_bool())
        .unwrap_or(true);

    let blur_enabled = effects_visible
        && adjustments[effects::LENS_BLUR_ENABLED.name()]
            .as_bool()
            .unwrap_or(false);
    blur_enabled.hash(&mut hasher);

    if blur_enabled {
        let blur_keys = [
            effects::LENS_BLUR_AMOUNT.name(),
            effects::LENS_BLUR_DIFFUSION.name(),
            effects::LENS_BLUR_SHAPE.name(),
            effects::LENS_BLUR_MIN_DEPTH.name(),
            effects::LENS_BLUR_MAX_DEPTH.name(),
            effects::LENS_BLUR_MIN_FADE.name(),
            effects::LENS_BLUR_MAX_FADE.name(),
            effects::LENS_BLUR_DEPTH_MAP.into_name(),
        ];

        for key in blur_keys {
            if let Some(val) = adjustments.get(key) {
                key.hash(&mut hasher);
                val.to_string().hash(&mut hasher);
            }
        }
    }

    hasher.finish()
}

pub fn calculate_thumbnail_base_hash(adjustments: &serde_json::Value) -> u64 {
    let mut hasher = DefaultHasher::new();

    calculate_patched_warped_hash(adjustments).hash(&mut hasher);

    adjustments[geometry::ORIENTATION_STEPS.name()]
        .as_u64()
        .unwrap_or(0)
        .hash(&mut hasher);

    hasher.finish()
}

/// Key of the uncropped preview's base (the photo before its geometry), so
/// crop-mode geometry changes reuse it. Leaves the crop and the geometry out
/// unless the base carries retouching placed in the mask frame (patches,
/// spots, face retouch), which moves with the geometry, or a film negative
/// (its conversion corrects the lens vignetting on the scan).
pub fn calculate_visual_hash(path: &str, adjustments: &serde_json::Value) -> u64 {
    let mut hasher = DefaultHasher::new();
    path.hash(&mut hasher);
    let placed = crate::image_loader::has_base_retouch(adjustments)
        || crate::negative::is_active(adjustments);

    if let Some(obj) = adjustments.as_object() {
        for (key, value) in obj {
            let geometry = GEOMETRY_KEYS.contains(&key.as_str())
                || [
                    geometry::ROTATION.name(),
                    geometry::ORIENTATION_STEPS.name(),
                    geometry::FLIP_HORIZONTAL.name(),
                    geometry::FLIP_VERTICAL.name(),
                ]
                .contains(&key.as_str());
            if key == geometry::CROP.name() || (geometry && !placed) {
                continue;
            }
            key.hash(&mut hasher);
            hash_render_value(value, &mut hasher);
        }
    }

    hasher.finish()
}

pub fn calculate_transform_hash(adjustments: &serde_json::Value) -> u64 {
    let mut hasher = DefaultHasher::new();

    let orientation_steps = adjustments[geometry::ORIENTATION_STEPS.name()]
        .as_u64()
        .unwrap_or(0);
    orientation_steps.hash(&mut hasher);

    let rotation = adjustments[geometry::ROTATION.name()]
        .as_f64()
        .unwrap_or(0.0);
    (rotation.to_bits()).hash(&mut hasher);

    let flip_h = adjustments[geometry::FLIP_HORIZONTAL.name()]
        .as_bool()
        .unwrap_or(false);
    flip_h.hash(&mut hasher);

    let flip_v = adjustments[geometry::FLIP_VERTICAL.name()]
        .as_bool()
        .unwrap_or(false);
    flip_v.hash(&mut hasher);

    let effects_visible = adjustments
        .get("sectionVisibility")
        .and_then(|v| v.get("effects"))
        .and_then(|s| s.as_bool())
        .unwrap_or(true);

    let blur_enabled = effects_visible
        && adjustments[effects::LENS_BLUR_ENABLED.name()]
            .as_bool()
            .unwrap_or(false);
    blur_enabled.hash(&mut hasher);
    if blur_enabled {
        if let Some(val) = adjustments.get(effects::LENS_BLUR_AMOUNT.name()) {
            hash_render_value(val, &mut hasher);
        }
        if let Some(val) = adjustments.get(effects::LENS_BLUR_DIFFUSION.name()) {
            hash_render_value(val, &mut hasher);
        }
        if let Some(val) = adjustments.get(effects::LENS_BLUR_SHAPE.name()) {
            val.as_str().unwrap_or("").hash(&mut hasher);
        }
        if let Some(val) = adjustments.get(effects::LENS_BLUR_MIN_DEPTH.name()) {
            hash_render_value(val, &mut hasher);
        }
        if let Some(val) = adjustments.get(effects::LENS_BLUR_MAX_DEPTH.name()) {
            hash_render_value(val, &mut hasher);
        }
        if let Some(val) = adjustments.get(effects::LENS_BLUR_MIN_FADE.name()) {
            hash_render_value(val, &mut hasher);
        }
        if let Some(val) = adjustments.get(effects::LENS_BLUR_MAX_FADE.name()) {
            hash_render_value(val, &mut hasher);
        }
        if let Some(val) = adjustments.get(effects::LENS_BLUR_DEPTH_MAP.into_name()) {
            val.as_str().unwrap_or("").len().hash(&mut hasher);
        }
    }

    if let Some(crop_val) = adjustments.get(geometry::CROP.name())
        && !crop_val.is_null()
    {
        hash_render_value(crop_val, &mut hasher);
    }

    for key in GEOMETRY_KEYS {
        if let Some(val) = adjustments.get(key) {
            key.hash(&mut hasher);
            hash_render_value(val, &mut hasher);
        }
    }
    hash_resampling(adjustments, &mut hasher);
    hash_negative(adjustments, &mut hasher);

    if let Some(eyes) = adjustments.get("redEyes") {
        hash_render_value(eyes, &mut hasher);
    }
    if let Some(spots) = adjustments.get("spots") {
        hash_render_value(spots, &mut hasher);
    }
    if let Some(retouch) = adjustments.get("faceRetouch") {
        hash_render_value(retouch, &mut hasher);
    }

    if let Some(patches_val) = adjustments.get("aiPatches")
        && let Some(patches_arr) = patches_val.as_array()
    {
        patches_arr.len().hash(&mut hasher);

        for patch in patches_arr {
            if let Some(id) = patch.get("id").and_then(|v| v.as_str()) {
                id.hash(&mut hasher);
            }

            let is_visible = patch
                .get("visible")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            is_visible.hash(&mut hasher);

            if let Some(patch_data) = patch.get("patchData") {
                let color_len = patch_data
                    .get("color")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .len();
                color_len.hash(&mut hasher);

                let mask_len = patch_data
                    .get("mask")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .len();
                mask_len.hash(&mut hasher);
            } else {
                let data_len = patch
                    .get("patchDataBase64")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .len();
                data_len.hash(&mut hasher);
            }

            if let Some(sub_masks_val) = patch.get(masks::SUB_MASKS.name()) {
                hash_render_value(sub_masks_val, &mut hasher);
            }

            let invert = patch
                .get("invert")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            invert.hash(&mut hasher);
        }
    }

    hasher.finish()
}

/// Hash a transient render key without serializing large bitmap strings.
/// Type tags distinguish integer and floating-point recipe values; floats
/// keep their signed zero. Persisted thumbnail keys use their existing hash.
pub fn hash_render_value(value: &serde_json::Value, hasher: &mut impl Hasher) {
    use serde_json::Value;
    std::mem::discriminant(value).hash(hasher);
    match value {
        Value::Null => {}
        Value::Bool(value) => value.hash(hasher),
        Value::Number(value) => {
            if let Some(integer) = value.as_u64() {
                0u8.hash(hasher);
                integer.hash(hasher);
            } else if let Some(integer) = value.as_i64() {
                1u8.hash(hasher);
                integer.hash(hasher);
            } else {
                2u8.hash(hasher);
                value.as_f64().map(f64::to_bits).hash(hasher);
            }
        }
        Value::String(value) => value.hash(hasher),
        Value::Array(values) => {
            values.len().hash(hasher);
            for value in values {
                hash_render_value(value, hasher);
            }
        }
        Value::Object(values) => {
            values.len().hash(hasher);
            for (key, value) in values {
                key.hash(hasher);
                hash_render_value(value, hasher);
            }
        }
    }
}

pub fn calculate_full_job_hash(path: &str, adjustments: &serde_json::Value) -> u64 {
    let mut hasher = DefaultHasher::new();
    path.hash(&mut hasher);
    hash_render_value(adjustments, &mut hasher);
    hasher.finish()
}

/// Decoded RAWs are the largest retained buffers: 32-bit RGB, 12 bytes per
/// pixel (about 290 MB at 24 MP, 600 MB at 50 MP). The budget includes the open
/// photograph, which the editor holds anyway, so the one just left normally
/// stays cached for quick back-and-forth while older ones are decoded again.
const DECODED_CACHE_BYTES: usize = 768 * 1024 * 1024;

/// A kept decode with its EXIF and its measures.
pub type MeasuredDecode = (
    Arc<DynamicImage>,
    HashMap<String, String>,
    Option<crate::image_loader::DecodeMeasures>,
);

pub struct DecodedImageCache {
    capacity: usize,
    byte_budget: usize,
    items: Vec<(String, Arc<DynamicImage>, HashMap<String, String>)>,
    /// The measures of each kept decode (`image_loader::DecodeMeasures`),
    /// by its key.
    measures: HashMap<String, crate::image_loader::DecodeMeasures>,
}

impl DecodedImageCache {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity,
            // Count alone permits several gigabytes of retained 32-bit RAW pixels.
            byte_budget: DECODED_CACHE_BYTES,
            items: Vec::with_capacity(capacity),
            measures: HashMap::new(),
        }
    }

    pub fn set_capacity(&mut self, capacity: usize) {
        self.capacity = capacity;
        while self.items.len() > self.capacity {
            self.items.remove(0);
        }
        self.forget_dropped_measures();
    }

    pub fn get(&mut self, path: &str) -> Option<(Arc<DynamicImage>, HashMap<String, String>)> {
        if let Some(pos) = self.items.iter().position(|(p, _, _)| p == path) {
            let item = self.items.remove(pos);
            let result = (item.1.clone(), item.2.clone());
            self.items.push(item);
            Some(result)
        } else {
            None
        }
    }

    /// `get` with the measures of the decode kept (None when none were
    /// measured: a fast development, a non-RAW).
    pub fn get_measured(&mut self, path: &str) -> Option<MeasuredDecode> {
        let (image, exif) = self.get(path)?;
        Some((image, exif, self.measures.get(path).copied()))
    }

    /// Pixel storage referenced by this cache (other viewer buffers excluded).
    pub fn retained_bytes(&self) -> usize {
        self.items
            .iter()
            .map(|(_, image, _)| image.as_bytes().len())
            .sum()
    }

    /// Pixel storage only this cache holds: what `clear` gives back (a
    /// decode the open photograph or a mask run also holds stays).
    pub fn releasable_bytes(&self) -> usize {
        self.items
            .iter()
            .filter(|(_, image, _)| Arc::strong_count(image) == 1)
            .map(|(_, image, _)| image.as_bytes().len())
            .sum()
    }

    pub fn clear(&mut self) {
        self.items.clear();
        self.measures.clear();
    }

    fn forget_dropped_measures(&mut self) {
        let items = &self.items;
        self.measures
            .retain(|key, _| items.iter().any(|(path, _, _)| path == key));
    }

    /// Before decoding an uncached image, evict entries that could not stay
    /// beside a new image the size of the most recent one, so their memory is
    /// free during the decode peak rather than only after it. Photographs from
    /// one camera are similar in size; a smaller one simply keeps less here.
    pub fn make_room_for_next(&mut self) {
        let Some(expected) = self.items.last().map(|(_, img, _)| img.as_bytes().len()) else {
            return;
        };
        let mut retained: usize = self
            .items
            .iter()
            .map(|(_, img, _)| img.as_bytes().len())
            .sum();
        while !self.items.is_empty() && retained + expected > self.byte_budget {
            retained -= self.items.remove(0).1.as_bytes().len();
        }
        self.forget_dropped_measures();
    }

    pub fn insert(
        &mut self,
        path: String,
        image: Arc<DynamicImage>,
        exif: HashMap<String, String>,
        measures: Option<crate::image_loader::DecodeMeasures>,
    ) {
        if let Some(pos) = self.items.iter().position(|(p, _, _)| *p == path) {
            self.items.remove(pos);
        }
        self.measures.remove(&path);
        let bytes = image.as_bytes().len();
        if self.capacity == 0 || bytes > self.byte_budget {
            // The new image stays open regardless, so nothing else fits beside it.
            self.clear();
            return;
        }
        let mut retained_bytes: usize = self
            .items
            .iter()
            .map(|(_, img, _)| img.as_bytes().len())
            .sum();
        while self.items.len() >= self.capacity || retained_bytes + bytes > self.byte_budget {
            retained_bytes -= self.items.remove(0).1.as_bytes().len();
        }
        if let Some(measures) = measures {
            self.measures.insert(path.clone(), measures);
        }
        self.items.push((path, image, exif));
        self.forget_dropped_measures();
    }
}

#[cfg(test)]
mod resampling_hash_tests {
    use super::*;

    /// Warped and transformed pixels resample by render version: caches of
    /// one are not the other's; version 1 (or no key) hashes as before.
    #[test]
    fn render_keys_distinguish_json_numbers_with_different_representations() {
        let hash = |number| calculate_full_job_hash("photo", &serde_json::json!({"value": number}));
        assert_ne!(hash(serde_json::json!(1)), hash(serde_json::json!(1.0)));
        assert_ne!(hash(serde_json::json!(0.0)), hash(serde_json::json!(-0.0)));
    }

    #[test]
    fn geometry_and_transform_hashes_tell_render_versions_apart() {
        let recipe = |version: Option<u64>| {
            let mut recipe = serde_json::json!({"rotation": 2.0,
                "lensDistortionParams": {"k1": 0.01}, "lensCorrectionMode": "manual"});
            if let Some(version) = version {
                recipe["renderVersion"] = serde_json::json!(version);
            }
            recipe
        };
        for hash in [calculate_geometry_hash, calculate_transform_hash] {
            let mut calibrated = recipe(None);
            calibrated["perspectiveFocalLength"] = 174.into();
            assert_ne!(hash(&recipe(None)), hash(&calibrated));
            assert_eq!(hash(&recipe(None)), hash(&recipe(Some(1))));
            assert_ne!(hash(&recipe(Some(1))), hash(&recipe(Some(2))));
        }
    }
}

#[cfg(test)]
mod decoded_cache_tests {
    use super::*;

    #[test]
    fn cache_evicts_by_bytes_in_lru_order_and_handles_disabled_or_oversized_entries() {
        let mut cache = DecodedImageCache::new(5);
        cache.byte_budget = 24;
        let image = Arc::new(DynamicImage::new_rgb8(2, 2)); // 12 bytes
        for key in ["a", "b"] {
            cache.insert(key.into(), image.clone(), HashMap::new(), None);
        }
        assert!(cache.get("a").is_some());
        cache.insert("c".into(), image.clone(), HashMap::new(), None);
        assert!(cache.get("b").is_none());
        assert!(cache.get("a").is_some());
        assert!(cache.get("c").is_some());
        // An image larger than the budget is not cached, and since it is the
        // open photograph nothing else may be kept beside it.
        cache.insert(
            "large".into(),
            Arc::new(DynamicImage::new_rgb8(3, 3)),
            HashMap::new(),
            None,
        );
        assert!(cache.get("large").is_none());
        assert!(cache.items.is_empty());
        cache.insert("a".into(), image.clone(), HashMap::new(), None);
        cache.set_capacity(0);
        cache.insert("disabled".into(), image, HashMap::new(), None);
        assert!(cache.items.is_empty());
    }

    #[test]
    fn each_kept_decode_keeps_its_own_measures() {
        use crate::image_loader::DecodeMeasures;
        let mut cache = DecodedImageCache::new(2);
        let image = Arc::new(DynamicImage::new_rgb8(2, 2));
        let measures = |level| DecodeMeasures {
            noise_level: Some(level),
            block_noise_level: Some(level),
            image_key: Some([0.1, level, 0.05]),
            airlight: Some(level),
        };
        // Two decodes of one file for two recipes.
        cache.insert(
            "A.RAF".into(),
            image.clone(),
            HashMap::new(),
            Some(measures(0.01)),
        );
        cache.insert(
            "A.RAF\u{1}v".into(),
            image.clone(),
            HashMap::new(),
            Some(measures(0.03)),
        );
        assert_eq!(cache.get_measured("A.RAF").unwrap().2, Some(measures(0.01)));
        assert_eq!(
            cache.get_measured("A.RAF\u{1}v").unwrap().2,
            Some(measures(0.03))
        );
        // Replaced without measures (a non-RAW), evicted, cleared: none left.
        cache.insert("A.RAF".into(), image.clone(), HashMap::new(), None);
        assert_eq!(cache.get_measured("A.RAF").unwrap().2, None);
        cache.insert(
            "B.RAF".into(),
            image.clone(),
            HashMap::new(),
            Some(measures(0.02)),
        );
        cache.insert("C.RAF".into(), image, HashMap::new(), Some(measures(0.04)));
        assert!(cache.get_measured("A.RAF\u{1}v").is_none());
        assert_eq!(cache.measures.len(), 2);
        cache.clear();
        assert!(cache.measures.is_empty());
    }

    #[test]
    fn budget_counts_the_open_photograph_and_keeps_the_previous_one_when_it_fits() {
        let mut cache = DecodedImageCache::new(5);
        // 24 MP and 33 MP RAWs at 12 bytes per pixel against the real budget.
        let megapixels = |mp: u32| Arc::new(DynamicImage::new_rgb32f(mp * 1000, 1000));
        cache.insert("a7iii-1".into(), megapixels(24), HashMap::new(), None);
        cache.insert("a7iii-2".into(), megapixels(24), HashMap::new(), None);
        cache.insert("a7iv".into(), megapixels(33), HashMap::new(), None);
        assert!(cache.get("a7iii-1").is_none(), "older RAW evicted");
        assert!(cache.get("a7iii-2").is_some(), "previous RAW kept");
        assert!(cache.get("a7iv").is_some(), "open RAW cached");
        // A 50 MP RAW alone fills the budget.
        cache.insert("fc9313".into(), megapixels(50), HashMap::new(), None);
        assert!(cache.get("fc9313").is_some());
        assert_eq!(cache.items.len(), 1);
        cache.insert("fc9313-large".into(), megapixels(70), HashMap::new(), None);
        assert!(cache.items.is_empty());
    }

    #[test]
    fn room_is_made_before_decoding_when_a_similar_image_would_not_fit() {
        let mut cache = DecodedImageCache::new(5);
        let megapixels = |mp: u32| Arc::new(DynamicImage::new_rgb32f(mp * 1000, 1000));
        cache.make_room_for_next();
        assert!(cache.items.is_empty());
        // A 24 MP photo can stay beside another 24 MP decode.
        cache.insert("a7iii-1".into(), megapixels(24), HashMap::new(), None);
        cache.make_room_for_next();
        assert!(cache.get("a7iii-1").is_some());
        // Three 12 MP photos and one more fit together.
        let mut small = DecodedImageCache::new(5);
        for key in ["a", "b", "c"] {
            small.insert(key.into(), megapixels(12), HashMap::new(), None);
        }
        small.make_room_for_next();
        assert_eq!(small.items.len(), 3);
        // A 50 MP photo cannot stay beside another 50 MP decode: free it first.
        cache.insert("fc9313-1".into(), megapixels(50), HashMap::new(), None);
        assert_eq!(cache.items.len(), 1);
        cache.make_room_for_next();
        assert!(cache.items.is_empty());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_uncropped_base_follows_the_geometry_only_with_placed_retouching() {
        let turned = |recipe: &serde_json::Value| {
            let mut turned = recipe.clone();
            turned["rotation"] = json!(2.5);
            turned["orientationSteps"] = json!(1);
            turned["lensDistortionAmount"] = json!(40);
            turned["crop"] = json!({"x": 10.0, "y": 10.0, "width": 100.0, "height": 80.0});
            turned
        };
        // Without retouching the base is the same whatever the geometry.
        let plain = json!({"exposure": 0.5});
        assert_eq!(
            calculate_visual_hash("/a.CR3", &plain),
            calculate_visual_hash("/a.CR3", &turned(&plain))
        );
        // A spot sits in the mask frame: turning the photo moves it on the base.
        let spotted = json!({"exposure": 0.5, "spots": [{"x": 40.0, "y": 30.0, "radius": 8.0,
            "sourceX": 60.0, "sourceY": 30.0}]});
        assert_ne!(
            calculate_visual_hash("/a.CR3", &spotted),
            calculate_visual_hash("/a.CR3", &turned(&spotted))
        );
        // The crop alone still reuses it.
        let mut cropped = spotted.clone();
        cropped["crop"] = json!({"x": 1.0, "y": 2.0, "width": 50.0, "height": 40.0});
        assert_eq!(
            calculate_visual_hash("/a.CR3", &spotted),
            calculate_visual_hash("/a.CR3", &cropped)
        );
    }

    #[test]
    fn geometry_and_transform_hashes_follow_the_negative_conversion() {
        let plain = json!({"rotation": 2.0});
        let negative = |exposure: f64, enabled: bool| {
            let mut recipe = plain.clone();
            recipe["negative"] = json!({"version": 1, "enabled": enabled,
                "base": [0.8, 0.5, 0.3], "highlight": [0.1, 0.05, 0.02], "exposure": exposure});
            recipe
        };
        for hash in [
            calculate_geometry_hash,
            calculate_transform_hash,
            calculate_patched_warped_hash,
        ] {
            assert_eq!(hash(&plain), hash(&negative(0.0, false)));
            assert_ne!(hash(&plain), hash(&negative(0.0, true)));
            assert_ne!(hash(&negative(0.0, true)), hash(&negative(0.5, true)));
        }
        let vignette = |amount: f64| {
            let mut recipe = negative(0.0, true);
            recipe["lensVignetteAmount"] = json!(amount);
            recipe
        };
        assert_ne!(
            calculate_visual_hash("/a.CR3", &vignette(50.0)),
            calculate_visual_hash("/a.CR3", &vignette(100.0))
        );
        let mut plain_vignette = plain.clone();
        plain_vignette["lensVignetteAmount"] = json!(50.0);
        assert_eq!(
            calculate_visual_hash("/a.CR3", &plain),
            calculate_visual_hash("/a.CR3", &plain_vignette)
        );
    }
}
