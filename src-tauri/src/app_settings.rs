use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use crate::state::develop::DevelopSession;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::{AppHandle, Emitter, Manager};

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct SortCriteria {
    pub key: String,
    pub order: String,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct FilterCriteria {
    pub rating: i8,
    pub raw_status: String,
    #[serde(default)]
    pub edited_status: Option<String>,
    #[serde(default)]
    pub colors: Vec<String>,
}

impl Default for FilterCriteria {
    fn default() -> Self {
        Self {
            rating: 0,
            raw_status: "all".to_string(),
            edited_status: Some("all".to_string()),
            colors: Vec::new(),
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct FolderTreeSort {
    pub key: String,
    pub order: String,
}

impl Default for FolderTreeSort {
    fn default() -> Self {
        Self {
            key: "name".to_string(),
            order: "asc".to_string(),
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct LastFolderState {
    #[serde(default)]
    pub current_folder_path: Option<String>,
    #[serde(default)]
    pub expanded_folders: Vec<String>,
    #[serde(default)]
    pub active_album_id: Option<String>,
    #[serde(default)]
    pub expanded_album_groups: Vec<String>,
    /// The library the view belongs to; a view is only restored in it.
    #[serde(default)]
    pub session_directory: Option<String>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct MyLens {
    pub maker: String,
    pub model: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct CustomAspectRatio {
    pub width: f64,
    pub height: f64,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum PasteMode {
    Merge,
    Replace,
}

pub fn all_available_adjustments() -> HashSet<String> {
    [
        "exposure",
        "brightness",
        "contrast",
        "curves",
        "pointCurves",
        "parametricCurve",
        "curveMode",
        "highlights",
        "shadows",
        "whites",
        "blacks",
        "toneMapper",
        "temperature",
        "tint",
        "saturation",
        "vibrance",
        "hsl",
        "hue",
        "colorGrading",
        "colorCalibration",
        "clarity",
        "structure",
        "dehaze",
        "sharpness",
        "sharpnessThreshold",
        "centré",
        "lumaNoiseReduction",
        "colorNoiseReduction",
        "chromaticAberrationRedCyan",
        "chromaticAberrationBlueYellow",
        "vignetteAmount",
        "vignetteFeather",
        "vignetteMidpoint",
        "vignetteRoundness",
        "grainAmount",
        "grainRoughness",
        "grainSize",
        "lutIntensity",
        "lutName",
        "lutPath",
        "lutSize",
        "lutData",
        "lutIsSceneReferred",
        "lutVersion",
        "glowAmount",
        "halationAmount",
        "flareAmount",
        "crop",
        "aspectRatio",
        "rotation",
        "flipHorizontal",
        "flipVertical",
        "orientationSteps",
        "transformDistortion",
        "perspectiveFocalLength",
        "transformVertical",
        "transformHorizontal",
        "transformRotate",
        "transformAspect",
        "transformScale",
        "transformXOffset",
        "transformYOffset",
        "masks",
        "lensCorrectionMode",
        "lensMaker",
        "lensModel",
        "lensDistortionAmount",
        "lensVignetteAmount",
        "lensManualVignetteAmount",
        "lensManualVignetteMidpoint",
        "lensTcaAmount",
        "lensDistortionEnabled",
        "lensTcaEnabled",
        "lensVignetteEnabled",
        "guidedPerspective",
        "diffractionCorrection",
        "diffractionVersion",
        "autoChromaticAberration",
        "cameraCaVersion",
        "cameraGeometryVersion",
        "autoCaVersion",
        // Rawtonic's own tools. Keep this list equal to the frontend's
        // ADJUSTMENT_GROUPS (src/utils/adjustments.ts); a vitest compares them.
        "baseCurve",
        "cameraProfile",
        "levels",
        "regionCurve",
        "whiteBalance",
        "wbTemperature",
        "wbTint",
        "colorRanges",
        "blackAndWhite",
        "blackAndWhiteToning",
        "grayMixer",
        "sharpnessFalloff",
        "sharpenRadius",
        "sharpenDetail",
        "sharpenMasking",
        "sharpenVersion",
        "lumaNoiseDetail",
        "lumaNoiseContrast",
        "colorNoiseDetail",
        "colorNoiseSmoothness",
        "colorNoiseVersion",
        "lumaNoiseVersion",
        "toneVersion",
        "clarityVersion",
        "temperatureVersion",
        "tintVersion",
        "vibranceVersion",
        "structureVersion",
        "dehazeVersion",
        "aiDenoise",
        "aiDenoiseVersion",
        "aiDenoiseQuality",
        "defringePurpleAmount",
        "defringePurpleHueLo",
        "defringePurpleHueHi",
        "defringeGreenAmount",
        "defringeGreenHueLo",
        "defringeGreenHueHi",
        "moireAmount",
        "moirePattern",
        "fringeVersion",
        "defringeVersion",
        "manualCaVersion",
        "bwVersion",
        "hslVersion",
        "colorGradingVersion",
        "vignetteStyle",
        "vignetteHighlights",
        "grainStructure",
        "grainVersion",
        "grainColor",
        "relightLights",
        "relightDepthAmount",
        "relightSkinReflections",
        "relightOriginalLight",
        "negative",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

/// Copy/paste keys added later that belong to an existing key's tool:
/// (key, the key whose choice it follows when settings are migrated).
const TRAVELS_WITH: &[(&str, &str)] = &[
    ("lutVersion", "lutPath"),
    ("manualCaVersion", "chromaticAberrationRedCyan"),
];

pub fn default_included_adjustments() -> HashSet<String> {
    let mut defaults = all_available_adjustments();

    let off_by_default = [
        "crop",
        "aspectRatio",
        "rotation",
        "flipHorizontal",
        "flipVertical",
        "orientationSteps",
        "transformDistortion",
        "perspectiveFocalLength",
        "transformVertical",
        "transformHorizontal",
        "transformRotate",
        "transformAspect",
        "transformScale",
        "transformXOffset",
        "transformYOffset",
        "masks",
        "lensCorrectionMode",
        "lensMaker",
        "lensModel",
        "lensDistortionAmount",
        "lensVignetteAmount",
        "lensManualVignetteAmount",
        "lensManualVignetteMidpoint",
        "lensTcaAmount",
        "lensDistortionEnabled",
        "lensTcaEnabled",
        "lensVignetteEnabled",
        "guidedPerspective",
        "diffractionCorrection",
        "diffractionVersion",
        "autoChromaticAberration",
        "cameraCaVersion",
        "cameraGeometryVersion",
        "autoCaVersion",
    ];

    for item in off_by_default.iter() {
        defaults.remove(*item);
    }

    defaults
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct CopyPasteSettings {
    pub mode: PasteMode,
    #[serde(default = "default_included_adjustments")]
    pub included_adjustments: HashSet<String>,
    #[serde(default)]
    pub known_adjustments: HashSet<String>,
    // `autoSync` (never read) was dropped; older files that hold it still
    // load, since unknown keys are ignored here.
}

impl Default for CopyPasteSettings {
    fn default() -> Self {
        Self {
            mode: PasteMode::Merge,
            included_adjustments: default_included_adjustments(),
            known_adjustments: all_available_adjustments(),
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ExportPreset {
    pub id: String,
    pub name: String,
    pub file_format: String,
    pub jpeg_quality: u8,
    pub enable_resize: bool,
    pub resize_mode: String,
    /// Pixels, or megapixels/percent for those modes (fractional megapixels).
    pub resize_value: f64,
    /// The box's other side for the Dimensions mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resize_value2: Option<f64>,
    pub dont_enlarge: bool,
    /// Enlarge 2× with the AI model before the resize (the Studio's form
    /// saves it; it was dropped on save before).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub super_resolution: Option<bool>,
    /// Super Resolution's quality, `"fast"` when chosen; absent = Full
    /// (recipes saved before the choice).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub super_resolution_quality: Option<String>,
    pub keep_metadata: bool,
    pub strip_gps: bool,
    #[serde(default)]
    pub keep_creator_contact: bool,
    /// The name template in the first export tokens (recipes saved before
    /// `name_template`); the Studio translates it when it loads the recipe.
    #[serde(default)]
    pub filename_template: String,
    /// The name template in the naming tokens (`rawtonic_naming`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_template: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sequence_start: Option<u32>,
    pub enable_watermark: bool,
    pub watermark_path: Option<String>,
    pub watermark_anchor: Option<String>,
    pub watermark_scale: u32,
    pub watermark_spacing: u32,
    pub watermark_opacity: u32,
    /// The Studio's text watermark (kind, text, font, colour, shadow).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watermark_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watermark_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watermark_font: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watermark_color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watermark_shadow: Option<bool>,
    #[serde(default)]
    pub export_masks: Option<bool>,
    #[serde(default)]
    pub preserve_folders: Option<bool>,
    #[serde(default)]
    pub enable_pad: Option<bool>,
    #[serde(default)]
    pub pad_ratio_width: Option<f32>,
    #[serde(default)]
    pub pad_ratio_height: Option<f32>,
    #[serde(default)]
    pub pad_color: Option<String>,
    #[serde(default)]
    pub enable_border: Option<bool>,
    #[serde(default)]
    pub border_basis: Option<String>,
    #[serde(default)]
    pub border_horizontal_percent: Option<f32>,
    #[serde(default)]
    pub border_vertical_percent: Option<f32>,
    #[serde(default)]
    pub border_color: Option<String>,
    #[serde(default)]
    pub last_export_path: Option<String>,
    #[serde(default)]
    pub destination_type: Option<String>,
    /// A folder template below the destination (`{job}/{date}/{format}`),
    /// in the naming tokens.
    #[serde(default)]
    pub subfolder: Option<String>,
    /// 8 or 16; the Studio's recipes keep it (it was dropped on save before).
    #[serde(default)]
    pub tiff_bit_depth: Option<u8>,
    #[serde(default)]
    pub preserve_timestamps: Option<bool>,
    /// "If a file exists" ("keepBoth", "skip", "replaceIfChanged"); absent:
    /// keep both.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub existing_files: Option<String>,
    /// JPEG only: limit the whole file to this many kilobytes (1000 bytes);
    /// absent: the quality decides.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_file_kb: Option<u32>,
    /// The Studio's output sharpening (mode, amount, radius, threshold,
    /// print distance and resolution), kept as the form wrote it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_sharpening: Option<serde_json::Value>,
    /// Output colour space ("srgb", "displayP3", "adobeRgb", "proPhoto").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color_space: Option<String>,
    /// Sign a provenance manifest (C2PA) into the files; absent = off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance: Option<bool>,
    /// Name the photo's creator as the manifest's author.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance_author: Option<bool>,
}

pub fn default_export_presets() -> Vec<ExportPreset> {
    vec![
        ExportPreset {
            id: "default-hq".to_string(),
            name: "High Quality".to_string(),
            file_format: "jpeg".to_string(),
            jpeg_quality: 95,
            enable_resize: false,
            resize_mode: "longEdge".to_string(),
            resize_value: 2048.0,
            resize_value2: None,
            dont_enlarge: true,
            super_resolution: None,
            super_resolution_quality: None,
            keep_metadata: true,
            strip_gps: false,
            keep_creator_contact: false,
            provenance: None,
            provenance_author: None,
            filename_template: String::new(),
            name_template: Some("{orig_base}".to_string()),
            sequence_start: None,
            enable_watermark: false,
            watermark_path: None,
            watermark_anchor: Some("bottomRight".to_string()),
            watermark_scale: 10,
            watermark_spacing: 5,
            watermark_opacity: 75,
            export_masks: Some(false),
            preserve_folders: Some(false),
            enable_pad: Some(false),
            pad_ratio_width: Some(1.0),
            pad_ratio_height: Some(1.0),
            pad_color: Some("#ffffff".to_string()),
            enable_border: Some(false),
            border_basis: Some("longEdge".to_string()),
            border_horizontal_percent: Some(2.0),
            border_vertical_percent: Some(2.0),
            border_color: Some("#ffffff".to_string()),
            last_export_path: None,
            destination_type: Some("customFolder".to_string()),
            subfolder: Some("".to_string()),
            tiff_bit_depth: None,
            preserve_timestamps: None,
            existing_files: None,
            max_file_kb: None,
            output_sharpening: None,
            color_space: None,
            watermark_kind: None,
            watermark_text: None,
            watermark_font: None,
            watermark_color: None,
            watermark_shadow: None,
        },
        ExportPreset {
            id: "default-fast".to_string(),
            name: "Fast (Web)".to_string(),
            file_format: "jpeg".to_string(),
            jpeg_quality: 80,
            enable_resize: true,
            resize_mode: "width".to_string(),
            resize_value: 2048.0,
            resize_value2: None,
            dont_enlarge: true,
            super_resolution: None,
            super_resolution_quality: None,
            keep_metadata: false,
            strip_gps: true,
            keep_creator_contact: false,
            provenance: None,
            provenance_author: None,
            filename_template: String::new(),
            name_template: Some("{orig_base}_web".to_string()),
            sequence_start: None,
            enable_watermark: false,
            watermark_path: None,
            watermark_anchor: Some("bottomRight".to_string()),
            watermark_scale: 10,
            watermark_spacing: 5,
            watermark_opacity: 75,
            export_masks: Some(false),
            preserve_folders: Some(false),
            enable_pad: Some(false),
            pad_ratio_width: Some(1.0),
            pad_ratio_height: Some(1.0),
            pad_color: Some("#ffffff".to_string()),
            enable_border: Some(false),
            border_basis: Some("longEdge".to_string()),
            border_horizontal_percent: Some(2.0),
            border_vertical_percent: Some(2.0),
            border_color: Some("#ffffff".to_string()),
            last_export_path: None,
            destination_type: Some("customFolder".to_string()),
            subfolder: Some("".to_string()),
            tiff_bit_depth: None,
            preserve_timestamps: None,
            existing_files: None,
            max_file_kb: None,
            output_sharpening: None,
            color_space: None,
            watermark_kind: None,
            watermark_text: None,
            watermark_font: None,
            watermark_color: None,
            watermark_shadow: None,
        },
    ]
}

#[derive(Serialize, Deserialize, Debug, Clone, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct AdjustmentLayout {
    pub section_order: Vec<String>,
    pub hidden_sections: Vec<String>,
    pub open_sections: BTreeMap<String, bool>,
    pub tool_order: HashMap<String, Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hidden_tools: Option<Vec<String>>,
    pub collapsed_tools: Vec<String>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceState {
    pub left_panel_width: u32,
    pub right_panel_width: u32,
    pub left_top_height: u32,
    pub right_top_height: u32,
    pub panel_layout: HashMap<String, Vec<String>>,
    pub active_panels: HashMap<String, Option<String>>,
    pub panel_switcher_placement: HashMap<String, String>,
}

impl Default for WorkspaceState {
    fn default() -> Self {
        let mut panel_layout = HashMap::new();
        let left_top = vec![
            "metadata".to_string(),
            "folderTree".to_string(),
            "export".to_string(),
        ];

        panel_layout.insert("leftTop".to_string(), left_top);
        panel_layout.insert("leftBottom".to_string(), vec![]);

        panel_layout.insert(
            "rightTop".to_string(),
            vec![
                "adjustments".to_string(),
                "crop".to_string(),
                "masks".to_string(),
                "ai".to_string(),
                "presets".to_string(),
            ],
        );
        panel_layout.insert("rightBottom".to_string(), vec![]);

        let mut active_panels = HashMap::new();
        active_panels.insert("leftTop".to_string(), Some("folderTree".to_string()));
        active_panels.insert("leftBottom".to_string(), None);
        active_panels.insert("rightTop".to_string(), Some("adjustments".to_string()));
        active_panels.insert("rightBottom".to_string(), None);

        let mut panel_switcher_placement = HashMap::new();
        panel_switcher_placement.insert("leftTop".to_string(), "bottom".to_string());
        panel_switcher_placement.insert("leftBottom".to_string(), "bottom".to_string());
        panel_switcher_placement.insert("rightTop".to_string(), "right".to_string());
        panel_switcher_placement.insert("rightBottom".to_string(), "right".to_string());

        Self {
            left_panel_width: 320,
            right_panel_width: 320,
            left_top_height: 450,
            right_top_height: 450,
            panel_layout,
            active_panels,
            panel_switcher_placement,
        }
    }
}

pub fn default_linear_raw_mode() -> String {
    "auto".to_string()
}

pub fn default_tagging_shortcuts_option() -> Option<Vec<String>> {
    Some(vec![
        "portrait".to_string(),
        "landscape".to_string(),
        "architecture".to_string(),
        "travel".to_string(),
        "street".to_string(),
        "family".to_string(),
        "nature".to_string(),
        "food".to_string(),
        "event".to_string(),
    ])
}

pub fn default_open_tree_sections() -> Vec<String> {
    vec!["current".to_string()]
}

/// Remembered brush settings (percent, size in image pixels).
#[derive(Serialize, Deserialize, Debug, Clone, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct BrushDefaults {
    pub size: Option<f64>,
    pub hardness: Option<f64>,
    pub opacity: Option<f64>,
    pub flow: Option<f64>,
}

/// Open tools and tool order in the Library and Develop tool columns.
#[derive(Serialize, Deserialize, Debug, Clone, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct ToolLayout {
    pub open: BTreeMap<String, bool>,
    pub order: BTreeMap<String, Vec<String>>,
    /// Develop slider order per tool or nested control group.
    pub slider_order: BTreeMap<String, Vec<String>>,
    /// Columns that keep one tool open at a time.
    pub solo: BTreeMap<String, bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IngestDialogSize {
    pub width: f64,
    pub height: f64,
    pub maximized: bool,
}

fn deserialize_grid_thumbnail_size<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<f64>, D::Error> {
    Ok(Value::deserialize(deserializer)?.as_f64())
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct AppSettings {
    #[serde(default)]
    pub check_for_updates: Option<bool>,
    #[serde(default)]
    pub update_prereleases: Option<bool>,
    #[serde(default)]
    pub last_update_check: Option<u64>,
    /// The first-start privacy notice was shown (`privacy_notice`; backend-owned).
    #[serde(default)]
    pub privacy_notice_seen: Option<bool>,
    #[serde(default)]
    pub dismissed_update_version: Option<String>,
    /// The version that ran last; a newer one shows its CHANGELOG section once.
    #[serde(default)]
    pub last_run_version: Option<String>,
    /// Show "What's new" after an update (missing: yes).
    #[serde(default)]
    pub show_whats_new: Option<bool>,
    /// Offer to send a crash report after Rawtonic quit unexpectedly
    /// (missing: yes; false: Never, and no crash records are kept).
    #[serde(default)]
    pub crash_reports: Option<bool>,
    /// Send anonymous weekly usage statistics (ADR 0017; missing: off).
    #[serde(default)]
    pub usage_stats: Option<bool>,
    /// The ICC profile file the preview is converted into instead of the
    /// monitor's own (Preferences > Display, Windows; missing: the
    /// system's). Only `persist_monitor_profile` changes it.
    #[serde(default)]
    pub monitor_profile: Option<String>,
    /// Connect Canon cameras on the camera library's untested EOS path to
    /// help test it (Preferences > Tethering; missing: off). Such a body
    /// keeps every photo on its memory card and has nothing freed.
    #[serde(default)]
    pub tether_experimental_canon: Option<bool>,
    /// Open the import dialog with a memory card as its source when the card
    /// is inserted (Preferences > General; missing: on, as Capture One and
    /// Lightroom Classic do by default).
    #[serde(default)]
    pub open_import_on_card: Option<bool>,
    /// Rawtonic's own presets and styles in the presets panel and the tools'
    /// preset menus (missing: shown).
    #[serde(default)]
    pub show_builtin_presets: Option<bool>,
    /// The profile browser's favourites in the order starred, kept like
    /// `favorite_presets` (`camera:<profile>`, `look:builtin:<name>`,
    /// `look:<imported path>`, `bw:<mix id>`; missing: none).
    #[serde(default)]
    pub favorite_profiles: Option<Vec<String>>,
    /// Develop: a rating or flag key steps to the next photograph (missing:
    /// off).
    #[serde(default)]
    pub auto_advance: Option<bool>,
    pub last_root_path: Option<String>,
    #[serde(default)]
    pub root_folders: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recent_libraries: Option<Vec<String>>,
    #[serde(default)]
    pub pinned_folders: Vec<String>,
    pub editor_preview_resolution: Option<u32>,
    #[serde(default)]
    pub small_thumbnail_resolution: Option<u32>,
    #[serde(default)]
    pub medium_thumbnail_resolution: Option<u32>,
    #[serde(default)]
    pub enable_zoom_hifi: Option<bool>,
    #[serde(default)]
    pub use_full_dpi_rendering: Option<bool>,
    #[serde(default)]
    pub high_res_zoom_multiplier: Option<f32>,
    #[serde(default)]
    pub enable_live_previews: Option<bool>,
    #[serde(default)]
    pub live_preview_quality: Option<String>,
    /// Capture One-style mask visibility: "always", "drawing", "grayscale" or "never".
    #[serde(default)]
    pub mask_display: Option<String>,
    /// The visible mode the mask toggle restores after "never" or grayscale.
    #[serde(default)]
    pub mask_display_restore: Option<String>,
    /// Mask overlay colour as "#rrggbb" (Capture One's Mask Color; default red).
    #[serde(default)]
    pub mask_color: Option<String>,
    /// Size of the interface's panels and bars: 1.0 (default), 1.12 or 1.25.
    #[serde(default)]
    pub ui_scale: Option<f64>,
    /// Interface chrome shade; absent or unknown values display as Darkest.
    #[serde(default)]
    pub interface_shade: Option<String>,
    #[serde(default)]
    /// Import window dimensions in CSS px; absent defaults to 90%, capped at 1600 × 1000.
    pub ingest_dialog_size: Option<IngestDialogSize>,
    /// Export window dimensions in CSS px, as the import window's; absent
    /// opens it at 860 × 790 (capped at 90% of the window).
    #[serde(default)]
    pub export_dialog_size: Option<IngestDialogSize>,
    /// Mask overlay opacity in percent, 0–100 (default 50, as in Capture One).
    #[serde(default)]
    pub mask_opacity: Option<u32>,
    /// Capture One's "Draw Mask Inside": new radial masks cover the inside
    /// (default) or, when false, the outside.
    #[serde(default)]
    pub radial_draw_inside: Option<bool>,
    /// Crop grid: "always", "drag" (only while the frame is dragged, as in
    /// Capture One; default) or "off".
    #[serde(default)]
    pub crop_grid: Option<String>,
    /// Darkening outside the crop frame in percent (Lightroom's crop
    /// overlay; default 50).
    #[serde(default)]
    pub crop_shade: Option<u32>,
    /// Tool columns: which tools are open (key "<column>/<tool>") and the
    /// user's tool order per column (missing = default order).
    #[serde(default)]
    pub tool_layout: Option<ToolLayout>,
    /// Ids of the favourite presets and styles, in the order starred.
    #[serde(default)]
    pub favorite_presets: Option<Vec<String>>,
    /// The presets panel as a list (missing) or as a grid of the open
    /// photograph with each preset (`"grid"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset_layout: Option<String>,
    /// The default develop settings of photographs without an edit
    /// (Preferences → Develop defaults; `rawtonic_engine::develop_defaults`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub develop_defaults: Option<rawtonic_engine::develop_defaults::DevelopDefaults>,
    /// The brush's last size, hardness, opacity and flow (Capture One keeps
    /// them across photos and launches).
    #[serde(default)]
    pub brush_defaults: Option<BrushDefaults>,
    pub sort_criteria: Option<SortCriteria>,
    pub filter_criteria: Option<FilterCriteria>,
    pub theme: Option<String>,
    #[serde(default)]
    pub font_family: Option<String>,
    pub decorations: Option<bool>,
    pub last_folder_state: Option<LastFolderState>,
    pub ui_visibility: Option<Value>,
    pub enable_ai_tagging: Option<bool>,
    pub tagging_thread_count: Option<u32>,
    #[serde(default = "default_tagging_shortcuts_option")]
    pub tagging_shortcuts: Option<Vec<String>>,
    #[serde(default)]
    pub custom_ai_tags: Option<Vec<String>>,
    #[serde(default)]
    pub ai_tag_count: Option<u32>,
    pub thumbnail_size: Option<String>,
    #[serde(default, deserialize_with = "deserialize_grid_thumbnail_size")]
    pub grid_thumbnail_size: Option<f64>,
    pub thumbnail_aspect_ratio: Option<String>,
    #[serde(default = "default_open_tree_sections")]
    pub open_tree_sections: Vec<String>,
    #[serde(default)]
    pub copy_paste_settings: CopyPasteSettings,
    #[serde(default)]
    pub processing_backend: Option<String>,
    #[serde(default)]
    pub linux_gpu_optimization: Option<bool>,
    /// AI models on a GPU execution provider when one works (None = on).
    #[serde(default)]
    pub ai_gpu: Option<bool>,
    /// The AI Denoise quality (`aiDenoiseQuality`) photos get when AI
    /// Denoise is first turned on: "full", "fast", or None / "auto" for
    /// this machine's (`ai_denoise::default_quality`).
    #[serde(default)]
    pub ai_denoise_default_quality: Option<String>,
    #[serde(default)]
    pub linux_gpu_optimization_migrated_v1: Option<bool>,
    #[serde(default)]
    pub library_view_mode: Option<String>,
    /// Per folder: whether its grid includes its subfolders' photos (the
    /// grid's Include subfolders, remembered per folder).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subfolder_views: Option<BTreeMap<String, bool>>,
    #[serde(default = "default_export_presets")]
    pub export_presets: Vec<ExportPreset>,
    /// Export with Previous: the last export queued per library folder
    /// ("" for none), as the frontend wrote it (src/utils/exportPrevious.ts).
    #[serde(default)]
    pub last_exports: Option<serde_json::Map<String, serde_json::Value>>,
    #[serde(default)]
    pub import_metadata_presets: Vec<rawtonic_ingest::metadata::MetadataPreset>,
    #[serde(default)]
    pub my_lenses: Option<Vec<MyLens>>,
    #[serde(default)]
    pub enable_folder_image_counts: Option<bool>,
    #[serde(default)]
    pub display_edit_icon: Option<bool>,
    #[serde(default = "default_linear_raw_mode")]
    pub linear_raw_mode: String,
    #[serde(default)]
    pub enable_xmp_sync: Option<bool>,
    #[serde(default)]
    pub create_xmp_if_missing: Option<bool>,
    #[serde(default)]
    pub is_waveform_visible: Option<bool>,
    #[serde(default)]
    pub waveform_height: Option<u32>,
    #[serde(default)]
    pub active_waveform_channel: Option<String>,
    /// The vectorscope's zoom (1 or 2); None: 1.
    #[serde(default)]
    pub vectorscope_zoom: Option<u8>,
    /// The vectorscope shows the skin range around its skin line; None: off.
    #[serde(default)]
    pub vectorscope_skin_range: Option<bool>,
    #[serde(default)]
    pub use_wgpu_renderer: Option<bool>,
    /// Legacy "neutral grey canvas" switch, replaced by `viewer_background`
    /// (true → "medium", see `migrate_viewer_background`); read, never written.
    #[serde(default, skip_serializing)]
    pub editor_neutral_grey_bg: Option<bool>,
    /// Develop viewer background around the photograph: black, veryDark,
    /// dark, medium, light or white (src/utils/viewerDisplay.ts); None: dark.
    #[serde(default)]
    pub viewer_background: Option<String>,
    /// Fit leaves a proof margin around the photograph (X).
    #[serde(default)]
    pub viewer_proof_margin: Option<bool>,
    /// The zoom level Z goes to from fit (1 = 100 %, src/utils/viewerDisplay.ts
    /// ZOOM_LEVELS); None: 100 %.
    #[serde(default)]
    pub viewer_zoom_level: Option<f64>,
    /// Proof margin size in % of the viewer's shorter side; None: 6.
    #[serde(default)]
    pub viewer_proof_margin_percent: Option<f32>,
    /// The Develop viewer bar shows R, G, B under the pointer; None: off.
    #[serde(default)]
    pub pointer_readout: Option<bool>,
    /// Show the white balance picker loupe; None: on.
    #[serde(default)]
    pub show_wb_loupe: Option<bool>,
    /// Unit of the pointer readout and the picker loupe: rgb255 or
    /// percent; None: rgb255.
    #[serde(default)]
    pub pointer_readout_unit: Option<String>,
    /// The sample points' readout format: rgb, lab or hsl; None: rgb.
    #[serde(default)]
    pub sample_point_format: Option<String>,
    #[serde(default)]
    pub canvas_input_mode: Option<String>,
    #[serde(default)]
    pub zoom_speed_multiplier: Option<f32>,
    #[serde(default)]
    pub keybinds: HashMap<String, Vec<String>>,
    #[serde(default)]
    pub thumbnail_worker_threads: Option<u32>,
    #[serde(default)]
    pub image_cache_size: Option<u32>,
    #[serde(default)]
    pub thumbnail_cache_limit_gb: Option<u32>,
    #[serde(default)]
    pub ai_cache_limit_gb: Option<u32>,
    #[serde(default)]
    pub tonemapper_override_enabled: Option<bool>,
    #[serde(default)]
    pub default_raw_tonemapper: Option<String>,
    #[serde(default)]
    pub default_non_raw_tonemapper: Option<String>,
    #[serde(default)]
    pub enable_focus_mode: Option<bool>,
    #[serde(default)]
    pub enable_tool_focus_mode: Option<bool>,
    #[serde(default)]
    pub folder_icons: Option<HashMap<String, String>>,
    #[serde(default)]
    pub raw_preprocessing_color_nr: Option<f32>,
    #[serde(default)]
    pub raw_preprocessing_sharpening: Option<f32>,
    #[serde(default)]
    pub apply_preprocessing_to_non_raws: Option<bool>,
    #[serde(default)]
    pub use_apple_raw9: Option<bool>,
    #[serde(default)]
    pub exif_overlay: Option<String>,
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub folder_tree_sort: Option<FolderTreeSort>,
    #[serde(default)]
    pub library_display_mode: Option<String>,
    #[serde(default)]
    pub grouping: Option<String>,
    #[serde(default)]
    pub require_matching_exif: Option<bool>,
    #[serde(default)]
    pub group_edited_files: Option<bool>,
    #[serde(default, skip_serializing)] // legacy
    #[allow(dead_code)]
    pub group_associated_files: Option<bool>,
    #[serde(default, skip_serializing)] // legacy
    #[allow(dead_code)]
    pub group_preferred_type: Option<String>,
    #[serde(default)]
    pub always_decode_raw_thumbnails: Option<bool>,
    /// Long edge of Standard previews (preview_proxy.rs) in pixels at least;
    /// None or 0: sized to the Develop view.
    #[serde(default)]
    pub standard_preview_size: Option<u32>,
    /// Days after their last use when 1:1 previews are discarded; None: 30
    /// (Lightroom's default), 0: never.
    #[serde(default)]
    pub discard_full_previews_days: Option<u32>,
    /// Most the Standard previews of one previews folder may take, in GB;
    /// None: 10, 0: no limit (preview_proxy::enforce_standard_limit).
    #[serde(default)]
    pub standard_previews_limit_gb: Option<u32>,
    #[serde(default)]
    pub custom_aspect_ratios: Vec<CustomAspectRatio>,
    #[serde(default)]
    pub adjustment_layout: AdjustmentLayout,
    #[serde(default)]
    pub workspace: WorkspaceState,
    /// Read every face's eyes in the background for culling (`face_eyes`);
    /// turned on by the photographer's first Check Eyes (missing: off).
    #[serde(default)]
    pub eye_check: Option<bool>,
    /// Index what every photograph of the open library shows for the
    /// search box's Content mode (`content_search`); turned on by the
    /// photographer's click on its model download (missing: off).
    #[serde(default)]
    pub content_search: Option<bool>,
    /// Keys this release does not know (written by a newer one): kept
    /// through every save, never sent back by the frontend
    /// (`take_frontend_snapshot`).
    #[serde(flatten)]
    pub unknown: serde_json::Map<String, serde_json::Value>,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            check_for_updates: None,
            update_prereleases: None,
            last_update_check: None,
            privacy_notice_seen: None,
            dismissed_update_version: None,
            last_run_version: None,
            show_whats_new: None,
            crash_reports: None,
            show_builtin_presets: None,
            favorite_profiles: None,
            auto_advance: None,
            usage_stats: None,
            monitor_profile: None,
            tether_experimental_canon: None,
            open_import_on_card: None,
            last_root_path: None,
            root_folders: Vec::new(),
            recent_libraries: None,
            pinned_folders: Vec::new(),
            small_thumbnail_resolution: Some(480),
            medium_thumbnail_resolution: Some(1280),
            editor_preview_resolution: Some(1920),
            enable_zoom_hifi: Some(true),
            use_full_dpi_rendering: Some(false),
            enable_live_previews: Some(true),
            live_preview_quality: Some("high".to_string()),
            mask_display: None,
            mask_display_restore: None,
            mask_color: None,
            ui_scale: None,
            interface_shade: None,
            ingest_dialog_size: None,
            export_dialog_size: None,
            mask_opacity: None,
            radial_draw_inside: None,
            crop_grid: None,
            crop_shade: None,
            tool_layout: None,
            favorite_presets: None,
            preset_layout: None,
            develop_defaults: None,
            brush_defaults: None,
            sort_criteria: None,
            filter_criteria: None,
            theme: Some("dark".to_string()),
            font_family: None,
            decorations: Some(false),
            last_folder_state: None,
            ui_visibility: None,
            enable_ai_tagging: Some(false),
            tagging_thread_count: Some(3),
            tagging_shortcuts: default_tagging_shortcuts_option(),
            custom_ai_tags: Some(Vec::new()),
            ai_tag_count: Some(10),
            thumbnail_size: Some("medium".to_string()),
            grid_thumbnail_size: None,
            thumbnail_aspect_ratio: Some("contain".to_string()),
            open_tree_sections: default_open_tree_sections(),
            copy_paste_settings: CopyPasteSettings::default(),
            processing_backend: Some("auto".to_string()),
            linux_gpu_optimization: Some(false),
            ai_gpu: None,
            ai_denoise_default_quality: None,
            linux_gpu_optimization_migrated_v1: Some(true),
            library_view_mode: Some("flat".to_string()),
            subfolder_views: None,
            export_presets: default_export_presets(),
            last_exports: None,
            import_metadata_presets: Vec::new(),
            my_lenses: Some(Vec::new()),
            high_res_zoom_multiplier: Some(1.0),
            enable_folder_image_counts: Some(false),
            display_edit_icon: Some(true),
            linear_raw_mode: default_linear_raw_mode(),
            enable_xmp_sync: Some(true),
            create_xmp_if_missing: Some(false),
            is_waveform_visible: Some(false),
            waveform_height: Some(220),
            active_waveform_channel: Some("luma".to_string()),
            vectorscope_zoom: None,
            vectorscope_skin_range: None,
            #[cfg(target_os = "linux")]
            use_wgpu_renderer: Some(false),
            #[cfg(not(target_os = "linux"))]
            use_wgpu_renderer: Some(true),
            editor_neutral_grey_bg: None,
            viewer_background: None,
            viewer_proof_margin: Some(false),
            viewer_zoom_level: None,
            viewer_proof_margin_percent: None,
            pointer_readout: None,
            show_wb_loupe: None,
            pointer_readout_unit: None,
            sample_point_format: None,
            canvas_input_mode: Some("mouse".to_string()),
            zoom_speed_multiplier: Some(1.0),
            keybinds: HashMap::new(),
            thumbnail_worker_threads: Some(4),
            image_cache_size: Some(5),
            thumbnail_cache_limit_gb: Some(2),
            ai_cache_limit_gb: Some(5),
            tonemapper_override_enabled: Some(false),
            default_raw_tonemapper: Some("agx".to_string()),
            default_non_raw_tonemapper: Some("basic".to_string()),
            enable_focus_mode: Some(false),
            enable_tool_focus_mode: Some(false),
            folder_icons: Some(HashMap::new()),
            raw_preprocessing_color_nr: Some(0.5),
            raw_preprocessing_sharpening: Some(0.35),
            apply_preprocessing_to_non_raws: Some(false),
            use_apple_raw9: Some(false),
            exif_overlay: Some("off".to_string()),
            // None follows the system's language (UXR4L-03, src/i18n/systemLanguage.ts);
            // a language chosen in Preferences is kept.
            language: None,
            folder_tree_sort: Some(FolderTreeSort::default()),
            library_display_mode: Some("grid".to_string()),
            grouping: Some("off".to_string()),
            require_matching_exif: Some(false),
            group_edited_files: Some(true),
            group_associated_files: Some(false),
            group_preferred_type: Some("raw".to_string()),
            always_decode_raw_thumbnails: Some(false),
            standard_preview_size: None,
            discard_full_previews_days: None,
            standard_previews_limit_gb: None,
            custom_aspect_ratios: Vec::new(),
            adjustment_layout: AdjustmentLayout::default(),
            workspace: WorkspaceState::default(),
            eye_check: None,
            content_search: None,
            unknown: serde_json::Map::new(),
        }
    }
}

pub fn get_settings_path(app_handle: &AppHandle) -> Result<PathBuf, String> {
    let settings_dir = app_handle
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?;

    if !settings_dir.exists() {
        fs::create_dir_all(&settings_dir).map_err(|e| e.to_string())?;
    }

    Ok(settings_dir.join("settings.json"))
}

/// The neutral grey canvas switch became the viewer background: a switched-on
/// canvas is the Medium background. Returns whether the settings changed.
fn migrate_viewer_background(settings: &mut AppSettings) -> bool {
    match settings.editor_neutral_grey_bg.take() {
        Some(true) if settings.viewer_background.is_none() => {
            settings.viewer_background = Some("medium".to_string());
            true
        }
        Some(_) => true,
        None => false,
    }
}

/// A settings file that did not parse and could not be kept aside: nothing
/// may replace it in this run (the app then works from fallback settings).
static UNKEPT_SETTINGS: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);

/// Refuses to write settings over `path` when it is an unreadable file that
/// could not be kept.
fn may_replace_settings(path: &Path) -> Result<(), String> {
    let unkept = UNKEPT_SETTINGS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if unkept.as_deref() == Some(path) {
        return Err(format!(
            "Settings not saved: {} could not be read or kept aside",
            path.display()
        ));
    }
    Ok(())
}

/// Settings of removed features: ignored on read and gone after the next save.
const REMOVED_KEYS: [&str; 4] = [
    "aiProvider",
    "aiConnectorAddress",
    "comfyuiAddress",
    "rawHighlightCompression",
];

/// Warnings of reading the settings: the start reads them before
/// `setup_logging` installs the logger, so they wait here until
/// [`log_load_warnings`] writes them once to app.log.
static LOAD_WARNINGS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

fn warn_on_load(message: String) {
    if log::max_level() >= log::LevelFilter::Warn {
        log::warn!("{message}");
    } else {
        LOAD_WARNINGS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(message);
    }
}

/// The settings warnings held back until the logger existed.
pub(crate) fn take_load_warnings() -> Vec<String> {
    std::mem::take(
        &mut *LOAD_WARNINGS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
    )
}

/// Writes the held-back settings warnings (after `setup_logging`).
pub(crate) fn log_load_warnings() {
    for message in take_load_warnings() {
        log::warn!("{message}");
    }
}

fn without_legacy_keys(mut settings: AppSettings) -> AppSettings {
    if let Some(value) = settings.ui_scale {
        let nearest = [1.0_f64, 1.12, 1.25]
            .into_iter()
            .min_by(|a, b| (a - value).abs().total_cmp(&(b - value).abs()))
            .unwrap_or(1.0);
        if value != nearest {
            warn_on_load(format!("Unsupported uiScale {value}; using {nearest}"));
            settings.ui_scale = Some(nearest);
        }
    }
    for key in REMOVED_KEYS {
        settings.unknown.remove(key);
    }
    settings
}

/// The settings of `content` with every top-level value that does not read
/// on its own left out (so at its default); None when `content` is not an
/// object or is unreadable for another reason.
fn settings_without_unreadable_values(content: &[u8]) -> Option<AppSettings> {
    let serde_json::Value::Object(mut object) = serde_json::from_slice(content).ok()? else {
        return None;
    };
    let unreadable: Vec<String> = object
        .iter()
        .filter(|(key, value)| {
            let mut single = serde_json::Map::new();
            single.insert((*key).clone(), (*value).clone());
            serde_json::from_value::<AppSettings>(serde_json::Value::Object(single)).is_err()
        })
        .map(|(key, _)| key.clone())
        .collect();
    if unreadable.is_empty() {
        return None;
    }
    for key in unreadable {
        object.remove(&key);
    }
    serde_json::from_value(serde_json::Value::Object(object))
        .ok()
        .map(without_legacy_keys)
}

/// The settings in `path` (defaults when there is none). A file that no longer
/// parses (a hand edit, a value another version wrote) is kept beside it as
/// `settings.unreadable-<digest>.json` before the defaults are used and saved
/// over it; when it cannot be kept, loading fails and no save replaces it.
fn read_settings_file(path: &Path) -> Result<AppSettings, String> {
    let protect = || {
        *UNKEPT_SETTINGS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(path.to_path_buf());
    };
    let content = match fs::read(path) {
        Ok(content) => content,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(AppSettings::default()),
        Err(e) => {
            protect();
            return Err(format!("Settings file could not be read: {e}"));
        }
    };
    let json = content
        .strip_prefix(&[0xef, 0xbb, 0xbf])
        .unwrap_or(&content);
    let error = match serde_json::from_slice(json) {
        Ok(settings) => return Ok(without_legacy_keys(settings)),
        Err(error) => error,
    };
    // One value this release cannot read (another release's shape, a hand
    // edit) resets only itself: the file is still kept below, and the
    // other settings stay.
    if let Some(settings) = settings_without_unreadable_values(json) {
        let digest = rawtonic_fs::sha256_hex(&content);
        let kept = path.with_file_name(format!("settings.unreadable-{}.json", &digest[..16]));
        let already_kept = fs::read(&kept).is_ok_and(|existing| existing == content);
        if !already_kept && let Err(e) = crate::session_bridge::write_new_output(&kept, &content) {
            protect();
            return Err(format!(
                "Settings file partly unreadable ({error}) and could not be kept: {e}"
            ));
        }
        warn_on_load(format!(
            "Settings file partly unreadable ({error}); kept as {} and those values reset",
            kept.display()
        ));
        return Ok(settings);
    }
    // Named by its content: loading the same file again finds it kept.
    let digest = rawtonic_fs::sha256_hex(&content);
    let kept = path.with_file_name(format!("settings.unreadable-{}.json", &digest[..16]));
    let already_kept = fs::read(&kept).is_ok_and(|existing| existing == content);
    if !already_kept && let Err(e) = crate::session_bridge::write_new_output(&kept, &content) {
        protect();
        return Err(format!(
            "Settings file unreadable ({error}) and could not be kept: {e}"
        ));
    }
    warn_on_load(format!(
        "Settings file unreadable ({error}); kept as {} and starting from defaults",
        kept.display()
    ));
    Ok(AppSettings::default())
}

/// The processing backend chosen in Preferences, read without the
/// settings store's migrations or the keeping of an unreadable file: for a
/// run that must leave the settings alone (`gpu_warmup`).
pub fn read_processing_backend(app_handle: &AppHandle) -> Option<String> {
    processing_backend_in(&get_settings_path(app_handle).ok()?)
}

fn processing_backend_in(path: &Path) -> Option<String> {
    let settings: serde_json::Value = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    settings
        .get("processingBackend")?
        .as_str()
        .map(str::to_string)
}

/// Brings settings written by an older version (or an older frontend
/// snapshot) up to date. Idempotent; returns whether anything changed.
pub(crate) fn migrate_settings(settings: &mut AppSettings) -> bool {
    let all_current_keys = all_available_adjustments();
    let default_included = default_included_adjustments();
    let mut settings_modified = migrate_viewer_background(settings);

    if settings.root_folders.is_empty()
        && let Some(last) = &settings.last_root_path
    {
        settings.root_folders.push(last.clone());
        settings_modified = true;
    }

    #[cfg(target_os = "linux")]
    if !settings.linux_gpu_optimization_migrated_v1.unwrap_or(false) {
        if settings.linux_gpu_optimization == Some(true) {
            settings.linux_gpu_optimization = Some(false);
        }
        settings.linux_gpu_optimization_migrated_v1 = Some(true);
        settings_modified = true;
    }

    let is_first_migration = settings.copy_paste_settings.known_adjustments.is_empty();

    if is_first_migration {
        settings.copy_paste_settings.included_adjustments = default_included;
        settings.copy_paste_settings.known_adjustments = all_current_keys.clone();
        settings_modified = true;
    } else {
        let new_features: Vec<String> = all_current_keys
            .difference(&settings.copy_paste_settings.known_adjustments)
            .cloned()
            .collect();

        if !new_features.is_empty() {
            for feature in new_features {
                // A key that goes with another follows that key's choice
                // (the LUT reading with the LUT), so a remembered choice
                // without the LUT does not start copying part of it.
                let anchor = TRAVELS_WITH
                    .iter()
                    .find(|(key, _)| *key == feature)
                    .map(|(_, anchor)| *anchor);
                let follows = anchor.is_none_or(|anchor| {
                    settings
                        .copy_paste_settings
                        .included_adjustments
                        .contains(anchor)
                });
                if default_included.contains(&feature) && follows {
                    settings
                        .copy_paste_settings
                        .included_adjustments
                        .insert(feature.clone());
                }
                settings
                    .copy_paste_settings
                    .known_adjustments
                    .insert(feature);
            }
            settings_modified = true;
        }
    }
    settings_modified
}

/// Reads `path`, migrates it and writes a migrated file back (best effort).
/// The settings store calls it once per run (`state::settings`).
pub(crate) fn load_settings_file(path: &Path) -> Result<AppSettings, String> {
    let mut settings = read_settings_file(path)?;
    if privacy_acknowledgement_path(path).is_file() {
        settings.privacy_notice_seen = Some(true);
    } else if settings.privacy_notice_seen == Some(true) {
        rawtonic_fs::atomic_write(&privacy_acknowledgement_path(path), b"1\n")
            .map_err(|e| e.to_string())?;
    }
    if migrate_settings(&mut settings)
        && let Ok(json_string) = serde_json::to_string_pretty(&settings)
    {
        let _ = rawtonic_fs::atomic_write(path, json_string);
    }
    Ok(settings)
}

/// Saves a frontend snapshot. Runs in a blocking worker: the frontend sends
/// its saves one after another (`useSettingsStore` `saveSettings`), and the
/// store does each read-modify-write under its one write lock.
#[tauri::command]
pub async fn save_settings(settings: AppSettings, app_handle: AppHandle) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || save_settings_snapshot(settings, &app_handle))
        .await
        .map_err(|e| e.to_string())?
}

fn save_settings_snapshot(settings: AppSettings, app_handle: &AppHandle) -> Result<(), String> {
    let (cache_size, before) = crate::state::settings::update(app_handle, |saved| {
        let before = saved.clone();
        take_frontend_snapshot(saved, settings);
        Ok((saved.image_cache_size.unwrap_or(5) as usize, before))
    })?;
    let develop = app_handle.state::<DevelopSession>();
    crate::state::lock::lock_recover(&develop.decoded_image_cache).set_capacity(cache_size);
    let after = crate::state::settings::current(app_handle);
    if let Some(changed) = forget_decodes_of_other_preferences(&develop, &before, &after) {
        // The open photograph's pixels are of the old preferences: the
        // editor develops it again (`decoderStale`).
        let _ = app_handle.emit("decode-preferences-changed", changed);
    }
    Ok(())
}

#[derive(Clone, Serialize)]
#[cfg_attr(test, derive(Debug, Deserialize, PartialEq, Eq))]
#[serde(rename_all = "camelCase")]
struct DecodePreferencesChanged {
    /// Whether preprocessing also changed for non-RAWs.
    non_raw: bool,
}

/// A change of the decode preferences (`image_loader::decode_preferences`:
/// linear RAW mode, preprocessing, Apple RAW 9, whichever way it was made)
/// makes every decode held, ahead or kept for the multi view another
/// decode: they are let go, and decoded again on demand.
fn forget_decodes_of_other_preferences(
    develop: &DevelopSession,
    before: &AppSettings,
    after: &AppSettings,
) -> Option<DecodePreferencesChanged> {
    use crate::image_loader::{DecodeVariant, base_options, decode_preferences};

    if decode_preferences(before) == decode_preferences(after) {
        return None;
    }
    develop.invalidate(crate::state::develop::Scope::Decoder);
    let before = base_options(before, DecodeVariant::default());
    let after = base_options(after, DecodeVariant::default());
    let non_raw = before.apply_to_non_raws != after.apply_to_non_raws
        || (after.apply_to_non_raws
            && (before.color_nr_amount != after.color_nr_amount
                || before.sharpening_amount != after.sharpening_amount));
    Some(DecodePreferencesChanged { non_raw })
}

/// Frontend snapshots must never roll back the backend's throttle timestamp,
/// nor the usage-statistics choice, which only `persist_usage_stats` changes,
/// nor the chosen monitor profile (`persist_monitor_profile`).
fn take_frontend_snapshot(saved: &mut AppSettings, mut snapshot: AppSettings) {
    snapshot.last_update_check = saved.last_update_check;
    snapshot.privacy_notice_seen = saved.privacy_notice_seen;
    snapshot.usage_stats = saved.usage_stats;
    snapshot.monitor_profile = std::mem::take(&mut saved.monitor_profile);
    snapshot.unknown = std::mem::take(&mut saved.unknown);
    *saved = snapshot;
}

fn privacy_acknowledgement_path(settings: &Path) -> PathBuf {
    settings.with_file_name("privacy-notice-acknowledged")
}

pub(crate) fn persist_settings_file(path: &Path, settings: &AppSettings) -> Result<(), String> {
    let json = serde_json::to_vec_pretty(settings).map_err(|e| e.to_string())?;
    may_replace_settings(path)?;
    // Keep this acknowledgement outside snapshots: QA, migrations and older
    // versions can rewrite settings without knowing this backend-owned flag.
    if settings.privacy_notice_seen == Some(true) {
        rawtonic_fs::atomic_write(&privacy_acknowledgement_path(path), b"1\n")
            .map_err(|e| e.to_string())?;
    }
    rawtonic_fs::atomic_write(path, json).map_err(|e| e.to_string())
}

/// Saves the monitor profile chosen in Preferences on its own
/// (`monitor_profile::monitor_profile_choose`).
pub(crate) fn persist_monitor_profile(app: &AppHandle, path: Option<String>) -> Result<(), String> {
    crate::state::settings::update(app, |settings| {
        settings.monitor_profile = path;
        Ok(())
    })
}

/// Saves the usage-statistics choice on its own (ADR 0017): the switch
/// reports a failed save instead of showing a choice that is not kept.
pub(crate) fn persist_usage_stats(app: &AppHandle, on: bool) -> Result<(), String> {
    crate::state::settings::update(app, |settings| {
        settings.usage_stats = Some(on);
        Ok(())
    })
}

/// Reserve an attempt before any network access; failed attempts are throttled too.
pub(crate) fn reserve_update_check(
    app: &AppHandle,
    manual: bool,
    now: u64,
) -> Result<Option<AppSettings>, String> {
    crate::state::settings::update_if(app, |settings| {
        reserve_update_check_in(settings, manual, now)
    })
}

/// Marks the attempt in `settings` when one is due; the store writes it
/// before the caller goes online (`None`: none due, nothing written).
fn reserve_update_check_in(
    settings: &mut AppSettings,
    manual: bool,
    now: u64,
) -> Result<Option<AppSettings>, String> {
    let notice_shown = crate::privacy_notice::shown(settings.privacy_notice_seen);
    reserve_update_check_when(settings, manual, now, notice_shown)
}

/// `reserve_update_check_in` with the privacy-notice state given: nothing
/// automatic goes online (or is reserved) before the notice was shown.
fn reserve_update_check_when(
    settings: &mut AppSettings,
    manual: bool,
    now: u64,
    notice_shown: bool,
) -> Result<Option<AppSettings>, String> {
    crate::update_check::core::when_due(
        settings.check_for_updates.unwrap_or(true) && notice_shown,
        settings.last_update_check,
        now,
        manual,
        || {
            settings.last_update_check = Some(now);
            Ok(settings.clone())
        },
    )
    .transpose()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::settings::SettingsStore;

    #[test]
    fn a_later_key_follows_the_remembered_choice_of_its_tool() {
        // Remembered from before `lutVersion`: LUT not copied, Exposure is.
        let mut settings = AppSettings::default();
        let mut known = all_available_adjustments();
        known.remove("lutVersion");
        settings.copy_paste_settings.known_adjustments = known.clone();
        let mut chosen = default_included_adjustments();
        chosen.remove("lutVersion");
        chosen.remove("lutPath");
        settings.copy_paste_settings.included_adjustments = chosen;
        assert!(migrate_settings(&mut settings));
        let included = &settings.copy_paste_settings.included_adjustments;
        assert!(!included.contains("lutVersion") && !included.contains("lutPath"));
        assert!(
            settings
                .copy_paste_settings
                .known_adjustments
                .contains("lutVersion")
        );
        // With the LUT chosen, its reading is chosen with it.
        let mut settings = AppSettings::default();
        settings.copy_paste_settings.known_adjustments = known;
        let mut chosen = default_included_adjustments();
        chosen.remove("lutVersion");
        settings.copy_paste_settings.included_adjustments = chosen;
        migrate_settings(&mut settings);
        assert!(
            settings
                .copy_paste_settings
                .included_adjustments
                .contains("lutVersion")
        );
    }

    /// `autoSync` was never read: settings files that still hold it load
    /// with their copy settings, and a save no longer writes it.
    #[test]
    fn an_old_auto_sync_key_still_loads_and_is_not_written_back() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("settings.json");
        fs::write(
            &path,
            br#"{"copyPasteSettings":{"mode":"replace","includedAdjustments":["exposure"],"autoSync":true}}"#,
        )
        .unwrap();
        let settings = load_settings_file(&path).unwrap();
        assert!(matches!(
            settings.copy_paste_settings.mode,
            PasteMode::Replace
        ));
        let written = serde_json::to_value(&settings.copy_paste_settings).unwrap();
        assert!(written.get("autoSync").is_none());
    }

    #[test]
    fn bom_settings_keep_values_without_quarantine() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("settings.json");
        fs::write(&path, b"\xef\xbb\xbf{\"uiScale\":1.12}").unwrap();
        assert_eq!(load_settings_file(&path).unwrap().ui_scale, Some(1.12));
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
    }

    /// A first start has no language: the interface follows the system's
    /// (UXR4L-03, UXR4M-04). A stored choice is kept.
    #[test]
    fn a_first_start_follows_the_system_language_and_a_choice_is_kept() {
        assert_eq!(AppSettings::default().language, None);
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("settings.json");
        fs::write(&path, br#"{"language":"de"}"#).unwrap();
        assert_eq!(
            load_settings_file(&path).unwrap().language.as_deref(),
            Some("de")
        );
    }

    #[test]
    fn interface_sizes_snap_to_offered_values() {
        for (value, expected) in [(3.0, 1.25), (0.1, 1.0), (1.11, 1.12), (1.24, 1.25)] {
            let settings = AppSettings {
                ui_scale: Some(value),
                ..Default::default()
            };
            assert_eq!(without_legacy_keys(settings).ui_scale, Some(expected));
        }
    }

    #[test]
    fn an_unsupported_interface_size_is_logged_once_when_the_logger_exists() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("settings.json");
        fs::write(&path, r#"{"uiScale":2.75}"#).unwrap();
        // No logger in tests (as before `setup_logging` at a start): held back.
        assert_eq!(load_settings_file(&path).unwrap().ui_scale, Some(1.25));
        let warning = "Unsupported uiScale 2.75; using 1.25".to_string();
        assert!(take_load_warnings().contains(&warning));
        assert!(!take_load_warnings().contains(&warning));
    }

    #[test]
    fn interface_size_edited_while_closed_is_read_on_next_start() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("settings.json");
        fs::write(&path, r#"{"uiScale":1.25}"#).unwrap();
        assert_eq!(load_settings_file(&path).unwrap().ui_scale, Some(1.25));
    }

    #[test]
    fn removed_raw_highlight_compression_is_ignored_and_not_saved() {
        for value in ["2.5", "10.0", "null"] {
            let temp = tempfile::tempdir().unwrap();
            let path = temp.path().join("settings.json");
            fs::write(
                &path,
                format!(r#"{{"rawHighlightCompression":{value},"rawPreprocessingColorNr":0.75}}"#),
            )
            .unwrap();
            let mut settings = read_settings_file(&path).unwrap();
            assert_eq!(settings.raw_preprocessing_color_nr, Some(0.75));
            write_settings_file(&path, &mut settings).unwrap();
            let saved: serde_json::Value =
                serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
            assert!(saved.get("rawHighlightCompression").is_none());
            assert_eq!(saved["rawPreprocessingColorNr"], 0.75);
        }
    }

    // Each helper uses a fresh store, as a new launch would: these tests are
    // about what reaches the file. The store within one run: `state::settings`.
    fn in_store<R>(
        path: &Path,
        change: impl FnOnce(&mut AppSettings) -> Result<R, String>,
    ) -> Result<R, String> {
        SettingsStore::default().update(|| Ok(path.to_path_buf()), change)
    }

    fn write_settings_file(path: &Path, settings: &mut AppSettings) -> Result<(), String> {
        let snapshot = settings.clone();
        in_store(path, |saved| {
            take_frontend_snapshot(saved, snapshot);
            Ok(())
        })
    }

    fn persist_usage_stats_at(path: &Path, on: bool) -> Result<(), String> {
        in_store(path, |settings| {
            settings.usage_stats = Some(on);
            Ok(())
        })
    }

    fn reserve_update_check_at(
        path: &Path,
        manual: bool,
        now: u64,
    ) -> Result<Option<AppSettings>, String> {
        SettingsStore::default().update_if(
            || Ok(path.to_path_buf()),
            |settings| {
                // The privacy notice gate (`privacy_notice`) is not under test here.
                settings.privacy_notice_seen = Some(true);
                reserve_update_check_in(settings, manual, now)
            },
        )
    }

    #[test]
    fn no_automatic_check_is_reserved_before_the_privacy_notice_was_shown() {
        let mut settings = AppSettings::default();
        assert!(
            reserve_update_check_when(&mut settings, false, 100, false)
                .unwrap()
                .is_none()
        );
        assert_eq!(settings.last_update_check, None);
        // A manual check is the user's own action.
        assert!(
            reserve_update_check_when(&mut settings, true, 100, false)
                .unwrap()
                .is_some()
        );
        let mut settings = AppSettings::default();
        assert!(
            reserve_update_check_when(&mut settings, false, 100, true)
                .unwrap()
                .is_some()
        );
        assert_eq!(settings.last_update_check, Some(100));
    }

    #[test]
    fn recent_libraries_round_trip_and_distinguish_clear_from_legacy_settings() {
        let settings = AppSettings::default();
        let legacy = serde_json::to_value(&settings).unwrap();
        assert!(legacy.get("recentLibraries").is_none());
        let restored: AppSettings = serde_json::from_value(legacy).unwrap();
        assert!(restored.recent_libraries.is_none());
        let mut settings = restored;
        settings.recent_libraries =
            Some(vec!["/scratch/Session".into(), "/scratch/Catalog".into()]);
        let saved = serde_json::to_vec(&settings).unwrap();
        let loaded: AppSettings = serde_json::from_slice(&saved).unwrap();
        assert_eq!(loaded.recent_libraries, settings.recent_libraries);
        settings.recent_libraries = Some(Vec::new());
        let cleared: AppSettings =
            serde_json::from_slice(&serde_json::to_vec(&settings).unwrap()).unwrap();
        assert_eq!(cleared.recent_libraries, Some(Vec::new()));
    }

    #[test]
    fn subfolder_choices_per_folder_survive_a_save_and_load() {
        let json =
            r#"{"subfolderViews":{"/Shoots/Wedding.catalog/Photos":false,"/Shoots/Trip":true}}"#;
        let loaded: AppSettings = serde_json::from_str(json).unwrap();
        let views = loaded.subfolder_views.clone().unwrap();
        assert_eq!(views.get("/Shoots/Wedding.catalog/Photos"), Some(&false));
        assert_eq!(views.get("/Shoots/Trip"), Some(&true));
        let saved = serde_json::to_value(&loaded).unwrap();
        assert_eq!(
            saved["subfolderViews"]["/Shoots/Trip"],
            serde_json::json!(true)
        );
        // Settings without choices stay without the key.
        assert!(
            serde_json::to_value(AppSettings::default())
                .unwrap()
                .get("subfolderViews")
                .is_none()
        );
    }

    #[test]
    fn the_processing_backend_is_read_without_writing() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("settings.json");
        assert_eq!(processing_backend_in(&path), None);
        // Settings an older version wrote, which the settings store migrates.
        let content = r#"{"lastRootPath":"/Photos","processingBackend":"dx12"}"#;
        fs::write(&path, content).unwrap();
        assert_eq!(processing_backend_in(&path).as_deref(), Some("dx12"));
        fs::write(&path, "{not json").unwrap();
        assert_eq!(processing_backend_in(&path), None);
        let names: Vec<_> = fs::read_dir(temp.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["settings.json"]);
        assert_eq!(fs::read_to_string(&path).unwrap(), "{not json");
    }

    #[test]
    fn old_generative_server_settings_load_and_are_dropped_on_save() {
        // Settings of versions with the external generative AI server (removed
        // 2026-10-28): inpainting is local only, so the keys are ignored on
        // read and gone after the next save.
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("settings.json");
        let content = r#"{"rootFolders":["/Photos"],"aiProvider":"ai-connector","aiConnectorAddress":"127.0.0.1:8188","comfyuiAddress":"127.0.0.1:8188"}"#;
        fs::write(&path, content).unwrap();
        let mut settings = read_settings_file(&path).unwrap();
        assert_eq!(settings.root_folders, vec!["/Photos".to_string()]);
        write_settings_file(&path, &mut settings).unwrap();
        let saved = fs::read_to_string(&path).unwrap();
        for key in ["aiProvider", "aiConnectorAddress", "comfyuiAddress"] {
            assert!(!saved.contains(key), "{key} kept: {saved}");
        }
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
    }

    #[test]
    fn settings_of_a_newer_release_keep_their_unknown_keys_through_a_save() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("settings.json");
        fs::write(
            &path,
            r#"{"autoAdvance":true,"someNewerFeature":{"mode":"x","level":3},"anotherNewKey":[1,2]}"#,
        )
        .unwrap();
        let mut settings = read_settings_file(&path).unwrap();
        assert_eq!(settings.auto_advance, Some(true));
        // The frontend knows nothing of the newer keys and sends none back.
        settings.unknown.clear();
        settings.auto_advance = Some(false);
        write_settings_file(&path, &mut settings).unwrap();
        let saved: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved["autoAdvance"], false);
        assert_eq!(saved["someNewerFeature"]["level"], 3);
        assert_eq!(saved["anotherNewKey"], serde_json::json!([1, 2]));
    }

    #[test]
    fn one_unreadable_value_resets_only_itself() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("settings.json");
        // `rootFolders` has a shape this release does not know (a newer
        // release's, or a hand edit); the other settings are fine.
        let content = r#"{"rootFolders":{"v2":["/Photos"]},"autoAdvance":true,"lastRootPath":"/Photos","viewerBackground":"medium"}"#;
        fs::write(&path, content).unwrap();
        let settings = read_settings_file(&path).unwrap();
        assert_eq!(settings.auto_advance, Some(true));
        assert_eq!(settings.last_root_path.as_deref(), Some("/Photos"));
        assert_eq!(settings.viewer_background.as_deref(), Some("medium"));
        assert!(settings.root_folders.is_empty());
        // The file as it was is still kept aside.
        let kept: Vec<_> = fs::read_dir(temp.path())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|p| p != &path)
            .collect();
        assert_eq!(kept.len(), 1, "{kept:?}");
        assert_eq!(fs::read_to_string(&kept[0]).unwrap(), content);
    }

    #[test]
    fn an_unreadable_settings_file_is_kept_before_defaults_replace_it() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("settings.json");
        // A field of the wrong type fails the whole file; the app's first
        // settings save (its workspace layout at start-up) then writes the
        // defaults over it.
        let content = r#"{"rootFolders":"/Photos","lastRootPath":"/Photos"}"#;
        fs::write(&path, content).unwrap();
        let settings = read_settings_file(&path).unwrap();
        assert!(settings.root_folders.is_empty());
        let kept: Vec<_> = fs::read_dir(temp.path())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|p| p != &path)
            .collect();
        assert_eq!(kept.len(), 1, "{kept:?}");
        assert!(
            kept[0]
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("settings.unreadable-")
        );
        assert_eq!(fs::read_to_string(&kept[0]).unwrap(), content);
        // Loaded again before anything was saved (start-up loads twice).
        assert!(read_settings_file(&path).is_ok());
        assert!(may_replace_settings(&path).is_ok());
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 2);

        fs::write(&path, r#"{"lastRootPath":"/Photos"}"#).unwrap();
        assert_eq!(
            read_settings_file(&path).unwrap().last_root_path.as_deref(),
            Some("/Photos")
        );
        assert!(read_settings_file(&temp.path().join("none.json")).is_ok());

        // Not even UTF-8: kept byte for byte as well.
        let garbled = temp.path().join("garbled").join("settings.json");
        fs::create_dir(garbled.parent().unwrap()).unwrap();
        fs::write(&garbled, [0xff, 0xfe, b'{']).unwrap();
        assert!(read_settings_file(&garbled).is_ok());
        let kept: Vec<_> = fs::read_dir(garbled.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|p| p != &garbled)
            .collect();
        assert_eq!(fs::read(&kept[0]).unwrap(), [0xff, 0xfe, b'{']);
    }

    #[cfg(unix)]
    #[test]
    fn an_unreadable_settings_file_that_cannot_be_kept_is_never_replaced() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("settings.json");
        fs::write(&path, r#"{"rootFolders":"/Photos"}"#).unwrap();
        assert!(may_replace_settings(&path).is_ok());
        // No room beside it for the kept copy.
        fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o555)).unwrap();
        let read = read_settings_file(&path);
        fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o755)).unwrap();
        assert!(read.is_err());
        assert!(may_replace_settings(&path).is_err());
        assert!(may_replace_settings(&temp.path().join("other.json")).is_ok());

        // Nor one in a folder that cannot be searched.
        let closed = temp.path().join("closed");
        fs::create_dir(&closed).unwrap();
        fs::write(closed.join("settings.json"), "{}").unwrap();
        fs::set_permissions(&closed, fs::Permissions::from_mode(0o000)).unwrap();
        let read = read_settings_file(&closed.join("settings.json"));
        fs::set_permissions(&closed, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(read.is_err());
        assert!(may_replace_settings(&closed.join("settings.json")).is_err());

        // A file that cannot be read at all is not replaced either.
        let locked = temp.path().join("locked.json");
        fs::write(&locked, "{}").unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
        let read = read_settings_file(&locked);
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(read.is_err());
        assert!(may_replace_settings(&locked).is_err());
    }

    #[test]
    fn neutral_grey_canvas_becomes_the_medium_viewer_background() {
        let mut settings: AppSettings =
            serde_json::from_value(serde_json::json!({ "editorNeutralGreyBg": true })).unwrap();
        assert!(migrate_viewer_background(&mut settings));
        assert_eq!(settings.viewer_background.as_deref(), Some("medium"));
        let saved = serde_json::to_value(&settings).unwrap();
        assert_eq!(saved["viewerBackground"], "medium");
        assert!(saved.get("editorNeutralGreyBg").is_none());

        // A chosen background stays; the switched-off canvas leaves the default.
        let mut chosen: AppSettings = serde_json::from_value(
            serde_json::json!({ "editorNeutralGreyBg": true, "viewerBackground": "white" }),
        )
        .unwrap();
        migrate_viewer_background(&mut chosen);
        assert_eq!(chosen.viewer_background.as_deref(), Some("white"));
        let mut off: AppSettings =
            serde_json::from_value(serde_json::json!({ "editorNeutralGreyBg": false })).unwrap();
        migrate_viewer_background(&mut off);
        assert_eq!(off.viewer_background, None);
        assert!(!migrate_viewer_background(&mut off));
    }

    #[test]
    fn ingest_dialog_dimensions_survive_settings_round_trip() {
        let settings: AppSettings = serde_json::from_value(serde_json::json!({
            "ingestDialogSize": {"width": 1200, "height": 800, "maximized": true},
            "exportDialogSize": {"width": 1000, "height": 700, "maximized": false}
        }))
        .unwrap();
        assert!(settings.unknown.is_empty());
        let saved = serde_json::to_value(settings).unwrap();
        assert_eq!(
            saved["ingestDialogSize"],
            serde_json::json!({
                "width": 1200.0, "height": 800.0, "maximized": true
            })
        );
        assert_eq!(
            saved["exportDialogSize"],
            serde_json::json!({
                "width": 1000.0, "height": 700.0, "maximized": false
            })
        );
    }

    #[test]
    fn interface_shade_survives_a_save_without_changing_the_viewer_background() {
        let legacy: AppSettings = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(legacy.interface_shade, None);
        for shade in ["darkest", "dark-grey", "medium-grey"] {
            let settings: AppSettings = serde_json::from_value(serde_json::json!({
                "interfaceShade": shade, "viewerBackground": "medium"
            }))
            .unwrap();
            let saved = serde_json::to_value(settings).unwrap();
            assert_eq!(saved["interfaceShade"], shade);
            assert_eq!(saved["viewerBackground"], "medium");
        }
    }

    #[test]
    fn library_grid_thumbnail_size_round_trips_and_ignores_invalid_values() {
        let settings: AppSettings =
            serde_json::from_value(serde_json::json!({ "gridThumbnailSize": 250.6 })).unwrap();
        assert_eq!(
            serde_json::to_value(settings).unwrap()["gridThumbnailSize"],
            250.6
        );

        let settings: AppSettings = serde_json::from_value(serde_json::json!({
            "gridThumbnailSize": "invalid",
            "viewerBackground": "veryDark"
        }))
        .unwrap();
        assert_eq!(settings.grid_thumbnail_size, None);
        assert_eq!(settings.viewer_background.as_deref(), Some("veryDark"));
    }

    #[test]
    fn viewer_settings_survive_a_save() {
        let settings: AppSettings = serde_json::from_value(serde_json::json!({
            "viewerBackground": "veryDark", "viewerProofMargin": true, "viewerProofMarginPercent": 10.0,
            "pointerReadout": true, "pointerReadoutUnit": "percent", "showWbLoupe": false
        }))
        .unwrap();
        let saved = serde_json::to_value(&settings).unwrap();
        assert_eq!(saved["viewerBackground"], "veryDark");
        assert_eq!(saved["viewerProofMargin"], true);
        assert_eq!(saved["viewerProofMarginPercent"], 10.0);
        assert_eq!(saved["pointerReadout"], true);
        assert_eq!(saved["pointerReadoutUnit"], "percent");
        assert_eq!(saved["showWbLoupe"], false);
    }

    #[test]
    fn export_recipes_keep_their_tiff_depth_colour_space_and_destination_through_a_save() {
        let json = serde_json::json!({
            "id": "print", "name": "Print", "fileFormat": "tiff", "jpegQuality": 90,
            "enableResize": false, "resizeMode": "longEdge", "resizeValue": 3000, "dontEnlarge": true,
            "keepMetadata": true, "stripGps": false, "filenameTemplate": "{original_filename}",
            "enableWatermark": false, "watermarkPath": null, "watermarkAnchor": "bottomRight",
            "watermarkScale": 10, "watermarkSpacing": 5, "watermarkOpacity": 75,
            "tiffBitDepth": 8, "preserveTimestamps": false, "colorSpace": "adobeRgb",
            "destinationType": "sessionOutput", "lastExportPath": "/print"
        });
        let preset: ExportPreset = serde_json::from_value(json).unwrap();
        let back = serde_json::to_value(&preset).unwrap();
        assert_eq!(back["tiffBitDepth"], 8);
        assert_eq!(back["colorSpace"], "adobeRgb");
        assert_eq!(back["preserveTimestamps"], false);
        assert_eq!(back["destinationType"], "sessionOutput");
        assert_eq!(back["lastExportPath"], "/print");
    }

    #[test]
    fn export_recipes_keep_studio_export_settings_through_a_save() {
        let json = serde_json::json!({
            "id": "web", "name": "Web", "fileFormat": "webp", "jpegQuality": 80,
            "enableResize": true, "resizeMode": "megapixels", "resizeValue": 2.5, "dontEnlarge": false,
            "keepMetadata": true, "stripGps": true, "filenameTemplate": "{original_filename}",
            "enableWatermark": true, "watermarkPath": "/logo.png", "watermarkAnchor": "topLeft",
            "watermarkScale": 12, "watermarkSpacing": 3, "watermarkOpacity": 60,
            "exportMasks": true, "preserveFolders": true, "subfolder": "Web",
            "enableBorder": true, "borderBasis": "eachEdge", "borderHorizontalPercent": 3.5,
            "borderVerticalPercent": 1, "borderColor": "#000000",
            "enablePad": true, "padRatioWidth": 4, "padRatioHeight": 5, "padColor": "#eeeeee"
        });
        let preset: ExportPreset = serde_json::from_value(json.clone()).unwrap();
        let back = serde_json::to_value(&preset).unwrap();
        for key in json.as_object().unwrap().keys() {
            let (want, got) = (&json[key], &back[key]);
            match (want.as_f64(), got.as_f64()) {
                (Some(w), Some(g)) => assert!((w - g).abs() < 1e-6, "{key}: {want} vs {got}"),
                _ => assert_eq!(want, got, "{key}"),
            }
        }
    }

    #[test]
    fn attempt_is_persisted_before_fetch_and_failure_does_not_retry_at_next_launch() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let initial = AppSettings {
            theme: Some("light".into()),
            ..Default::default()
        };
        rawtonic_fs::atomic_write(&path, serde_json::to_vec(&initial).unwrap()).unwrap();
        assert!(
            reserve_update_check_at(&path, false, 100)
                .unwrap()
                .is_some()
        );
        let saved = read_settings_file(&path).unwrap();
        assert_eq!(saved.last_update_check, Some(100));
        assert_eq!(saved.theme.as_deref(), Some("light"));
        // No successful response is needed for the reservation to throttle a relaunch.
        assert!(
            reserve_update_check_at(&path, false, 101)
                .unwrap()
                .is_none()
        );
        assert!(
            reserve_update_check_at(&path, false, 86500)
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn saving_an_old_frontend_snapshot_keeps_the_last_attempt() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let mut stale = AppSettings::default();
        reserve_update_check_at(&path, false, 100).unwrap().unwrap();
        stale.check_for_updates = Some(false);
        write_settings_file(&path, &mut stale).unwrap();
        let saved = read_settings_file(&path).unwrap();
        assert_eq!(saved.last_update_check, Some(100));
        assert_eq!(saved.check_for_updates, Some(false));
    }

    #[test]
    fn the_usage_statistics_choice_is_saved_on_its_own_or_reports_why_not() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let mut initial = AppSettings {
            crash_reports: Some(false),
            ..Default::default()
        };
        write_settings_file(&path, &mut initial).unwrap();
        persist_usage_stats_at(&path, true).unwrap();
        let saved = read_settings_file(&path).unwrap();
        assert_eq!(saved.usage_stats, Some(true));
        assert_eq!(saved.crash_reports, Some(false));
        // A stale frontend snapshot cannot change it back.
        persist_usage_stats_at(&path, false).unwrap();
        let mut stale = AppSettings {
            usage_stats: Some(true),
            ..Default::default()
        };
        write_settings_file(&path, &mut stale).unwrap();
        assert_eq!(read_settings_file(&path).unwrap().usage_stats, Some(false));
        persist_usage_stats_at(&path, true).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o500)).unwrap();
            let refused = persist_usage_stats_at(&path, false);
            std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
            // Root may write anyway; otherwise the failure is reported.
            let saved = read_settings_file(&path).unwrap();
            assert_eq!(refused.is_err(), saved.usage_stats == Some(true));
        }
    }

    #[test]
    fn opting_out_reserves_no_attempt_but_check_now_can_run() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let initial = AppSettings {
            check_for_updates: Some(false),
            ..Default::default()
        };
        rawtonic_fs::atomic_write(&path, serde_json::to_vec(&initial).unwrap()).unwrap();
        // As the app finds it: migrated once at start-up.
        load_settings_file(&path).unwrap();
        let original = std::fs::read(&path).unwrap();
        assert!(
            reserve_update_check_at(&path, false, 100)
                .unwrap()
                .is_none()
        );
        assert_eq!(std::fs::read(&path).unwrap(), original);
        assert!(reserve_update_check_at(&path, true, 100).unwrap().is_some());
    }
}

