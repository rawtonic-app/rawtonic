use crate::RawImage;
use crate::bits::Endian;
use crate::cfa::PlaneColor;
use crate::cfa::*;
use crate::decoders::*;
use crate::formats::tiff::Entry;
use crate::formats::tiff::IFD;
use crate::formats::tiff::Rational;
use crate::formats::tiff::Value;
use crate::formats::tiff::ifd::OffsetMode;
use crate::imgop::Dim2;
use crate::imgop::Point;
use crate::imgop::Rect;
use crate::imgop::matrix::*;
use crate::imgop::xyz::*;
use crate::tags::DngTag;
use crate::tags::TiffCommonTag;
use rayon::prelude::*;

#[derive(Debug, Clone)]
pub struct DngDecoder<'a> {
  rawloader: &'a RawLoader,
  tiff: GenericTiffReader,
}

impl<'a> DngDecoder<'a> {
  pub fn new(_file: &RawSource, tiff: GenericTiffReader, rawloader: &'a RawLoader) -> Result<DngDecoder<'a>> {
    Ok(DngDecoder { tiff, rawloader })
  }

  /// Rawtonic patch (LENSID1): a Pentax maker note, from the Exif IFD or, in
  /// the DNGs the camera writes itself, from the DNGPrivateData tag, which
  /// holds the maker note as it is in a PEF (its offsets relative to the
  /// tag's data).
  fn pentax_makernote(&self, file: &RawSource) -> Option<IFD> {
    let root = self.tiff.root_ifd();
    let reader = &mut file.reader();
    // `parse_makernote` reads a fixed header and slices by it: only a Pentax
    // header long enough for it is passed on.
    if let Some(exif) = root.get_sub_ifd(ExifTag::ExifOffset)
      && let Some(Entry {
        value: Value::Undefined(note), ..
      }) = exif.get_entry(ExifTag::MakerNotes)
      && (note.starts_with(b"PENTAX \0") && note.len() >= 12 || note.starts_with(b"AOC\0") && note.len() >= 12)
      && let Ok(Some(makernote)) = exif.parse_makernote(reader, OffsetMode::Absolute, &[])
    {
      return Some(makernote);
    }
    let entry = root.get_entry(DngTag::DNGPrivateData)?;
    let data = match &entry.value {
      Value::Byte(data) | Value::Undefined(data) => data,
      _ => return None,
    };
    if data.len() < 10 || &data[..6] != b"PENTAX" {
      return None;
    }
    let endian = if &data[8..10] == b"II" { Endian::Little } else { Endian::Big };
    let offset = entry.offset()? as u32;
    // The IFD starts 10 bytes into the data; its offsets count from the data.
    IFD::new(reader, offset.wrapping_add(10), root.base, offset as i32, endian, &[]).ok()
  }

  /// Rawtonic patch (RAWL1): whether the file's lossless JPEG stores category
  /// 16 differences with 16 extra bits, as DNG versions before 1.1 do.
  fn ljpeg_dng_bug(&self) -> bool {
    // Exactly four BYTE values; a missing or malformed tag keeps the
    // compliant decoding.
    let version = self.tiff.root_ifd().get_entry(DngTag::DNGVersion).and_then(|entry| match &entry.value {
      Value::Byte(bytes) => <[u8; 4]>::try_from(bytes.as_slice()).ok(),
      _ => None,
    });
    dng_version_has_ljpeg_bug(version)
  }
}

/// Rawtonic patch (RAWL1): DNG versions before 1.1.0.0 (dcraw's
/// `dng_version < 0x1010000`); files without a version keep the compliant
/// decoding.
fn dng_version_has_ljpeg_bug(version: Option<[u8; 4]>) -> bool {
  version.is_some_and(|version| (crate::dng::DNG_VERSION_V1_0..crate::dng::DNG_VERSION_V1_1).contains(&version))
}

#[cfg(test)]
mod rawtonic_dng_version_tests {
  use super::*;

  #[test]
  fn only_dng_versions_before_1_1_use_the_ljpeg_extra_bits() {
    assert!(dng_version_has_ljpeg_bug(Some([1, 0, 0, 0])));
    assert!(dng_version_has_ljpeg_bug(Some([1, 0, 9, 9])));
    assert!(!dng_version_has_ljpeg_bug(Some([1, 1, 0, 0])));
    assert!(!dng_version_has_ljpeg_bug(Some([1, 4, 0, 0])));
    assert!(!dng_version_has_ljpeg_bug(Some([2, 0, 0, 0])));
    assert!(!dng_version_has_ljpeg_bug(None));
    // a malformed all-zero version keeps the compliant decoding
    assert!(!dng_version_has_ljpeg_bug(Some([0, 0, 0, 0])));
  }

  /// A 16-bit lossless DNG whose samples jump by 32768 (category 16
  /// differences, no extra bits in a compliant stream), with its DNGVersion
  /// tag set to `version`, and its samples.
  fn lossless_dng_with_category_16(version: [u8; 4]) -> (Vec<u8>, Vec<u16>) {
    use crate::decoders::Camera;
    use crate::dng::writer::DngWriter;
    use crate::dng::{CropMode, DNG_VERSION_V1_4, DngCompression, DngPhotometricConversion};
    use crate::pixarray::PixU16;
    use crate::rawimage::{BlackLevel, CFAConfig, RawImage, RawPhotometricInterpretation, WhiteLevel};
    use std::io::Cursor;

    let (width, height) = (32, 16);
    let samples: Vec<u16> = (0..width * height).map(|i| if (i / width) % 2 == 0 { 0 } else { 32768 }).collect();
    let mut camera = Camera::new();
    camera.make = "Rawtonic".to_string();
    camera.model = "Category 16 Test".to_string();
    camera.clean_make = camera.make.clone();
    camera.clean_model = camera.model.clone();
    camera.cfa = CFA::new("RGGB");
    let photometric = RawPhotometricInterpretation::Cfa(CFAConfig::new_from_camera(&camera));
    let image = RawImage::new(
      camera,
      PixU16::new_with(samples.clone(), width, height),
      1,
      [1.0, 1.0, 1.0, f32::NAN],
      photometric,
      Some(BlackLevel::new(&[0_u16; 4], 2, 2, 1)),
      Some(WhiteLevel::new(vec![65535])),
      false,
    )
    .unwrap();
    let mut buf = Cursor::new(Vec::new());
    let mut dng = DngWriter::new(&mut buf, DNG_VERSION_V1_4).unwrap();
    let mut raw = dng.subframe(0);
    raw
      .raw_image(&image, CropMode::None, DngCompression::Lossless, DngPhotometricConversion::Original, 1)
      .unwrap();
    raw.finalize().unwrap();
    dng.load_base_tags(&image).unwrap();
    dng.close().unwrap();
    let mut data = buf.into_inner();
    // The writer states DNG 1.6: replace the tag's inline value (little
    // endian entry: tag 0xc612, type BYTE, count 4).
    let entry = [0x12, 0xc6, 0x01, 0x00, 0x04, 0x00, 0x00, 0x00, 1, 6, 0, 0];
    let at = data.windows(entry.len()).position(|window| window == entry).expect("DNGVersion entry");
    data[at + 8..at + 12].copy_from_slice(&version);
    (data, samples)
  }

