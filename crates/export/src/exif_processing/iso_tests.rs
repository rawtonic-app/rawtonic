//! ISO above 65,535 (EXIFISO1). PhotographicSensitivity is 16 bits, so a
//! camera stores 65,535 there, or nothing, and the value in ISOSpeed or
//! RecommendedExposureIndex.

use super::*;
use std::io::Cursor;

/// The sensitivity tags of a source or an export.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Tags {
    sensitivity: Option<u32>,
    kind: Option<u32>,
    index: Option<u32>,
    speed: Option<u32>,
    /// StandardOutputSensitivity.
    standard: Option<u32>,
}

fn tags(
    sensitivity: Option<u32>,
    kind: Option<u32>,
    index: Option<u32>,
    speed: Option<u32>,
) -> Tags {
    Tags {
        sensitivity,
        kind,
        index,
        speed,
        standard: None,
    }
}

/// What the source states, what its export carries, and the ISO shown.
fn cases() -> [(Tags, Tags, &'static str); 8] {
    let only = |iso| tags(Some(iso), None, None, None);
    let index = tags(Some(65_535), Some(2), Some(102_400), None);
    let speed = tags(Some(65_535), Some(3), None, Some(204_800));
    let both = tags(Some(65_535), Some(6), Some(102_400), Some(102_400));
    let standard = Tags {
        standard: Some(102_400),
        ..tags(Some(65_535), Some(1), None, None)
    };
    [
        (standard, standard, "102400"),
        (
            tags(None, None, None, Some(102_400)),
            tags(Some(65_535), Some(3), None, Some(102_400)),
            "102400",
        ),
        (index, index, "102400"),
        (speed, speed, "204800"),
        (both, both, "102400"),
        // Up to 65,535 an export carries what it did before.
        (
            tags(Some(3200), Some(2), Some(3200), None),
            only(3200),
            "3200",
        ),
        (tags(None, None, None, Some(3200)), only(3200), "3200"),
        // Nothing higher stated: nothing is made up.
        (
            tags(Some(65_535), Some(2), None, None),
            only(65_535),
            "65535",
        ),
    ]
}

/// A TIFF holding `source` as its EXIF.
fn source_bytes(source: Tags) -> Vec<u8> {
    let mut metadata = Metadata::new();
    metadata.set_tag(ExifTag::Make("Testmaker".to_string()));
    if let Some(v) = source.sensitivity {
        metadata.set_tag(ExifTag::ISO(vec![u16::try_from(v).unwrap()]));
    }
    if let Some(v) = source.kind {
        metadata.set_tag(ExifTag::SensitivityType(vec![u16::try_from(v).unwrap()]));
    }
    if let Some(v) = source.index {
        metadata.set_tag(ExifTag::RecommendedExposureIndex(vec![v]));
    }
    if let Some(v) = source.speed {
        metadata.set_tag(ExifTag::ISOSpeed(vec![v]));
    }
    if let Some(v) = source.standard {
        metadata.set_tag(ExifTag::StandardOutputSensitivity(vec![v]));
    }
    let mut bytes = Vec::new();
    image::DynamicImage::ImageRgb8(image::RgbImage::new(4, 4))
        .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Tiff)
        .unwrap();
    crate::tiff_exif::append_exif(&mut bytes, &metadata, None).unwrap();
    bytes
}

/// The sensitivity tags `metadata` puts into an exported file.
fn exported(metadata: &ExportMetadata, extension: &str, format: image::ImageFormat) -> Tags {
    let mut bytes = Vec::new();
    image::DynamicImage::ImageRgb8(image::RgbImage::new(4, 4))
        .write_to(&mut Cursor::new(&mut bytes), format)
        .unwrap();
    embed_export_metadata(&mut bytes, extension, metadata).unwrap();
    let exif = exif::Reader::new()
        .read_from_container(&mut Cursor::new(&bytes))
        .unwrap();
    let get = |tag| {
        exif.get_field(tag, exif::In::PRIMARY)
            .and_then(|f| f.value.get_uint(0))
    };
    Tags {
        sensitivity: get(exif::Tag::PhotographicSensitivity),
        kind: get(exif::Tag::SensitivityType),
        index: get(exif::Tag::RecommendedExposureIndex),
        speed: get(exif::Tag::ISOSpeed),
        standard: get(exif::Tag::StandardOutputSensitivity),
    }
}

const FORMATS: [(&str, image::ImageFormat); 3] = [
    ("jpg", image::ImageFormat::Jpeg),
    ("tif", image::ImageFormat::Tiff),
    ("png", image::ImageFormat::Png),
];