/// The Tauri commands: the first read of the file runs in a blocking
/// worker, not on the main thread.
pub mod command {
    use super::{AppHandle, AppSettings};

    #[tauri::command]
    pub async fn load_settings(app_handle: AppHandle) -> Result<AppSettings, String> {
        tauri::async_runtime::spawn_blocking(move || {
            crate::state::settings::try_current(&app_handle).map(|s| (*s).clone())
        })
        .await
        .map_err(|e| e.to_string())?
    }
}

#[cfg(test)]
mod privacy_persistence_tests {
    #[test]
    fn acknowledgement_survives_settings_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let settings = super::AppSettings {
            privacy_notice_seen: Some(true),
            ..Default::default()
        };
        super::persist_settings_file(&path, &settings).unwrap();
        super::persist_settings_file(&path, &super::AppSettings::default()).unwrap();
        assert_eq!(
            super::load_settings_file(&path)
                .unwrap()
                .privacy_notice_seen,
            Some(true)
        );
    }
}

#[cfg(test)]
mod privacy_migration_tests {
    /// Settings saved by a version with the removed "zoom to 100 % on click"
    /// preference still load, with their other values.
    #[test]
    fn settings_with_a_removed_preference_still_load() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        std::fs::write(
            &path,
            br#"{"zoomPhotoToPixelClick":false,"zoomSpeedMultiplier":2.0}"#,
        )
        .unwrap();
        assert_eq!(
            super::load_settings_file(&path)
                .unwrap()
                .zoom_speed_multiplier,
            Some(2.0)
        );
    }

    #[test]
    fn existing_acknowledgement_moves_out_of_settings() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        std::fs::write(&path, br#"{"privacyNoticeSeen":true}"#).unwrap();
        assert_eq!(
            super::load_settings_file(&path)
                .unwrap()
                .privacy_notice_seen,
            Some(true)
        );
        std::fs::write(&path, b"{}").unwrap();
        assert_eq!(
            super::load_settings_file(&path)
                .unwrap()
                .privacy_notice_seen,
            Some(true)
        );
    }
}