  fn decoded_samples(data: &[u8]) -> Option<Vec<u16>> {
    let image = crate::decode(&RawSource::new_from_slice(data), &RawDecodeParams::default()).ok()?;
    match image.data {
      RawImageData::Integer(data) => Some(data),
      RawImageData::Float(_) => None,
    }
  }

  #[test]
  fn lossless_jpeg_of_a_whole_dng_follows_its_version() {
    // Compliant: DNG 1.1 and later, and a malformed all-zero version
    for version in [[1, 6, 0, 0], [1, 1, 0, 0], [0, 0, 0, 0]] {
      let (data, samples) = lossless_dng_with_category_16(version);
      assert_eq!(decoded_samples(&data), Some(samples), "DNG version {version:?}");
    }
    // DNG 1.0 reads 16 extra bits after every category 16 code, which this
    // compliant stream does not have: the samples come out different (or
    // the stream ends early).
    let (data, samples) = lossless_dng_with_category_16([1, 0, 0, 0]);
    assert_ne!(decoded_samples(&data), Some(samples));
  }
}

#[cfg(test)]
mod cfa_phase_tests {
  use super::*;
  use crate::dng::writer::DngWriter;
  use crate::dng::{CropMode, DNG_VERSION_V1_4, DngCompression, DngPhotometricConversion};
  use crate::pixarray::PixU16;
  use crate::rawimage::WhiteLevel;
  use std::io::Cursor;

  fn check_color_channels(pattern: &str, left: usize, top: usize) {
    let (width, height) = (32, 24);
    let rgb = [1000_u16, 2000, 3000];
    let cfa = CFA::new(pattern);
    let samples = (0..width * height).map(|i| rgb[cfa.color_at(i / width, i % width)]).collect();
    let camera = Camera {
      make: "Rawtonic".to_string(),
      model: "CFA phase test".to_string(),
      active_area: Some([left, top, 0, 0]),
      cfa,
      ..Default::default()
    };
    let photometric = RawPhotometricInterpretation::Cfa(CFAConfig::new_from_camera(&camera));
    let image = RawImage::new(
      camera,
      PixU16::new_with(samples, width, height),
      1,
      [1.0, 1.0, 1.0, f32::NAN],
      photometric,
      None,
      Some(WhiteLevel::new(vec![65535])),
      false,
    )
    .unwrap();

    let mut bytes = Cursor::new(Vec::new());
    let mut dng = DngWriter::new(&mut bytes, DNG_VERSION_V1_4).unwrap();
    let mut raw = dng.subframe(0);
    // The writer stores the pattern at ActiveArea, but keeps the full mosaic.
    raw
      .raw_image(
        &image,
        CropMode::ActiveArea,
        DngCompression::Uncompressed,
        DngPhotometricConversion::Original,
        1,
      )
      .unwrap();
    raw.finalize().unwrap();
    dng.load_base_tags(&image).unwrap();
    dng.close().unwrap();

    let decoded = crate::decode(&RawSource::new_from_slice(bytes.get_ref()), &RawDecodeParams::default()).unwrap();
    let area = decoded.active_area.unwrap();
    assert_eq!((area.p.x, area.p.y), (left, top));
    let RawPhotometricInterpretation::Cfa(config) = decoded.photometric else {
      panic!("expected a CFA mosaic");
    };
    let RawImageData::Integer(samples) = decoded.data else {
      panic!("expected integer samples");
    };
    for y in top..height {
      for x in left..width {
        assert_eq!(samples[y * width + x], rgb[config.cfa.color_at(y, x)], "channel at ({x}, {y})");
      }
    }
  }

  #[test]
  fn bayer_channels_follow_active_area_origin() {
    for (left, top) in [(0, 0), (4, 2), (1, 0), (0, 1), (3, 1)] {
      check_color_channels("RGGB", left, top);
    }
  }

  #[test]
  fn xtrans_channels_follow_active_area_origin() {
    for (left, top) in [(0, 0), (12, 6), (4, 0), (0, 1), (4, 7)] {
      check_color_channels("GGRGGBGGBGGRBRGRBGGGBGGRGGRGGBRBGBRG", left, top);
    }
  }
}

/// Rawtonic patch (LJD1): a JPEG-to-DNG as Lightroom writes it for a
/// converted JPEG, built for this test from a synthetic image (no
/// photograph): LinearRaw RGB, 75x45 in 32x32 tiles (edge tiles padded),
/// each a progressive JPEG with 4:2:0 chroma (Compression 34892), and an
/// 8-bit LinearizationTable to 16-bit linear (the sRGB curve, 65535 at
/// code 255). Left 40 columns white (255), right grey (128) with a red
/// block at rows 10..30, columns 50..70.
#[cfg(test)]
mod rawtonic_lossy_jpeg_tests {
  use super::*;

  #[test]
  fn progressive_subsampled_jpeg_tiles_with_a_linearization_table() {
    let data = include_bytes!("dng_lossy_jpeg_test.dng");
    let image = crate::decode(&RawSource::new_from_slice(data), &RawDecodeParams::default()).expect("decodes");
    assert_eq!((image.width, image.height, image.cpp), (75, 45, 3));
    let RawImageData::Integer(samples) = image.data else {
      panic!("integer samples expected");
    };
    let at = |x: usize, y: usize| &samples[(y * 75 + x) * 3..(y * 75 + x) * 3 + 3];
    // sRGB code 254 is 64 952: the dither of code 255 stays within
    // 65 389..=65 535 and never wraps around to near black, in every tile
    // the white area covers.
    for y in 0..45 {
      for x in 0..36 {
        for &v in at(x, y) {
          assert!(v >= 65_389, "white at ({x}, {y}) decoded to {v}");
        }
      }
    }
    // Code 128 is 14 146 (neighbours 13 909 and 14 387), across the tile
    // edge at column 64 and in the padded right and bottom edge tiles.
    for (x, y) in [(45, 2), (72, 40), (74, 44), (60, 35)] {
      for &v in at(x, y) {
        assert!((13_950..=14_350).contains(&v), "grey at ({x}, {y}) decoded to {v}");
      }
    }
    let red = at(60, 20);
    assert!(red[0] > 30_000 && red[1] < 2_000 && red[2] < 2_000, "red block decoded to {red:?}");
  }
}

/// Rawtonic patch (LENSID1): the DNG 1.6 transparency mask of a Lightroom
/// panorama, on a hand-built linear DNG (no photograph): 4x2 pixels,
/// 16-bit RGB, the second IFD NewSubFileType 4 with an 8-bit mask.
#[cfg(test)]
mod rawtonic_transparency_mask_tests {
  use super::*;

