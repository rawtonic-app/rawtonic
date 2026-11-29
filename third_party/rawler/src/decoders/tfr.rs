use image::{DynamicImage, ImageBuffer, Rgb};
use log::debug;
use serde::{Deserialize, Serialize};

use crate::analyze::FormatDump;
use crate::decompressors::ljpeg::*;
use crate::exif::Exif;
use crate::formats::tiff::reader::TiffReader;
use crate::formats::tiff::{Entry, GenericTiffReader, Rational, Value};
use crate::imgop::{Dim2, Rect};
use crate::lens::{LensDescription, LensResolver};
use crate::packed::decode_16le;
use crate::pixarray::PixU16;
use crate::rawsource::RawSource;
use crate::tags::{DngTag, ExifTag, TiffCommonTag};
use crate::{RawImage, RawLoader, alloc_image_ok};
use crate::{RawlerError, Result};

use super::{BlackLevel, CFAConfig, Camera, Decoder, FormatHint, RawDecodeParams, RawMetadata, RawPhotometricInterpretation, WhiteLevel};

/// 3FR format encapsulation for analyzer
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TfrFormat {
  tiff: GenericTiffReader,
}

#[derive(Debug, Clone)]
pub struct TfrDecoder<'a> {
  camera: Camera,
  #[allow(unused)]
  rawloader: &'a RawLoader,
  tiff: GenericTiffReader,
}

impl<'a> TfrDecoder<'a> {
  pub fn new(_file: &RawSource, tiff: GenericTiffReader, rawloader: &'a RawLoader) -> Result<TfrDecoder<'a>> {
    debug!("3FR decoder choosen");
    let camera = rawloader.check_supported(tiff.root_ifd())?;
    //let makernotes = new_makernote(file, 8).map_err(|ioerr| RawlerError::with_io_error("load 3FR makernotes", file.path(), ioerr))?;
    Ok(TfrDecoder {
      camera,
      tiff,
      rawloader,
      // makernotes,
    })
  }
}

impl<'a> Decoder for TfrDecoder<'a> {
  fn raw_image(&self, file: &RawSource, _params: &RawDecodeParams, dummy: bool) -> Result<RawImage> {
    let raw = self
      .tiff
      .find_first_ifd_with_tag(TiffCommonTag::WhiteLevel)
      .ok_or_else(|| RawlerError::DecoderFailed(format!("Failed to find a IFD with WhilteLevel tag")))?;

    let whitelevel = raw
      .get_entry(TiffCommonTag::WhiteLevel)
      .map(|tag| WhiteLevel::new(vec![tag.force_u16(0) as u32]));

    let blacklevel = raw
      .get_entry(TiffCommonTag::BlackLevels)
      .map(|tag| BlackLevel::new(&[tag.force_u16(0)], 1, 1, 1));

    let width = fetch_tiff_tag!(raw, TiffCommonTag::ImageWidth).force_usize(0);
    let height = fetch_tiff_tag!(raw, TiffCommonTag::ImageLength).force_usize(0);
    let offset = fetch_tiff_tag!(raw, TiffCommonTag::StripOffsets).force_usize(0);

    let src = file.subview_until_eof(offset as u64)?;

    // RAWTONIC: the raw IFD's Compression tag decides (1 = 16-bit LE
    // samples, 7 = Hasselblad lossless JPEG); the camera hint only applies
    // when the tag is missing. The X2D 100C writes compressed data although
    // the X-series hint says "uncompressed".
    let uncompressed = match raw.get_entry(TiffCommonTag::Compression).map(|tag| tag.force_usize(0)) {
      Some(1) => true,
      Some(7) => false,
      Some(other) => return Err(RawlerError::DecoderFailed(format!("3FR: unsupported compression {}", other))),
      None => self.camera.find_hint("uncompressed"),
    };
    let mut image = if uncompressed {
      if src.len() < width * height * 2 {
        return Err(RawlerError::DecoderFailed(format!(
          "3FR: uncompressed raw data is truncated ({} bytes for {}x{} samples)",
          src.len(),
          width,
          height
        )));
      }
      decode_16le(src, width, height, dummy)?
    } else {
      self.decode_compressed(src, width, height, dummy)?
    };

    // RAWTONIC: on H4D backs (hint `signed15`) the WhiteLevel tag reads
    // 32767 although the samples use more than 15 bits; see `h4d_levels`.
    let mut camera = self.camera.clone();
    let mut blacklevel = blacklevel;
    let mut whitelevel = whitelevel;
    if self.camera.find_hint("signed15") && whitelevel.as_ref().is_some_and(|white| white.0.first() == Some(&32767)) {
      let file_black = raw.get_entry(TiffCommonTag::BlackLevels).map_or(0, |tag| tag.force_u16(0) as u32);
      let levels = h4d_levels(file_black);
      if !dummy {
        levels.convert(image.pixels_mut());
      }
      blacklevel = Some(BlackLevel::new(&[levels.black as u16], 1, 1, 1));
      whitelevel = Some(WhiteLevel::new(vec![levels.white]));
      camera.blacklevel = None;
      camera.whitelevel = None;
    }
    // RAWTONIC: H-series backs that all report "Hasselblad H3D" (hint
    // `file_matrix`) use the colour matrix the file carries (IFD0
    // ColorMatrix1, the back's sensor matrix), as Adobe DNG Converter does.
    if self.camera.find_hint("file_matrix")
      && let Some(matrix) = self.tiff.root_ifd().get_entry(DngTag::ColorMatrix1)
      && matrix.count() == 9
    {
      let values: Vec<f32> = (0..9).map(|i| matrix.force_f32(i)).collect();
      if values.iter().all(|v| v.is_finite()) && values.iter().any(|v| *v != 0.0) {
        camera.color_matrix = std::collections::HashMap::from([(crate::imgop::xyz::Illuminant::D65, values)]);
      }
    }

    let crop = Rect::from_tiff(raw).or_else(|| self.camera.crop_area.map(|area| Rect::new_with_borders(Dim2::new(width, height), &area)));

    //crate::devtools::dump_image_u16(&image.data, width, height, "/tmp/tfrdump.pnm");

    let cpp = 1;
    let photometric = RawPhotometricInterpretation::Cfa(CFAConfig::new_from_camera(&camera));
    let mut img = RawImage::new(camera, image, cpp, self.get_wb()?, photometric, blacklevel, whitelevel, dummy)?;

    img.crop_area = crop;

    Ok(img)
  }

