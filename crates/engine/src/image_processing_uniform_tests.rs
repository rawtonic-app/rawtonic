//! Uniform bytes recorded on origin/main 2cd8c941 before the detail follow-ups
//! and geometry migration. No update mode: later recipe sections reuse these.
//! Fields added since are spliced into the recorded bytes at their offset
//! (`temperature_version`, 0x101 = Temperature and Tint version 1 for these
//! keyless recipes; `vibrance_version`, `structure_version`,
//! `dehaze_version` (1 for them), `airlight` with its padding (0),
//! `luma_nr_noise` and `luma_noise_blocks` with their padding (0) and the
//! B&W Toning table (0) at the end; the colour noise selector of new RAW
//! recipes, `colorNoiseVersion` 12),
//! so every recorded field must still match.
use super::{GlobalAdjustments, get_global_adjustments_from_json};
use std::fmt::Write as _;

#[test]
fn global_adjustments_match_recorded_main_bytes() {
    let fixture: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/global_adjustments.json")).unwrap();
    for case in fixture["cases"].as_array().unwrap() {
        let mut saved = case["recipe"].clone();
        super::translate_tone(&mut saved, case["isRaw"].as_bool().unwrap());
        let uniforms =
            get_global_adjustments_from_json(&saved, case["isRaw"].as_bool().unwrap(), None);
        let mut actual = String::new();
        for byte in bytemuck::bytes_of(&uniforms) {
            write!(actual, "{byte:02x}").unwrap();
        }
        // Fields added after the recording: Temperature's and Tint's
        // versions at their offset, Vibrance's version and the padding at
        // the end (2026-11-08), then Structure's version (2026-11-09),
        // Dehaze's in the padding's place (2026-11-10) and the airlight
        // with its padding (2026-11-12; 0 = unknown, no photo here), and
        // B&W Toning's flag in the padding and its table (2026-11-24; off),
        // then the luminance noise reduction's own level and its block-level
        // flag with their padding (2026-11-29; 0 for these keyless recipes).
        let recorded = case["uniformHex"].as_str().unwrap();
        let at = 2 * std::mem::offset_of!(GlobalAdjustments, temperature_version);
        let mut expected_added = String::new();
        for byte in bytemuck::bytes_of(&[uniforms.vibrance_version, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0]) {
            write!(expected_added, "{byte:02x}").unwrap();
        }
        expected_added.push_str(&"00".repeat(16 * crate::bw_toning::BW_TONING_LUT_SIZE));
        let mut expected = format!(
            "{}{}{}{}",
            &recorded[..at],
            "01010000",
            &recorded[at..],
            expected_added
        );
        // A new RAW recipe that leaves the colour noise reduction to its
        // default takes the newest filter: recorded at version 11 (selector
        // 10), `colorNoiseVersion` 12 since 2026-11-28 (selector 11). A saved
        // one keeps 11 (`color_noise::KEYLESS_EDIT_VERSION`).
        let recipe = &case["recipe"];
        if case["isRaw"].as_bool().unwrap()
            && recipe.get("colorNoiseReduction").is_none()
            && recipe.get("colorNoiseVersion").is_none()
            && super::is_new_recipe(recipe)
        {
            let at = 2 * std::mem::offset_of!(GlobalAdjustments, color_noise);
            let mut selector = String::new();
            for byte in 11.0f32.to_le_bytes() {
                write!(selector, "{byte:02x}").unwrap();
            }
            assert_eq!(&expected[at..at + 8], "00002041", "{}", case["name"]);
            expected.replace_range(at..at + 8, &selector);
        }
        // The file marker no longer occupies a uniform. The matrix stays aligned.
        let at = 2 * std::mem::offset_of!(GlobalAdjustments, baseline_exposure);
        expected.replace_range(at..at + 8, "");
        let pad = 2 * std::mem::offset_of!(GlobalAdjustments, _pad_agx);
        expected.insert_str(pad, "00000000");
        assert_eq!(
            actual, expected,
            "{}: uniforms changed from main {}",
            case["name"], fixture["baseline"]
        );
    }
}