  fn entry(out: &mut Vec<u8>, tag: u16, kind: u16, count: u32, value: u32) {
    out.extend_from_slice(&tag.to_le_bytes());
    out.extend_from_slice(&kind.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&value.to_le_bytes());
  }

  fn dng(mask: &[u8; 8], with_mask: bool) -> Vec<u8> {
    dng_with(mask, with_mask, "Rawtonic", None)
  }

  /// `note`: an Exif IFD whose MakerNote is these bytes.
  fn dng_with(mask: &[u8; 8], with_mask: bool, make: &str, note: Option<&[u8]>) -> Vec<u8> {
    let pixels: Vec<u8> = (0..8 * 3).flat_map(|_| 40000u16.to_le_bytes()).collect();
    let mut data = vec![b'I', b'I', 42, 0, 0, 0, 0, 0];
    let pixel_at = data.len() as u32;
    data.extend_from_slice(&pixels);
    let mask_at = data.len() as u32;
    data.extend_from_slice(mask);
    let bits_at = data.len() as u32;
    for _ in 0..3 {
      data.extend_from_slice(&16u16.to_le_bytes());
    }
    let name_at = data.len() as u32;
    data.extend_from_slice(make.as_bytes());
    data.push(0);
    let model_at = data.len() as u32;
    data.extend_from_slice(b"Mask Test\0");
    if data.len() % 2 == 1 {
      data.push(0);
    }
    let note_at = data.len() as u32;
    if let Some(note) = note {
      data.extend_from_slice(note);
      if note.len() % 2 == 1 {
        data.push(0);
      }
    }
    let ifd0 = data.len() as u32;
    let next0 = ifd0 + 2 + 12 * 17 + 4;
    let exif_at = next0 + if with_mask { 2 + 12 * 11 + 4 } else { 0 };
    let count = 17u16;
    data.extend_from_slice(&count.to_le_bytes());
    entry(&mut data, 254, 4, 1, 0);
    entry(&mut data, 256, 4, 1, 4);
    entry(&mut data, 257, 4, 1, 2);
    entry(&mut data, 258, 3, 3, bits_at);
    entry(&mut data, 259, 3, 1, 1);
    entry(&mut data, 262, 3, 1, 34892);
    entry(&mut data, 271, 2, make.len() as u32 + 1, name_at);
    entry(&mut data, 272, 2, 10, model_at);
    entry(&mut data, 273, 4, 1, pixel_at);
    entry(&mut data, 277, 3, 1, 3);
    entry(&mut data, 278, 4, 1, 2);
    entry(&mut data, 279, 4, 1, pixels.len() as u32);
    entry(&mut data, 284, 3, 1, 1);
    entry(&mut data, 34665, 4, 1, exif_at);
    entry(&mut data, 50706, 1, 4, u32::from_le_bytes([1, 4, 0, 0]));
    entry(&mut data, 50708, 2, 10, model_at);
    entry(&mut data, 50717, 4, 1, 65535);
    data.extend_from_slice(&(if with_mask { next0 } else { 0 }).to_le_bytes());
    assert_eq!(data.len() as u32, next0);
    if with_mask {
      data.extend_from_slice(&11u16.to_le_bytes());
      entry(&mut data, 254, 4, 1, 4);
      entry(&mut data, 256, 4, 1, 4);
      entry(&mut data, 257, 4, 1, 2);
      entry(&mut data, 258, 3, 1, 8);
      entry(&mut data, 259, 3, 1, 1);
      entry(&mut data, 262, 3, 1, 4);
      entry(&mut data, 273, 4, 1, mask_at);
      entry(&mut data, 277, 3, 1, 1);
      entry(&mut data, 278, 4, 1, 2);
      entry(&mut data, 279, 4, 1, 8);
      entry(&mut data, 284, 3, 1, 1);
      data.extend_from_slice(&0u32.to_le_bytes());
    }
    if let Some(note) = note {
      assert_eq!(data.len() as u32, exif_at);
      data.extend_from_slice(&1u16.to_le_bytes());
      entry(&mut data, 37500, 7, note.len() as u32, note_at);
      data.extend_from_slice(&0u32.to_le_bytes());
    }
    data[4..8].copy_from_slice(&ifd0.to_le_bytes());
    data
  }

  fn decoded(data: &[u8]) -> Vec<u16> {
    let image = crate::decode(&RawSource::new_from_slice(data), &RawDecodeParams::default()).expect("decodes");
    assert_eq!((image.width, image.height, image.cpp), (4, 2, 3));
    match image.data {
      RawImageData::Integer(samples) => samples,
      RawImageData::Float(_) => panic!("integer samples expected"),
    }
  }

  #[test]
  fn transparent_pixels_become_black_and_opaque_ones_stay() {
    // Mask columns: transparent, the ramp's start (0.1), half, opaque.
    let samples = decoded(&dng(&[0, 26, 128, 255, 0, 26, 128, 255], true));
    let pixel = |i: usize| samples[i * 3];
    // fully transparent: black; at 0.1 and below: black; opaque: unchanged
    assert_eq!(pixel(0), 0);
    assert_eq!(pixel(3), 40000);
    assert_eq!(pixel(4), 0);
    assert_eq!(pixel(7), 40000);
    // 26/255 = 0.102: nearly black; 128/255 = 0.502: scaled by (0.502-0.1)/0.8
    assert!(pixel(1) < 400, "{}", pixel(1));
    let half = pixel(2) as f32 / 40000.0;
    assert!((half - 0.5).abs() < 0.02, "{half}");
    // the same image without a mask is not touched
    let plain = decoded(&dng(&[0; 8], false));
    assert!(plain.iter().all(|&v| v == 40000));
  }