  fn full_image(&self, file: &RawSource, params: &RawDecodeParams) -> Result<Option<DynamicImage>> {
    if params.image_index != 0 {
      return Ok(None);
    }
    let root_ifd = &self.tiff.root_ifd();
    let buf = root_ifd
      .singlestrip_data_rawsource(file)
      .map_err(|e| RawlerError::DecoderFailed(format!("Failed to get strip data: {}", e)))?;
    let compression = root_ifd.get_entry(TiffCommonTag::Compression).ok_or("Missing tag")?.force_usize(0);
    let width = fetch_tiff_tag!(root_ifd, TiffCommonTag::ImageWidth).force_usize(0);
    let height = fetch_tiff_tag!(root_ifd, TiffCommonTag::ImageLength).force_usize(0);
    if compression == 1 {
      Ok(Some(DynamicImage::ImageRgb8(
        // Rawtonic patch (RWH1): an error for a strip that doesn't fit the size.
        ImageBuffer::<Rgb<u8>, Vec<u8>>::from_raw(width as u32, height as u32, buf.to_vec()).ok_or("3FR: preview strip doesn't fit its size")?,
      )))
    } else {
      let img = image::load_from_memory_with_format(buf, image::ImageFormat::Jpeg)
        .map_err(|err| RawlerError::DecoderFailed(format!("Failed to read JPEG: {:?}", err)))?;
      Ok(Some(img))
    }
  }

  fn format_dump(&self) -> FormatDump {
    FormatDump::Tfr(TfrFormat { tiff: self.tiff.clone() })
  }

  fn format_hint(&self) -> FormatHint {
    FormatHint::TFR
  }

  fn raw_metadata(&self, _file: &RawSource, _params: &RawDecodeParams) -> Result<RawMetadata> {
    let exif = Exif::new(self.tiff.root_ifd())?;
    let mut mdata = RawMetadata::new_with_lens(&self.camera, exif, self.get_lens_description()?.cloned());
    // Read Unique ID
    if let Some(Entry {
      value: Value::Byte(unique_id), ..
    }) = self.tiff.root_ifd().get_entry(DngTag::RawDataUniqueID)
    {
      if let Ok(id) = unique_id.as_slice().try_into() {
        mdata.unique_image_id = Some(u128::from_le_bytes(id));
      }
    }
    Ok(mdata)
  }

  fn xpacket(&self, _file: &RawSource, _params: &RawDecodeParams) -> Result<Option<Vec<u8>>> {
    match self.tiff.root_ifd().get_entry(TiffCommonTag::Xmp) {
      Some(Entry { value: Value::Byte(buf), .. }) => Ok(Some(buf.clone())),
      _ => Ok(None),
    }
  }
}

/// Levels of an H4D back whose WhiteLevel tag reads 32767.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct H4dLevels {
  /// Added to every sample read as a signed 16-bit value; 0 = samples stay unsigned.
  offset: i32,
  black: u32,
  white: u32,
}