#[cfg(test)]
mod decoder_preferences_tests {
    use super::*;
    use crate::state::develop::DevelopSession;
    use image::DynamicImage;
    use std::collections::HashMap;
    use std::sync::Arc;

    /// The "If a file exists" choice as the Export form sends and saves it
    /// (src/contracts/exportExistingFiles.json, pinned on its side by
    /// src/contracts/exportExistingFiles.test.ts).
    #[test]
    fn export_existing_files_contract() {
        use rawtonic_export::existing_files::ExistingFiles;
        let payloads: Value =
            serde_json::from_str(include_str!("../../src/contracts/exportExistingFiles.json"))
                .unwrap();
        let choices: Vec<ExistingFiles> = payloads["settings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|settings| {
                serde_json::from_value::<rawtonic_export::export_processing::ExportSettings>(
                    settings.clone(),
                )
                .unwrap()
                .existing_files
            })
            .collect();
        assert_eq!(
            choices,
            [
                ExistingFiles::KeepBoth,
                ExistingFiles::Ask,
                ExistingFiles::Skip,
                ExistingFiles::ReplaceIfChanged
            ]
        );
        let preset: ExportPreset = serde_json::from_value(payloads["preset"].clone()).unwrap();
        assert_eq!(preset.existing_files.as_deref(), Some("ask"));
        // Saved back as it came (the store rewrites every recipe).
        assert_eq!(
            serde_json::to_value(&preset).unwrap()["existingFiles"],
            "ask"
        );
        // A recipe saved before the choice keeps both.
        let mut older = payloads["settings"][0].clone();
        older.as_object_mut().unwrap().remove("existingFiles");
        let older: rawtonic_export::export_processing::ExportSettings =
            serde_json::from_value(older).unwrap();
        assert_eq!(older.existing_files, ExistingFiles::KeepBoth);
    }

    /// The JPEG file size limit survives a save of the recipe; a recipe
    /// without it (every one saved before) stays without it.
    #[test]
    fn export_preset_keeps_the_jpeg_size_limit() {
        let payloads: Value =
            serde_json::from_str(include_str!("../../src/contracts/exportExistingFiles.json"))
                .unwrap();
        let mut value = payloads["preset"].clone();
        assert!(value.get("maxFileKb").is_none());
        let plain: ExportPreset = serde_json::from_value(value.clone()).unwrap();
        assert!(
            serde_json::to_value(&plain)
                .unwrap()
                .get("maxFileKb")
                .is_none()
        );
        value["maxFileKb"] = 500.into();
        let preset: ExportPreset = serde_json::from_value(value).unwrap();
        assert_eq!(preset.max_file_kb, Some(500));
        assert_eq!(serde_json::to_value(&preset).unwrap()["maxFileKb"], 500);
    }

    #[test]
    fn decode_preference_event_matches_frontend() {
        let _statics = crate::multi_view_prefetch::tests::STATICS
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let payloads: Value = serde_json::from_str(include_str!(
            "../../src/contracts/decodePreferencesChanged.json"
        ))
        .unwrap();
        let before = AppSettings::default();
        let enabled = AppSettings {
            apply_preprocessing_to_non_raws: Some(true),
            ..before.clone()
        };
        let sharp = |settings: &AppSettings| AppSettings {
            raw_preprocessing_sharpening: Some(0.9),
            ..settings.clone()
        };
        let color_nr = AppSettings {
            raw_preprocessing_color_nr: Some(0.9),
            ..enabled.clone()
        };
        let linear = AppSettings {
            linear_raw_mode: "linear".into(),
            ..enabled.clone()
        };
        let develop = DevelopSession::default();
        for (before, after, key) in [
            (&before, &enabled, "rawAndNonRaw"),
            (&enabled, &before, "rawAndNonRaw"),
            (&enabled, &sharp(&enabled), "rawAndNonRaw"),
            (&enabled, &color_nr, "rawAndNonRaw"),
            (&before, &sharp(&before), "rawOnly"),
            (&enabled, &linear, "rawOnly"),
        ] {
            let from_frontend: DecodePreferencesChanged =
                serde_json::from_value(payloads[key].clone()).unwrap();
            let outgoing = forget_decodes_of_other_preferences(&develop, before, after).unwrap();
            assert_eq!(outgoing, from_frontend);
            assert_eq!(serde_json::to_value(outgoing).unwrap(), payloads[key]);
        }
    }

    fn cached(develop: &DevelopSession) -> bool {
        develop
            .decoded_image_cache
            .lock()
            .unwrap()
            .get("a")
            .is_some()
    }

    /// A change of any decode preference lets the decoded images go: the
    /// ones held were made under the old preferences. Other settings keep
    /// them.
    #[test]
    fn a_change_of_decode_preferences_clears_the_decoded_cache() {
        let _statics = crate::multi_view_prefetch::tests::STATICS
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let before = AppSettings::default();
        let changes: [(&str, AppSettings); 5] = [
            (
                "linearRawMode",
                AppSettings {
                    linear_raw_mode: "linear".to_string(),
                    ..before.clone()
                },
            ),
            (
                "rawPreprocessingColorNr",
                AppSettings {
                    raw_preprocessing_color_nr: Some(0.9),
                    ..before.clone()
                },
            ),
            (
                "rawPreprocessingSharpening",
                AppSettings {
                    raw_preprocessing_sharpening: Some(0.9),
                    ..before.clone()
                },
            ),
            (
                "applyPreprocessingToNonRaws",
                AppSettings {
                    apply_preprocessing_to_non_raws: Some(true),
                    ..before.clone()
                },
            ),
            (
                "useAppleRaw9",
                AppSettings {
                    use_apple_raw9: Some(true),
                    ..before.clone()
                },
            ),
        ];
        let fill = || {
            let develop = DevelopSession::default();
            develop.decoded_image_cache.lock().unwrap().insert(
                "a".into(),
                Arc::new(DynamicImage::new_rgb32f(2, 2)),
                HashMap::new(),
                None,
            );
            develop
        };
        for (name, after) in &changes {
            let develop = fill();
            assert!(forget_decodes_of_other_preferences(&develop, &before, after).is_some());
            assert!(!cached(&develop), "{name} kept the decoded images");
        }
        let develop = fill();
        let other = AppSettings {
            image_cache_size: Some(9),
            ..before.clone()
        };
        assert!(forget_decodes_of_other_preferences(&develop, &before, &other).is_none());
        assert!(cached(&develop), "an unrelated setting cleared them");
    }
}