  /// A damaged Exif MakerNote of a Pentax DNG (a 12-byte note with another
  /// maker's header, one cut short) never panics reading its metadata.
  #[test]
  fn a_short_or_foreign_maker_note_of_a_pentax_dng_is_ignored() {
    for note in [&b"FUJIFILM\0\0\0\0"[..], b"PENTAX", b"AOC\0", b"SONY DSC \0\0\0", b"x"] {
      let data = dng_with(&[255; 8], false, "PENTAX", Some(note));
      let source = RawSource::new_from_slice(&data);
      let decoder = crate::get_decoder(&source).expect("decoder");
      let metadata = decoder.raw_metadata(&source, &RawDecodeParams::default()).expect("metadata");
      assert_eq!(metadata.stated_lens_name, None);
    }
  }
}

/// DNG format encapsulation for analyzer
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DngFormat {
  tiff: GenericTiffReader,
}

impl<'a> Decoder for DngDecoder<'a> {
  fn raw_image(&self, file: &RawSource, _params: &RawDecodeParams, dummy: bool) -> Result<RawImage> {
    let raw = self.get_raw_ifd()?;
    let width = fetch_tiff_tag!(raw, TiffCommonTag::ImageWidth).force_usize(0);
    let height = fetch_tiff_tag!(raw, TiffCommonTag::ImageLength).force_usize(0);
    let cpp = fetch_tiff_tag!(raw, TiffCommonTag::SamplesPerPixel).force_usize(0);
    let bits = fetch_tiff_tag!(raw, TiffCommonTag::BitsPerSample).force_u32(0);
    // Rawtonic patch (RWH1; dnglab ab0672e5): 1 to 4 samples per pixel,
    // checked before anything is sized by it.
    if !(1..=4).contains(&cpp) {
      return Err(RawlerError::DecoderFailed(format!("DNG: {} samples per pixel", cpp)));
    }
    let orientation = Orientation::from_tiff(self.tiff.root_ifd());

    let mut cam = self.make_camera(raw, width, height)?;
    // If we know the camera, re-use the clean names
    if let Ok(known_cam) = self
      .rawloader
      .check_supported_with_mode(self.tiff.root_ifd(), "dng")
      .or_else(|_| self.rawloader.check_supported(self.tiff.root_ifd()))
    {
      cam.clean_make = known_cam.clean_make;
      cam.clean_model = known_cam.clean_model;
      cam.hints.extend_from_slice(&known_cam.hints);
      cam.params.extend(known_cam.params.iter().map(|(k, v)| (k.clone(), v.clone())));
    } else {
      log::debug!("DNG: camera {} / {} is not in the camera catalog", cam.make, cam.model);
      // panic!("Camera {} / {} is not in the camera catalog", cam.make, cam.model);
    }

    let blacklevel = self.get_blacklevels(raw)?;
    // Rawtonic patch (RWH1): `get_whitelevels` checks the sample count first,
    // and the default is only built when the file has no levels.
    let whitelevel = self.get_whitelevels(raw)?.or_else(|| Some(WhiteLevel::new_bits(bits, cpp)));

    let photometric = match fetch_tiff_tag!(raw, TiffCommonTag::PhotometricInt).force_u32(0) {
      1 => RawPhotometricInterpretation::BlackIsZero,
      32803 => RawPhotometricInterpretation::Cfa(CFAConfig::new_from_camera(&cam)),
      34892 => RawPhotometricInterpretation::LinearRaw,
      // Rawtonic patch (RWH1): an error, not a panic.
      other => return Err(RawlerError::DecoderFailed(format!("DNG: unsupported PhotometricInterpretation {}", other))),
    };

    // RAWTONIC: a dummy (metadata-only) decode skips the pixels, as the other
    // decoders do; it decompressed the whole image (a second full decode of
    // every DNG for its colour data).
    let raw_data = if dummy {
      match SampleFormat::extract(raw)?.unwrap_or(SampleFormat::Uint) {
        SampleFormat::IEEEFP => RawImageData::Float(Vec::new()),
        _ => RawImageData::Integer(Vec::new()),
      }
    } else {
      // Rawtonic patch (RAWL1; dnglab 8599522): DNG versions before 1.1
      // store category 16 differences of lossless JPEG with 16 extra bits.
      plain_image_from_ifd_ext(raw, file, self.ljpeg_dng_bug())?
    };
    let mut raw_data = raw_data;
    if !dummy && cpp == 3 && matches!(photometric, RawPhotometricInterpretation::LinearRaw) {
      self.apply_transparency_mask(file, &mut raw_data, width, height, blacklevel.as_ref());
    }
    let wb_coeffs = self.get_wb(&cam)?;
    let mut image = RawImage::new_with_data(cam, raw_data, width * cpp, height, cpp, wb_coeffs, photometric, blacklevel, whitelevel, dummy)?;
    image.orientation = orientation;
    // Rawtonic: DNGs that state no black level but mark masked (covered)
    // sensor areas carry the black there; Camera Raw measures it (Adobe DNG
    // Converter files of the EOS-1Ds Mark II: BlackLevel 0, shadows 5 EV too
    // bright without it).
    if cpp == 1 && !dummy && image.blacklevel.levels.iter().all(|v| v.as_f32() == 0.0) {
      let areas = self.get_masked_areas(raw);
      if let (false, RawImageData::Integer(data)) = (areas.is_empty(), &image.data) {
        let (mut sum, mut count) = (0.0f64, 0usize);
        for area in &areas {
          for row in area.p.y..(area.p.y + area.d.h).min(height) {
            for col in area.p.x..(area.p.x + area.d.w).min(width) {
              sum += data[row * width + col] as f64;
              count += 1;
            }
          }
        }
        // Files whose data are already black-subtracted keep only a noise
        // floor of a few codes there (iPhone, Leica M10): left alone.
        let white = image.whitelevel.0.first().copied().unwrap_or(u16::MAX as u32) as f64;
        if count > 0 && sum / count as f64 >= 0.005 * white {
          image.blacklevel = BlackLevel::new(&[(sum / count as f64) as f32], 1, 1, 1);
        }
      }
    }
    Ok(image)
  }

  fn format_dump(&self) -> FormatDump {
    FormatDump::Dng(DngFormat { tiff: self.tiff.clone() })
  }

