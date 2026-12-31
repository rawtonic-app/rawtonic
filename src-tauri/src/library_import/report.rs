// SPDX-License-Identifier: AGPL-3.0-or-later
//! What an import left out, as codes and parameters: the frontend says it in
//! the photographer's language (`components/session/importReport.ts`, which
//! needs a sentence in every language for every code listed here).

use std::path::Path;

use serde::Serialize;

macro_rules! codes {
    ($(#[$meta:meta])* $name:ident { $($(#[$doc:meta])* $code:ident,)* }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
        #[serde(rename_all = "camelCase")]
        pub enum $name { $($(#[$doc])* $code,)* }

        #[cfg(test)]
        impl $name {
            pub const ALL: &[Self] = &[$(Self::$code,)*];
        }
    };
}

codes!(
    /// A setting of the other editor that an imported edit does not hold (or
    /// holds only approximately). The order here is the order of groups with
    /// equally many photos.
    LeftOutCode {
        /// `detail`: the profile's name.
        Profile,
        Calibration,
        RemoveAreas,
        LensBlur,
        CurveSaturation,
        LocalCorrections,
        /// `detail`: `auto`, `full`, `level`, `vertical` or `guided`.
        Upright,
        /// `detail`: the lens.
        LensProfile,
        LensProfileUnnamed,
        PerspectiveStrength,
        /// `detail`: the controls, as Lightroom names them.
        LegacyProcess,
        ToneCurveApproximate,
        /// `detail`: the curve's name.
        ToneCurveNoPoints,
        /// `detail`: the swatches the Color Editor holds.
        PointColor,
        Subtract,
        /// `detail`: the masks' names.
        MasksSkipped,
    }
);

codes!(
    /// Why a smart collection was left out, or what an imported one depends
    /// on.
    SmartNoteCode {
        RulesUnreadable,
        /// `detail`: the criterion and its operation, as Lightroom names them.
        NoCounterpart,
        /// `detail`: Lightroom's word for how the rules combine.
        Combination,
        FilledFromFiles,
        FilledFromFilesCamera,
    }
);

/// One setting left out of one or more imported edits (photographs and
/// virtual copies).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LeftOut {
    pub code: LeftOutCode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    pub count: usize,
    /// Up to three of them ([`short_name`]).
    pub examples: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SmartNote {
    /// The smart collection.
    pub name: String,
    pub code: SmartNoteCode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// The last folder and the file name, with the copy's name: enough to tell
/// two photographs of one name apart without the whole path.
pub fn short_name(path: &Path, copy: Option<&str>) -> String {
    let file = path.file_name().map(|n| n.to_string_lossy());
    let folder = path
        .parent()
        .and_then(Path::file_name)
        .map(|n| n.to_string_lossy());
    let mut name = match (folder, file) {
        (Some(folder), Some(file)) => format!("{folder}/{file}"),
        (None, Some(file)) => file.into_owned(),
        _ => path.display().to_string(),
    };
    if let Some(copy) = copy {
        name.push_str(&format!(" ({copy})"));
    }
    name
}