/// Rawtonic patch (HSPK1). A back that writes black-subtracted data
/// (BlackLevel 0: the 60 MP back reporting "Hasselblad H3D") stores noise
/// below zero as 65535, 65534, ...: its samples are signed. Adobe DNG
/// Converter writes 2 * (sample + 514 - black) with BlackLevel 1028 and
/// WhiteLevel 65535, i.e. black at the file's plus 514 and white 32253 above
/// it; the same offset keeps the deep shadows from turning white.
///
/// A back that keeps its black offset (the H4D-50, BlackLevel 256) stores
/// plain unsigned samples: its shadows go below the black level instead of
/// wrapping, and its highlights continue above 32767 up to the clip at 65535
/// (about one stop above the tagged white; Camera Raw keeps that range).
/// Read as signed, those highlights wrapped below zero and a bright sky
/// next to its clip turned into single black samples that demosaiced to
/// magenta, blue and red speckle. Unsigned samples keep the same scale
/// (white 32253 above black, which matched Camera Raw's midtones) and the
/// range above it stays as highlight headroom.
fn h4d_levels(file_black: u32) -> H4dLevels {
  const SIGNED_OFFSET: i32 = 514;
  const ADOBE_RANGE: u32 = 32253;
  if file_black == 0 {
    let black = SIGNED_OFFSET as u32;
    H4dLevels {
      offset: SIGNED_OFFSET,
      black,
      white: black + ADOBE_RANGE,
    }
  } else {
    H4dLevels {
      offset: 0,
      black: file_black,
      white: file_black + ADOBE_RANGE,
    }
  }
}

impl H4dLevels {
  /// The stored samples in these levels' units, in place (what the decoder runs).
  fn convert(&self, samples: &mut [u16]) {
    if self.offset == 0 {
      return;
    }
    for value in samples {
      *value = (*value as i16 as i32 + self.offset).clamp(0, u16::MAX as i32) as u16;
    }
  }

  #[cfg(test)]
  fn sample(&self, stored: u16) -> u16 {
    let mut samples = [stored];
    self.convert(&mut samples);
    samples[0]
  }
}

impl<'a> TfrDecoder<'a> {
  /// Get lens description by analyzing TIFF tags and makernotes
  fn get_lens_description(&self) -> Result<Option<&'static LensDescription>> {
    if let Some(exif) = self.tiff.root_ifd().get_sub_ifd(TiffCommonTag::ExifIFDPointer) {
      let lens_make = exif.get_entry(ExifTag::LensMake).and_then(|entry| entry.as_string());
      let lens_model = exif.get_entry(ExifTag::LensModel).and_then(|entry| entry.as_string());
      let focal_len = match exif.get_entry(ExifTag::FocalLength) {
        Some(Entry { value: Value::Rational(x), .. }) => x.get(0).cloned(),
        Some(Entry { value: Value::Short(x), .. }) => x.get(0).copied().map(Rational::from),
        _ => None,
      };
      let resolver = LensResolver::new()
        .with_camera(&self.camera)
        .with_lens_make(lens_make)
        .with_lens_model(lens_model)
        .with_focal_len(focal_len)
        .with_mounts(&["x-mount".into()]);
      return Ok(resolver.resolve());
    }
    Ok(None)
  }

  fn get_wb(&self) -> Result<[f32; 4]> {
    let levels = fetch_tiff_tag!(self.tiff, TiffCommonTag::AsShotNeutral);
    assert_eq!(levels.count(), 3);
    Ok([1.0 / levels.force_f32(0), 1.0 / levels.force_f32(1), 1.0 / levels.force_f32(2), f32::NAN])
  }

  fn decode_compressed(&self, src: &[u8], width: usize, height: usize, dummy: bool) -> Result<PixU16> {
    let mut out = alloc_image_ok!(width, height, dummy);
    let decompressor = LjpegDecompressor::new_full(src, true, false)?;
    decompressor.decode(out.pixels_mut(), 0, width, width, height, dummy)?;
    Ok(out)
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn black_subtracted_h4d_data_is_signed() {
    // The 60 MP back (BlackLevel 0): noise below zero is stored wrapped.
    let levels = h4d_levels(0);
    assert_eq!(
      levels,
      H4dLevels {
        offset: 514,
        black: 514,
        white: 514 + 32253
      }
    );
    assert_eq!(levels.sample(65535) as u32, levels.black - 1, "-1 sits just below black");
    assert_eq!(levels.sample(65400) as u32, levels.black - 136);
    assert_eq!(levels.sample(60000), 0, "deeper than the offset clamps at 0");
    assert_eq!(levels.sample(0) as u32, levels.black);
    assert_eq!(levels.sample(32253) as u32, levels.white);
  }

  #[test]
  fn h4d_data_with_a_black_offset_stays_unsigned() {
    // The H4D-50 (BlackLevel 256): samples above 32767 are highlights, not
    // negative noise, and keep their value above white.
    let levels = h4d_levels(256);
    assert_eq!(
      levels,
      H4dLevels {
        offset: 0,
        black: 256,
        white: 256 + 32253
      }
    );
    for stored in [32768u16, 40000, 65534, 65535] {
      assert_eq!(levels.sample(stored), stored);
      assert!(levels.sample(stored) as u32 > levels.white);
    }
    assert_eq!(levels.sample(200), 200, "noise below black stays below black");
    // Midtones keep the level the signed reading gave them (black 770, white 33023).
    let signed_before = H4dLevels {
      offset: 514,
      black: 256 + 514,
      white: 256 + 514 + 32253,
    };
    for stored in [300u16, 12000, 32000] {
      let now = (levels.sample(stored) as f32 - levels.black as f32) / (levels.white - levels.black) as f32;
      let before = (signed_before.sample(stored) as f32 - signed_before.black as f32) / (signed_before.white - signed_before.black) as f32;
      assert_eq!(now, before);
    }
  }
}