  fn raw_metadata(&self, file: &RawSource, _params: &RawDecodeParams) -> Result<RawMetadata> {
    let raw = self.get_raw_ifd()?;
    let width = fetch_tiff_tag!(raw, TiffCommonTag::ImageWidth).force_usize(0);
    let height = fetch_tiff_tag!(raw, TiffCommonTag::ImageLength).force_usize(0);
    let mut cam = self.make_camera(raw, width, height)?;
    // If we know the camera, re-use the clean names
    if let Ok(known_cam) = self.rawloader.check_supported(self.tiff.root_ifd()) {
      cam.clean_make = known_cam.clean_make;
      cam.clean_model = known_cam.clean_model;
    }
    let exif = Exif::new(self.tiff.root_ifd())?;
    // Rawtonic patch (LENSID1): a Pentax or Ricoh DNG names its lens only by
    // the maker note's LensRec code, as its PEF does.
    let names_lens = self
      .tiff
      .root_ifd()
      .get_sub_ifd(ExifTag::ExifOffset)
      .and_then(|ifd| ifd.get_entry(ExifTag::LensModel))
      .is_some_and(|entry| match &entry.value {
        Value::Ascii(text) => text
          .strings()
          .iter()
          .any(|name| !name.trim_matches(|c: char| c.is_whitespace() || c == '\0').is_empty()),
        _ => true,
      });
    let lens = if exif.lens_model.is_none() && !names_lens && matches!(cam.clean_make.to_ascii_uppercase().as_str(), "PENTAX" | "RICOH") {
      self
        .pentax_makernote(file)
        .and_then(|makernote| super::pef::pentax_lens_from_makernote(&cam, &makernote))
    } else {
      None
    };
    // The lens stays out of `exif` and `lens` (the file's EXIF, an export with
    // its metadata and lens detection are what the file states): its name is
    // only offered for the catalog.
    let mut mdata = RawMetadata::new(&cam, exif);
    mdata.stated_lens_name = lens.map(|lens| format!("{} {}", lens.lens_make, lens.lens_model));
    Ok(mdata)
  }

  fn thumbnail_image(&self, file: &RawSource, _params: &RawDecodeParams) -> Result<Option<DynamicImage>> {
    if let Some(thumb_ifd) = Some(self.tiff.root_ifd()).filter(|ifd| ifd.get_entry(TiffCommonTag::NewSubFileType).map(|entry| entry.force_u16(0)) == Some(1)) {
      Ok(Some(dynamic_image_from_ifd(thumb_ifd, file)?))
    } else {
      Ok(None)
    }
  }

  fn full_image(&self, file: &RawSource, params: &RawDecodeParams) -> Result<Option<DynamicImage>> {
    if params.image_index != 0 {
      return Ok(None);
    }
    if let Some(sub_ifds) = self.tiff.root_ifd().get_sub_ifd_all(TiffCommonTag::SubIFDs) {
      let first_ifd = sub_ifds
        .iter()
        .find(|ifd| ifd.get_entry(TiffCommonTag::NewSubFileType).map(|entry| entry.force_u32(0)) == Some(1));
      if let Some(preview_ifd) = first_ifd {
        return Ok(Some(dynamic_image_from_ifd(preview_ifd, file)?));
      }
    }
    Ok(None)
  }