#[test]
fn an_export_carries_the_sensitivity_the_original_states() {
    let dir = tempfile::tempdir().unwrap();
    for (number, (source, expected, _)) in cases().into_iter().enumerate() {
        // A TIFF source, and a RAW the generic EXIF reader opens.
        for name in ["tif", "dng"] {
            let path = dir.path().join(format!("{number}.{name}"));
            std::fs::write(&path, source_bytes(source)).unwrap();
            for (extension, format) in FORMATS {
                let metadata = export_metadata_with(
                    path.to_str().unwrap(),
                    extension,
                    OutputColorSpace::Srgb,
                    true,
                    true,
                    false,
                    4,
                    4,
                    false,
                    &|| None,
                    &|| None,
                )
                .unwrap();
                assert_eq!(
                    exported(&metadata, extension, format),
                    expected,
                    "{source:?} from {name} to {extension}"
                );
            }
        }
    }
}

/// The decoder's metadata of a RAW the generic EXIF reader cannot open.
fn decoded(source: Tags) -> RawMetadata {
    let mut metadata = RawMetadata::default();
    metadata.exif.iso_speed_ratings = source.sensitivity.map(|v| u16::try_from(v).unwrap());
    metadata.exif.sensitivity_type = source.kind.map(|v| u16::try_from(v).unwrap());
    metadata.exif.recommended_exposure_index = source.index;
    metadata.exif.iso_speed = source.speed;
    metadata
}

#[test]
fn an_export_from_decoder_metadata_carries_the_stated_sensitivity() {
    // A PhotographicSensitivity below the limit stays beside a higher
    // ISOSpeed, which its type does not name.
    let below = tags(Some(51_200), Some(2), Some(51_200), Some(102_400));
    // Without a type, nothing says what that lower value records.
    let untyped = tags(Some(51_200), None, None, Some(102_400));
    // The decoder reads no StandardOutputSensitivity.
    let decodable = cases()
        .into_iter()
        .filter(|(source, ..)| source.standard.is_none());
    for (source, expected, _) in decodable.chain([(below, below, ""), (untyped, untyped, "")]) {
        let mut exif = Metadata::new();
        apply_decoder_exif(&mut exif, decoded(source));
        let metadata = ExportMetadata {
            exif,
            xmp: None,
            generated: false,
        };
        for (extension, format) in FORMATS {
            assert_eq!(
                exported(&metadata, extension, format),
                expected,
                "{source:?} to {extension}"
            );
        }
    }
}

#[test]
fn the_shown_sensitivity_is_the_real_one() {
    for (source, _, shown) in cases() {
        let bytes = source_bytes(source);
        for path in ["photo.tif", "photo.dng"] {
            let map = exif_data_with(path, &bytes, &|| None);
            // As the app reads it (`src/utils/captureInfo.ts`).
            let read = map
                .get("PhotographicSensitivity")
                .or_else(|| map.get("ISOSpeed"));
            assert_eq!(read.map(String::as_str), Some(shown), "{source:?} {path}");
        }
        if source.standard.is_none() {
            let map = exif_data_with("photo.cr3", b"no generic EXIF", &|| Some(decoded(source)));
            assert_eq!(map["PhotographicSensitivity"], shown, "{source:?} decoder");
        }
    }
}

/// A source without SensitivityType: beside 65,535 the export names the one
/// that follows from the fields above it, and shows the ISO the source did.
#[test]
fn a_missing_type_follows_from_the_fields_above_65535() {
    let (sos, rei, speed) = (102_400, 128_000, 204_800);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("source.tif");
    for (kind, standard, index, iso_speed) in [
        (1, Some(sos), None, None),
        (2, None, Some(rei), None),
        (3, None, None, Some(speed)),
        (4, Some(sos), Some(rei), None),
        (5, Some(sos), None, Some(speed)),
        (6, None, Some(rei), Some(speed)),
        (7, Some(sos), Some(rei), Some(speed)),
        // A field up to 65,535 is not the one 65,535 stands for.
        (3, None, Some(3200), Some(speed)),
    ] {
        let source = Tags {
            standard,
            ..tags(Some(65_535), None, index, iso_speed)
        };
        let bytes = source_bytes(source);
        std::fs::write(&path, &bytes).unwrap();
        let metadata = export_metadata_with(
            path.to_str().unwrap(),
            "tif",
            OutputColorSpace::Srgb,
            true,
            true,
            false,
            4,
            4,
            false,
            &|| None,
            &|| None,
        )
        .unwrap();
        let expected = Tags {
            kind: Some(kind),
            ..source
        };
        assert_eq!(
            exported(&metadata, "tif", image::ImageFormat::Tiff),
            expected,
            "{source:?}"
        );

        let mut export = Vec::new();
        image::DynamicImage::ImageRgb8(image::RgbImage::new(4, 4))
            .write_to(&mut Cursor::new(&mut export), image::ImageFormat::Tiff)
            .unwrap();
        embed_export_metadata(&mut export, "tif", &metadata).unwrap();
        let shown = |bytes: &[u8]| {
            exif_data_with("photo.tif", bytes, &|| None)["PhotographicSensitivity"].clone()
        };
        assert_eq!(shown(&export), shown(&bytes), "{source:?}");
    }
}