  fn ifd(&self, wk_ifd: WellKnownIFD) -> Result<Option<Rc<IFD>>> {
    Ok(match wk_ifd {
      WellKnownIFD::Root => Some(Rc::new(self.tiff.root_ifd().clone())),
      WellKnownIFD::Raw => Some(Rc::new(self.get_raw_ifd()?.clone())),
      WellKnownIFD::Exif => self
        .tiff
        .root_ifd()
        .get_sub_ifd_all(ExifTag::ExifOffset)
        .and_then(|list| list.get(0))
        .cloned()
        .map(Rc::new),
      WellKnownIFD::ExifGps => self
        .tiff
        .root_ifd()
        .get_sub_ifd_all(ExifTag::GPSInfo)
        .and_then(|list| list.get(0))
        .cloned()
        .map(Rc::new),
      WellKnownIFD::VirtualDngRawTags => {
        let mut ifd = IFD::default();
        IFD::copy_tag(&mut ifd, self.get_raw_ifd()?, DngTag::OpcodeList1);
        IFD::copy_tag(&mut ifd, self.get_raw_ifd()?, DngTag::OpcodeList2);
        IFD::copy_tag(&mut ifd, self.get_raw_ifd()?, DngTag::OpcodeList3);
        IFD::copy_tag(&mut ifd, self.get_raw_ifd()?, DngTag::NoiseProfile);
        IFD::copy_tag(&mut ifd, self.get_raw_ifd()?, DngTag::BayerGreenSplit);
        IFD::copy_tag(&mut ifd, self.get_raw_ifd()?, DngTag::ChromaBlurRadius);
        IFD::copy_tag(&mut ifd, self.get_raw_ifd()?, DngTag::AntiAliasStrength);
        IFD::copy_tag(&mut ifd, self.get_raw_ifd()?, DngTag::NoiseReductionApplied);
        IFD::copy_tag(&mut ifd, self.get_raw_ifd()?, DngTag::ProfileGainTableMap);
        IFD::copy_tag(&mut ifd, self.get_raw_ifd()?, DngTag::CameraCalibration1);
        IFD::copy_tag(&mut ifd, self.get_raw_ifd()?, DngTag::CameraCalibration2);
        IFD::copy_tag(&mut ifd, self.get_raw_ifd()?, DngTag::CameraCalibration3);
        IFD::copy_tag(&mut ifd, self.get_raw_ifd()?, DngTag::ForwardMatrix1);
        IFD::copy_tag(&mut ifd, self.get_raw_ifd()?, DngTag::ForwardMatrix2);
        IFD::copy_tag(&mut ifd, self.get_raw_ifd()?, DngTag::ForwardMatrix3);
        IFD::copy_tag(&mut ifd, self.get_raw_ifd()?, DngTag::DefaultUserCrop);
        IFD::copy_tag(&mut ifd, self.get_raw_ifd()?, DngTag::DefaultCropSize);
        Some(Rc::new(ifd))
      }
      WellKnownIFD::VirtualDngRootTags => {
        let mut ifd = IFD::default();
        IFD::copy_tag(&mut ifd, self.tiff.root_ifd(), DngTag::ProfileEmbedPolicy);
        IFD::copy_tag(&mut ifd, self.tiff.root_ifd(), DngTag::ProfileHueSatMapData1);
        IFD::copy_tag(&mut ifd, self.tiff.root_ifd(), DngTag::ProfileHueSatMapData2);
        IFD::copy_tag(&mut ifd, self.tiff.root_ifd(), DngTag::ProfileHueSatMapData3);
        IFD::copy_tag(&mut ifd, self.tiff.root_ifd(), DngTag::ProfileHueSatMapDims);
        IFD::copy_tag(&mut ifd, self.tiff.root_ifd(), DngTag::ProfileHueSatMapData1);
        IFD::copy_tag(&mut ifd, self.tiff.root_ifd(), DngTag::ProfileHueSatMapData2);
        IFD::copy_tag(&mut ifd, self.tiff.root_ifd(), DngTag::ProfileHueSatMapData3);
        IFD::copy_tag(&mut ifd, self.tiff.root_ifd(), DngTag::ProfileHueSatMapEncoding);
        IFD::copy_tag(&mut ifd, self.tiff.root_ifd(), DngTag::ProfileLookTableData);
        IFD::copy_tag(&mut ifd, self.tiff.root_ifd(), DngTag::ProfileLookTableDims);
        IFD::copy_tag(&mut ifd, self.tiff.root_ifd(), DngTag::ProfileLookTableEncoding);
        IFD::copy_tag(&mut ifd, self.tiff.root_ifd(), DngTag::ProfileName);
        IFD::copy_tag(&mut ifd, self.tiff.root_ifd(), DngTag::ProfileCopyright);
        IFD::copy_tag(&mut ifd, self.tiff.root_ifd(), DngTag::ProfileToneCurve);
        IFD::copy_tag(&mut ifd, self.tiff.root_ifd(), DngTag::DNGPrivateData);
        IFD::copy_tag(&mut ifd, self.tiff.root_ifd(), DngTag::MakerNoteSafety);
        IFD::copy_tag(&mut ifd, self.tiff.root_ifd(), DngTag::AnalogBalance);
        IFD::copy_tag(&mut ifd, self.tiff.root_ifd(), DngTag::BaselineExposure);
        IFD::copy_tag(&mut ifd, self.tiff.root_ifd(), DngTag::BaselineNoise);
        IFD::copy_tag(&mut ifd, self.tiff.root_ifd(), DngTag::BaselineSharpness);
        IFD::copy_tag(&mut ifd, self.tiff.root_ifd(), DngTag::LinearResponseLimit);
        IFD::copy_tag(&mut ifd, self.tiff.root_ifd(), DngTag::CameraSerialNumber);
        IFD::copy_tag(&mut ifd, self.tiff.root_ifd(), DngTag::AsShotICCProfile);
        IFD::copy_tag(&mut ifd, self.tiff.root_ifd(), DngTag::AsShotPreProfileMatrix);
        IFD::copy_tag(&mut ifd, self.tiff.root_ifd(), DngTag::CurrentICCProfile);
        IFD::copy_tag(&mut ifd, self.tiff.root_ifd(), DngTag::CurrentPreProfileMatrix);
        IFD::copy_tag(&mut ifd, self.tiff.root_ifd(), DngTag::AsShotProfileName);
        IFD::copy_tag(&mut ifd, self.tiff.root_ifd(), DngTag::DefaultBlackRender);
        IFD::copy_tag(&mut ifd, self.tiff.root_ifd(), DngTag::BaselineExposureOffset);
        IFD::copy_tag(&mut ifd, self.tiff.root_ifd(), DngTag::DepthFormat);
        IFD::copy_tag(&mut ifd, self.tiff.root_ifd(), DngTag::DepthNear);
        IFD::copy_tag(&mut ifd, self.tiff.root_ifd(), DngTag::DepthFar);
        IFD::copy_tag(&mut ifd, self.tiff.root_ifd(), DngTag::DepthUnits);
        IFD::copy_tag(&mut ifd, self.tiff.root_ifd(), DngTag::DepthMeasureType);
        IFD::copy_tag(&mut ifd, self.tiff.root_ifd(), DngTag::RGBTables);
        Some(Rc::new(ifd))
      }
      _ => return Ok(None),
    })
  }

  fn format_hint(&self) -> FormatHint {
    FormatHint::DNG
  }
}

impl<'a> DngDecoder<'a> {
  /// RAWTONIC: Lightroom's panoramas mark their empty edges in a DNG 1.6
  /// transparency mask (NewSubFileType 4); the image data there is padding
  /// (edge pixels smeared outwards). Transparent pixels are set to black,
  /// like the empty edges of Rawtonic's own merges, partly transparent ones
  /// scaled towards it. Lightroom codes the mask lossily: inside the image
  /// it wavers just below opaque, so only values below 0.9 count (ramp to
  /// black at 0.1).
  fn apply_transparency_mask(&self, file: &RawSource, data: &mut RawImageData, width: usize, height: usize, black: Option<&BlackLevel>) {
    let Some(mask_ifd) = self.tiff.find_ifds_with_tag(TiffCommonTag::NewSubFileType).into_iter().find(|ifd| {
      ifd.get_entry(TiffCommonTag::NewSubFileType).map(|e| e.force_u32(0)) == Some(4)
        && ifd.get_entry(TiffCommonTag::ImageWidth).map(|e| e.force_usize(0)) == Some(width)
        && ifd.get_entry(TiffCommonTag::ImageLength).map(|e| e.force_usize(0)) == Some(height)
    }) else {
      return;
    };
    let bits = mask_ifd
      .get_entry(TiffCommonTag::BitsPerSample)
      .map(|e| e.force_u32(0))
      .unwrap_or(8)
      .clamp(1, 16);
    let max = ((1u32 << bits) - 1) as f32;
    let mask = match plain_image_from_ifd(mask_ifd, file) {
      Ok(RawImageData::Integer(mask)) if mask.len() == width * height => mask,
      _ => {
        log::warn!("DNG: transparency mask could not be read; ignored");
        return;
      }
    };
    let black: Vec<f32> = black.map(|b| b.as_vec()).unwrap_or_default();
    let black_of = |c: usize| black.get(c).or(black.first()).copied().unwrap_or(0.0);
    let alpha = |m: u16| ((m as f32 / max - 0.1) / 0.8).clamp(0.0, 1.0);
    match data {
      RawImageData::Integer(samples) if samples.len() == width * height * 3 => {
        samples.par_chunks_exact_mut(3).zip(mask.par_iter()).for_each(|(px, &m)| {
          let a = alpha(m);
          if a < 1.0 {
            for (c, v) in px.iter_mut().enumerate() {
              let b = black_of(c);
              *v = (b + (*v as f32 - b) * a).round().clamp(0.0, u16::MAX as f32) as u16;
            }
          }
        });
      }
      RawImageData::Float(samples) if samples.len() == width * height * 3 => {
        samples.par_chunks_exact_mut(3).zip(mask.par_iter()).for_each(|(px, &m)| {
          let a = alpha(m);
          if a < 1.0 {
            for (c, v) in px.iter_mut().enumerate() {
              let b = black_of(c);
              *v = b + (*v - b) * a;
            }
          }
        });
      }
      _ => {}
    }
  }

  fn get_raw_ifd(&self) -> Result<&IFD> {
    let ifds = self
      .tiff
      .find_ifds_with_tag(TiffCommonTag::Compression)
      .into_iter()
      .filter(|ifd| {
        let compression = (**ifd)
          .get_entry(TiffCommonTag::Compression)
          .expect("This IFD must contains this tag")
          .force_u32(0);
        // RAWTONIC: transparency masks (NewSubFileType 4) are not image data.
        let subsampled = match (**ifd).get_entry(TiffCommonTag::NewSubFileType) {
          Some(e) => e.force_u32(0) & (1 | 4) != 0,
          None => false,
        };
        !subsampled && (compression == 7 || compression == 8 || compression == 1 || compression == 0x884c || compression == 52546)
      })
      .collect::<Vec<&IFD>>();
    // RAWTONIC: DNG 1.7 "enhanced image data" (NewSubFileType 16, e.g.
    // Lightroom's Denoise result stored next to the original CFA data) is
    // what Camera Raw renders; prefer it.
    let enhanced = ifds
      .iter()
      .find(|ifd| (**ifd).get_entry(TiffCommonTag::NewSubFileType).map(|e| e.force_u32(0)) == Some(16));
    if let Some(first) = enhanced.or(ifds.first()) {
      Ok(first)
    } else {
      Err(RawlerError::DecoderFailed(format!("TODO: Unsupported DNG compression")))
    }
  }

  fn make_camera(&self, raw: &IFD, width: usize, height: usize) -> Result<Camera> {
    let mode = String::from("dng");

    let make = self
      .tiff
      .root_ifd()
      .get_entry(TiffCommonTag::Make)
      .and_then(|x| x.as_string())
      .cloned()
      .unwrap_or_default();
    let model = self
      .tiff
      .root_ifd()
      .get_entry(TiffCommonTag::Model)
      .and_then(|x| x.as_string())
      .cloned()
      .unwrap_or_default();

    let active_area = self.get_active_area(raw, width, height);
    let crop_area = if let Some(crops) = self.get_crop(raw) {
      if let Some(active_area) = &active_area {
        let mut full = crops;
        full.p.x += active_area[0]; // left
        full.p.y += active_area[1]; // Top
        Some(full.as_ltrb_offsets(width, height))
      } else {
        Some(crops.as_ltrb_offsets(width, height))
      }
    } else {
      None
    };

    let linear = fetch_tiff_tag!(raw, TiffCommonTag::PhotometricInt).force_usize(0) == 34892;
    let cfa = if linear { CFA::default() } else { self.get_cfa(raw)? };
    let color_matrix = self.get_color_matrix()?;
    let real_bps = if raw.has_entry(TiffCommonTag::Linearization) {
      // If DNG contains linearization table, output is always 16 bits
      16
    } else {
      raw.get_entry(TiffCommonTag::BitsPerSample).map(|v| v.force_usize(0)).unwrap_or(16)
    };

    Ok(Camera {
      clean_make: make.clone(),
      clean_model: model.clone(),
      make,
      model,
      mode,
      whitelevel: None,
      blacklevel: None,
      blackareah: None,
      blackareav: None,
      xyz_to_cam: Default::default(),
      color_matrix,
      cfa,
      active_area,
      crop_area,
      real_bps,
      // RAWTONIC: four-colour DNGs (RGB + cyan/emerald, CMYG) name their
      // planes in CFAPlaneColor; the default three planes made the
      // demosaic panic ("needs 4 color planes, but 3 given").
      plane_color: self.get_plane_color(raw).unwrap_or_default(),
      ..Default::default()
    })
  }

  fn get_plane_color(&self, raw: &IFD) -> Option<PlaneColor> {
    let planes = raw.get_entry(DngTag::CFAPlaneColor)?;
    if planes.count() != 4 {
      return None;
    }
    let name: String = (0..4)
      .map(|i| match planes.force_u32(i) {
        0 => Some('R'),
        1 => Some('G'),
        2 => Some('B'),
        3 => Some('C'),
        4 => Some('M'),
        5 => Some('Y'),
        _ => None,
      })
      .collect::<Option<_>>()?;
    Some(PlaneColor::new(&name))
  }

  fn get_wb(&self, cam: &Camera) -> Result<[f32; 4]> {
    if let Some(levels) = self.tiff.get_entry(DngTag::AsShotNeutral) {
      Ok([1.0 / levels.force_f32(0), 1.0 / levels.force_f32(1), 1.0 / levels.force_f32(2), f32::NAN])
    } else if let Some(levels) = self.tiff.get_entry(DngTag::AsShotWhiteXY) {
      // TODO: improve once AnalogBalance and CC is properly implemented
      if let Some(flat_colormatrix) = cam.color_matrix.get(&Illuminant::D65)
        && let Some(colormatrix) = transform_1d::<3, 3>(flat_colormatrix)
      {
        let wb_coeff = xy_whitepoint_to_wb_coeff(levels.force_f32(0), levels.force_f32(1), &colormatrix);
        Ok([wb_coeff[0], wb_coeff[1], wb_coeff[2], f32::NAN])
      } else {
        Ok([f32::NAN, f32::NAN, f32::NAN, f32::NAN])
      }
    } else {
      Ok([f32::NAN, f32::NAN, f32::NAN, f32::NAN])
    }
  }

  fn get_blacklevels(&self, raw: &IFD) -> Result<Option<BlackLevel>> {
    let cpp = raw.get_entry(TiffCommonTag::SamplesPerPixel).map(|entry| entry.force_usize(0)).unwrap_or(1);
    if let Some(entry) = raw.get_entry(TiffCommonTag::BlackLevels) {
      let levels = match &entry.value {
        Value::Short(black) => black.iter().copied().map(Rational::from).collect(),
        Value::Long(black) => black.iter().copied().map(Rational::from).collect(),
        Value::Rational(black) => black.clone(),
        _ => return Err(format!("Unsupported BlackLevel type: {}", entry.value_type_name()).into()),
      };
      let mut repeat = (1, 1);
      if let Some(Entry {
        value: Value::Short(value), ..
      }) = raw.get_entry(DngTag::BlackLevelRepeatDim)
      {
        if value.len() == 2 {
          repeat = (value[0] as usize, value[1] as usize);
        } else {
          // Pentax K-3 Mark III Monochrome is known to has invalid tag
          log::warn!("File has BlackLevelRepeatDim tag but with invalid length: {}", value.len());
        }
      }
      // Rawtonic patch (RWH1): levels that don't fit the repeat dimensions are an error.
      Ok(Some(BlackLevel::try_new(&levels, repeat.1, repeat.0, cpp)?))
    } else {
      Ok(None)
    }
  }

  fn get_whitelevels(&self, raw: &IFD) -> Result<Option<WhiteLevel>> {
    let cpp = fetch_tiff_tag!(raw, TiffCommonTag::SamplesPerPixel).force_usize(0);
    // Rawtonic patch (RWH1; dnglab ab0672e5): a raw image has 1 to 4 samples
    // per pixel; a damaged count allocated one level per claimed sample.
    if !(1..=4).contains(&cpp) {
      return Err(RawlerError::DecoderFailed(format!("DNG: {} samples per pixel", cpp)));
    }
    if let Some(levels) = raw.get_entry(TiffCommonTag::WhiteLevel) {
      let mut whitelevels = WhiteLevel((0..levels.count()).map(|i| levels.force_u32(i as usize)).collect());
      // Fixes a bug where only a single whitelevel value is given.
      if whitelevels.0.len() == 1 && cpp > 1 {
        whitelevels.0 = vec![whitelevels.0[0]; cpp];
      }
      return Ok(Some(whitelevels));
    }
    Ok(None)
  }

  fn get_cfa(&self, raw: &IFD) -> Result<CFA> {
    let pattern = fetch_tiff_tag!(raw, TiffCommonTag::CFAPattern);
    // Rawtonic patch (RWH1): an invalid or empty pattern is an error.
    let cfa = CFA::new_from_tag(pattern)?;
    if cfa.width == 0 || cfa.height == 0 {
      return Err(RawlerError::DecoderFailed("DNG: empty CFA pattern".to_string()));
    }
    // Rawtonic patch (CFADNG1; dnglab 0f73e66e): CFAPattern starts at
    // ActiveArea, and our CFA indexes the full mosaic. Shift backwards so
    // the decoded CFA at (top, left) matches the tag at (0, 0).
    if let Some([top, left, _, _]) = self.get_active_area_borders(raw) {
      let back = |offset, period| (period - offset % period) % period;
      Ok(cfa.shift(back(left, cfa.width), back(top, cfa.height)))
    } else {
      Ok(cfa)
    }
  }

  fn get_active_area_borders(&self, raw: &IFD) -> Option<[usize; 4]> {
    if let Some(crops) = raw.get_entry(DngTag::ActiveArea) {
      let rect = [crops.force_usize(0), crops.force_usize(1), crops.force_usize(2), crops.force_usize(3)];
      Some(rect)
    } else {
      // Ignore missing crops, at least some pentax DNGs don't have it
      None
    }
  }

  fn get_active_area(&self, raw: &IFD, width: usize, height: usize) -> Option<[usize; 4]> {
    if let Some(rect) = self.get_active_area_borders(raw) {
      Some(Rect::new_with_dng(&rect).as_ltrb_offsets(width, height))
    } else {
      None
    }
  }

  fn get_crop(&self, raw: &IFD) -> Option<Rect> {
    // RAWTONIC: an enhanced image (NewSubFileType 16) covers the main
    // image's active area and carries no crop of its own; the main image's
    // default crop (relative to its active area) applies.
    let enhanced = raw.get_entry(TiffCommonTag::NewSubFileType).map(|e| e.force_u32(0)) == Some(16);
    if enhanced && !raw.has_entry(DngTag::DefaultCropOrigin) {
      let main = self
        .tiff
        .find_ifds_with_tag(TiffCommonTag::NewSubFileType)
        .into_iter()
        .find(|ifd| ifd.get_entry(TiffCommonTag::NewSubFileType).map(|e| e.force_u32(0)) == Some(0) && ifd.has_entry(DngTag::DefaultCropOrigin));
      if let Some(main) = main {
        return self.get_crop(main);
      }
    }
    if let Some(crops) = raw.get_entry(DngTag::DefaultCropOrigin) {
      let p = Point::new(crops.force_usize(0), crops.force_usize(1));
      if let Some(size) = raw.get_entry(DngTag::DefaultCropSize) {
        let d = Dim2::new(size.force_usize(0), size.force_usize(1));
        return Some(Rect::new(p, d));
      }
    }
    None
  }

  /// Rawtonic: MaskedAreas are (top, left, bottom, right) per area.
  fn get_masked_areas(&self, raw: &IFD) -> Vec<Rect> {
    let mut areas = Vec::new();

    if let Some(masked_area) = raw.get_entry(TiffCommonTag::MaskedAreas) {
      for x in (0..masked_area.count() as usize).step_by(4) {
        areas.push(Rect::new_with_points(
          Point::new(masked_area.force_usize(x + 1), masked_area.force_usize(x)),
          Point::new(masked_area.force_usize(x + 3), masked_area.force_usize(x + 2)),
        ));
      }
    }

    areas
  }

  fn get_color_matrix(&self) -> Result<HashMap<Illuminant, FlatColorMatrix>> {
    let mut result = HashMap::new();

    let mut read_matrix = |cal: DngTag, mat: DngTag| -> Result<()> {
      if let Some(c) = self.tiff.get_entry(mat) {
        let illuminant_val = self.tiff.get_entry(cal).map(|e| e.force_u16(0)).unwrap_or(21);
        let illuminant: Illuminant = illuminant_val.try_into().unwrap_or(Illuminant::D65);

        let mut matrix = FlatColorMatrix::new();
        for i in 0..c.count() as usize {
          matrix.push(c.force_f32(i));
        }

        if !matrix.is_empty() && matrix.len() <= 12 {
          result.insert(illuminant, matrix);
        } else {
          log::warn!("Invalid ColorMatrix dimensions for illuminant {:?}: length {}", illuminant, matrix.len());
        }
      }
      Ok(())
    };

    let _ = read_matrix(DngTag::CalibrationIlluminant1, DngTag::ColorMatrix1);
    let _ = read_matrix(DngTag::CalibrationIlluminant2, DngTag::ColorMatrix2);
    // TODO: add 3

    Ok(result)
  }
}
