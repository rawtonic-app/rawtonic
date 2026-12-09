use image::DynamicImage;
use image::ImageBuffer;
use image::ImageFormat;
use image::Luma;
use image::Rgb;
use log::debug;
use log::warn;
use multiversion::multiversion;
use rayon::iter::IndexedParallelIterator;
use rayon::iter::ParallelIterator;
use rayon::prelude::*;
use rayon::slice::ParallelSliceMut;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::hash::Hash;
use std::panic;
use std::panic::AssertUnwindSafe;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::time::SystemTime;
use zerocopy::IntoBytes;

use crate::Result;
use crate::alloc_image_f32_plain;
use crate::alloc_image_ok;
use crate::alloc_image_plain;
use crate::analyze::FormatDump;
use crate::bits::LEu32;
use crate::bits::LookupTable;
use crate::bits::scale_u16;
use crate::decompressors::Decompressor;
use crate::decompressors::LineIteratorMut;
use crate::decompressors::deflate::DeflateDecompressor;
use crate::decompressors::jpeg::JpegDecompressor;
use crate::decompressors::jpeg::LJpegDecompressor;
use crate::decompressors::jpegxl::JpegXLDecompressor;
use crate::decompressors::packed::PackedDecompressor;
use crate::exif::Exif;
use crate::formats::ciff;
use crate::formats::jfif;
use crate::formats::tiff::CompressionMethod;
use crate::formats::tiff::ExtractFromIFD;
use crate::formats::tiff::GenericTiffReader;
use crate::formats::tiff::IFD;
use crate::formats::tiff::PhotometricInterpretation;
use crate::formats::tiff::SampleFormat;
use crate::formats::tiff::Value;
use crate::formats::tiff::ifd::DataMode;
use crate::formats::tiff::reader::TiffReader;
use crate::imgop::Dim2;
use crate::imgop::Point;
use crate::imgop::Rect;
use crate::lens::LensDescription;
use crate::pixarray::Pix2D;
use crate::pixarray::PixF32;
use crate::pixarray::PixU16;
use crate::pixarray::SubPixel;
use crate::pixarray::deinterleave2x2;
use crate::rawsource::RawSource;
use crate::tags::DngTag;

macro_rules! fetch_ciff_tag {
  ($tiff:expr, $tag:expr) => {
    $tiff.find_entry($tag).ok_or(format!("Couldn't find tag {}", stringify!($tag)).to_string())?
  };
}

macro_rules! fetch_tiff_tag {
  ($ifd:expr, $tag:expr) => {
    $ifd
      .get_entry($tag)
      .map(|entry| &entry.value)
      .ok_or(format!("Couldn't find tag {}", stringify!($tag)))?
  };
}

#[allow(unused_macros)]
macro_rules! fetch_tiff_tag_variant {
  ($ifd:expr, $tag:expr, $variant:path) => {
    if let $variant(tmp) = $ifd
      .get_entry($tag)
      .map(|entry| &entry.value)
      .ok_or(format!("Couldn't find tag {}", stringify!($tag)))?
    {
      tmp
    } else {
      return Err(format!("fetch_tiff_tag_variant!(): tag {} has unepxected datatype", stringify!($tag)).into());
    }
  };
}

/*
macro_rules! fetch_ifd {
  ($tiff:expr, $tag:expr) => {
    $tiff
      .find_first_ifd($tag)
      .ok_or(format!("Couldn't find ifd with tag {}", stringify!($tag)).to_string())?
  };
}
 */

pub mod ari;
pub mod arw;
mod camera;
pub mod cr2;
pub mod cr3;
pub mod crw;
pub mod dcr;
pub mod dcs;
pub mod dng;
pub mod erf;
pub mod iiq;
pub mod kdc;
pub mod mef;
pub mod mos;
pub mod mrw;
pub mod nef;
pub mod nkd;
pub mod nrw;
pub mod orf;
pub mod pef;
pub mod qtk;
pub mod raf;
pub mod rw2;
pub mod srw;
pub mod tfr;
mod unwrapped;
pub mod x3f;

pub use camera::Camera;

use crate::RawlerError;
use crate::alloc_image;
use crate::formats::bmff::Bmff;
use crate::tags::ExifTag;
use crate::tags::TiffCommonTag;

pub use super::rawimage::*;

pub static CAMERAS_TOML: &str = include_str!(concat!(env!("OUT_DIR"), "/cameras.toml"));
pub static SAMPLE: &str = "\nPlease submit samples at https://raw.pixls.us/";
pub static BUG: &str = "\nPlease file a bug with a sample file at https://github.com/dnglab/dnglab/issues";

const SUPPORTED_FILES_EXT: [&str; 29] = [
  "ARI", "ARW", "CR2", "CR3", "CRM", "CRW", "DCR", "DCS", "DNG", "ERF", "IIQ", "KDC", "MEF", "MOS", "MRW", "NEF", "NRW", "ORF", "ORI", "PEF", "RAF", "RAW",
  "RW2", "RWL", "SRW", "3FR", "FFF", "X3F", "QTK",
];

/// Get list of supported file extensions. All names
/// are upper-case.
pub fn supported_extensions() -> &'static [&'static str] {
  &SUPPORTED_FILES_EXT[..]
}

pub trait Readable: std::io::Read + std::io::Seek {}

pub type ReadableBoxed = Box<dyn Readable>;

#[derive(Default, Clone, Debug, Hash, Eq, PartialEq)]
pub struct RawDecodeParams {
  pub image_index: usize,
}

#[derive(Default, Debug, Clone)]
struct DecoderCache<T>
where
  T: Default + Clone,
{
  cache: Arc<std::sync::RwLock<HashMap<RawDecodeParams, T>>>,
}

impl<T> DecoderCache<T>
where
  T: Default + Clone,
{
  fn new() -> Self {
    Self::default()
  }

  fn get(&self, params: &RawDecodeParams) -> Option<T> {
    self.cache.read().expect("DecoderCache is poisoned").get(params).cloned()
  }

  fn set(&self, params: &RawDecodeParams, value: T) {
    self.cache.write().expect("DecoderCache is poisoned").insert(params.clone(), value);
  }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum WellKnownIFD {
  Root,
  Raw,
  Preview,
  Exif,
  ExifGps,
  VirtualDngRootTags,
  VirtualDngRawTags,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum FormatHint {
  Unknown,
  CR2,
  CR3,
  CRW,
  NEF,
  ARW,
  RAF,
  RW2,
  ARI,
  DNG,
  DCR,
  DCS,
  ERF,
  IIQ,
  KDC,
  MEF,
  MOS,
  MRW,
  NRW,
  ORF,
  PEF,
  QTK,
  SRW,
  TFR,
  X3F,
}

impl Default for FormatHint {
  fn default() -> Self {
    Self::Unknown
  }
}

#[derive(Default, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct RawMetadata {
  pub exif: Exif,
  pub model: String,
  pub make: String,
  /// Rawtonic patch: the base model for regional aliases (see
  /// `Camera::canonical_model`); equal to `model` otherwise.
  pub canonical_model: String,
  pub lens: Option<LensDescription>,
  /// Rawtonic patch (LNS1): without `lens`, the lenses the maker note's
  /// lens ID fits when it cannot tell them apart (several lenses sharing a
  /// Canon LensType); empty otherwise.
  #[serde(default)]
  pub lens_candidates: Vec<LensDescription>,
  /// Rawtonic patch (LENSID1): the lens name for the catalog where the
  /// decoder does not put it into `exif` or `lens`: Canon CR3's own CMT2
  /// LensModel (a lookup key only), a Pentax DNG's maker-note lens.
  #[serde(default)]
  pub stated_lens_name: Option<String>,
  pub unique_image_id: Option<u128>,
  pub rating: Option<u32>,
}

/// Rawtonic patch: cameras built outside the TOML loader have no canonical
/// name; they are their own base model.
fn canonical_model(camera: &Camera) -> String {
  if camera.canonical_model.is_empty() {
    camera.clean_model.clone()
  } else {
    camera.canonical_model.clone()
  }
}

impl RawMetadata {
  pub(crate) fn new(camera: &Camera, exif: Exif) -> Self {
    Self {
      exif,
      model: camera.clean_model.clone(),
      make: camera.clean_make.clone(),
      canonical_model: canonical_model(camera),
      unique_image_id: None,
      lens: None,
      lens_candidates: Vec::new(),
      stated_lens_name: None,
      rating: None,
    }
  }

  pub(crate) fn new_with_lens(camera: &Camera, mut exif: Exif, lens: Option<LensDescription>) -> Self {
    if let Some(lens) = &lens {
      exif.extend_from_lens(lens);
    }
    Self {
      exif,
      model: camera.clean_model.clone(),
      make: camera.clean_make.clone(),
      canonical_model: canonical_model(camera),
      unique_image_id: None,
      lens,
      lens_candidates: Vec::new(),
      stated_lens_name: None,
      rating: None,
    }
  }

  // Rawtonic patch (DEPC1): jiff instead of chrono (unmaintained,
  // RUSTSEC-2026-0543), with chrono 0.4's results (pinned by
  // tests/rawtonic_last_modified.rs).
  pub fn last_modified(&self) -> Result<Option<SystemTime>> {
    let mtime = self
      .exif
      .modify_date
      .as_ref()
      .map(|mtime| jiff::civil::DateTime::strptime("%Y:%m:%d %H:%M:%S", mtime))
      .transpose()
      .map_err(|err| RawlerError::DecoderFailed(err.to_string()))?;
    if let Some(mtime) = mtime {
      // Probe for available timezone information
      let tz = if let Some(offset) = self.exif.timezone_offset.as_ref().and_then(|x| x.get(1)) {
        if offset.unsigned_abs() < 24 {
          Some(jiff::tz::Offset::from_seconds(*offset as i32 * 3600).expect("less than a day"))
        } else {
          log::warn!("TZ Offset overflow");
          None
        }
      } else if let Some(offset) = &self.exif.offset_time {
        match fixed_offset(offset) {
          Some(tz) => Some(tz),
          None => {
            log::warn!("Invalid fixed offset: {}", offset);
            None
          }
        }
      } else {
        None
      };
      // Any timezone? Then correct...
      if let Some(tz) = tz {
        let x = tz
          .to_timestamp(mtime)
          .map_err(|_| RawlerError::DecoderFailed(format!("Failed to convert datetime to local: {:?}", mtime)))?;
        return SystemTime::try_from(x)
          .map(Some)
          .map_err(|_| RawlerError::DecoderFailed(format!("Failed to convert datetime to local: {:?}", mtime)));
      } else {
        match local_earliest(mtime).and_then(|ts| SystemTime::try_from(ts).ok()) {
          Some(ts) => return Ok(Some(ts)),
          None => {
            log::warn!("Failed to convert ts to local time");
          }
        }
      }
    }

    Ok(None)
  }
}

/// Rawtonic patch (DEPC1): a UTC offset as chrono 0.4's `FixedOffset`
/// read it: `+`, `-` or `−`, two hour digits, any colons or spaces, two
/// minute digits (00–59), anything after; less than a day.
fn fixed_offset(text: &str) -> Option<jiff::tz::Offset> {
  let (negative, rest) = if let Some(rest) = text.strip_prefix('+') {
    (false, rest)
  } else if let Some(rest) = text.strip_prefix('-').or_else(|| text.strip_prefix('\u{2212}')) {
    (true, rest)
  } else {
    return None;
  };
  let two = |s: &str, first: std::ops::RangeInclusive<u8>| -> Option<i32> {
    match s.as_bytes() {
      [a, b, ..] if first.contains(a) && b.is_ascii_digit() => Some(i32::from((a - b'0') * 10 + (b - b'0'))),
      _ => None,
    }
  };
  let hours = two(rest, b'0'..=b'9')?;
  let minutes = two(rest[2..].trim_start_matches(|c: char| c == ':' || c.is_whitespace()), b'0'..=b'5')?;
  let seconds = hours * 3600 + minutes * 60;
  (seconds < 86_400).then(|| jiff::tz::Offset::from_seconds(if negative { -seconds } else { seconds }).expect("less than a day"))
}

/// Rawtonic patch (DEPC1): wall time `dt` (whole seconds) in the
/// computer's time zone as chrono 0.4's
/// `Local.from_local_datetime(..).earliest()` gave it (`local_earliest_in`).
fn local_earliest(dt: jiff::civil::DateTime) -> Option<jiff::Timestamp> {
  // Rawtonic patch: honor the same local zone as the editor.
  local_earliest_in(&rawtonic_runtime::local_time::zone(), dt, cfg!(windows))
}

/// Rawtonic patch (DEPC1): chrono 0.4's `earliest()` reading of `dt` in
/// `zone`. A time the clocks passed twice, its end included, takes the
/// offset after the change on Unix and the offset before it on Windows
/// (chrono's backends ordered the pair differently); the first second of a
/// skipped hour takes the offset before it; a later skipped second is none.
fn local_earliest_in(zone: &jiff::tz::TimeZone, dt: jiff::civil::DateTime, windows: bool) -> Option<jiff::Timestamp> {
  use jiff::tz::AmbiguousOffset;
  let nanosecond = jiff::SignedDuration::from_nanos(1);
  let offset = match zone.to_ambiguous_timestamp(dt).offset() {
    AmbiguousOffset::Fold { before, after } => {
      if windows {
        before
      } else {
        after
      }
    }
    AmbiguousOffset::Unambiguous { offset } => match dt.checked_sub(nanosecond).map(|p| zone.to_ambiguous_timestamp(p).offset()) {
      // The end of a fold still counts as the fold on Windows.
      Ok(AmbiguousOffset::Fold { before, after }) if windows && after == offset => before,
      _ => offset,
    },
    AmbiguousOffset::Gap { before, .. } => {
      let instant = before.to_timestamp(dt).ok()?;
      let just_before = instant.checked_sub(nanosecond).ok()?;
      (zone.to_offset(just_before) == before).then_some(before)?
    }
  };
  offset.to_timestamp(dt).ok()
}

#[cfg(test)]
mod rawtonic_local_tests {
  /// Rawtonic patch (DEPC1): both chrono backends' readings in Zurich.
  #[test]
  fn local_wall_times_read_as_chrono_did_on_each_platform() {
    let zone = jiff::tz::TimeZone::get("Europe/Zurich").unwrap();
    let read = |text: &str, windows| {
      let dt = jiff::civil::DateTime::strptime("%Y-%m-%d %H:%M:%S", text).unwrap();
      super::local_earliest_in(&zone, dt, windows).map(|t| t.as_second())
    };
    for (text, unix, windows) in [
      ("2026-03-29 02:00:00", Some(1_774_746_000), Some(1_774_746_000)),
      ("2026-03-29 02:30:00", None, None),
      ("2026-03-29 03:00:00", Some(1_774_746_000), Some(1_774_746_000)),
      ("2026-10-25 02:00:00", Some(1_792_890_000), Some(1_792_886_400)),
      ("2026-10-25 02:30:00", Some(1_792_891_800), Some(1_792_888_200)),
      ("2026-10-25 03:00:00", Some(1_792_893_600), Some(1_792_890_000)),
      ("2026-10-25 03:00:01", Some(1_792_893_601), Some(1_792_893_601)),
    ] {
      assert_eq!(read(text, false), unix, "Unix {text}");
      assert_eq!(read(text, true), windows, "Windows {text}");
    }
  }

  /// Rawtonic patch (RAWC1): regional names of one camera resolve to its
  /// entry in every mode, with its parameters and its canonical name.
  #[test]
  fn regional_aliases_resolve_to_the_base_camera_in_every_mode() {
    let loader = super::RawLoader::new();
    let cameras = loader.get_cameras();
    let base: Vec<_> = cameras.values().filter(|c| c.make == "Panasonic" && c.model == "DC-FZ80").collect();
    assert!(base.len() >= 2, "DC-FZ80 modes: {}", base.len());
    for alias in ["DC-FZ83"] {
      for cam in &base {
        let found = loader
          .check_supported_with_everything("Panasonic", alias, &cam.mode)
          .unwrap_or_else(|e| panic!("{alias} {}: {e}", cam.mode));
        assert_eq!(found.canonical_model, "DC-FZ80");
        assert_eq!(found.clean_model, alias);
        assert_eq!(found.active_area, cam.active_area, "{alias} {}", cam.mode);
        assert_eq!(found.color_matrix, cam.color_matrix);
        assert_eq!(found.whitelevel, cam.whitelevel);
      }
    }
  }
}

pub trait Decoder: Send {
  fn raw_image(&self, file: &RawSource, params: &RawDecodeParams, dummy: bool) -> Result<RawImage>;

  fn raw_image_count(&self) -> Result<usize> {
    Ok(1)
  }

  /// Gives the metadata for a Raw. This is not the original data but
  /// a generalized set of metadata attributes.
  fn raw_metadata(&self, file: &RawSource, params: &RawDecodeParams) -> Result<RawMetadata>;

  fn xpacket(&self, _file: &RawSource, _params: &RawDecodeParams) -> Result<Option<Vec<u8>>> {
    Ok(None)
  }

  fn thumbnail_image(&self, _file: &RawSource, _params: &RawDecodeParams) -> Result<Option<DynamicImage>> {
    warn!("Decoder has no thumbnail image support, fallback to preview image");
    Ok(None)
  }

  // TODO: clarify preview and full image
  fn preview_image(&self, _file: &RawSource, _params: &RawDecodeParams) -> Result<Option<DynamicImage>> {
    warn!("Decoder has no preview image support");
    Ok(None)
  }

  fn full_image(&self, _file: &RawSource, _params: &RawDecodeParams) -> Result<Option<DynamicImage>> {
    warn!("Decoder has no full image support");
    Ok(None)
  }

  fn format_dump(&self) -> FormatDump;

  fn ifd(&self, _wk_ifd: WellKnownIFD) -> Result<Option<Rc<IFD>>> {
    Ok(None)
  }

  fn format_hint(&self) -> FormatHint;
}

/// Possible orientations of an image
///
/// Values are taken from the IFD tag Orientation (0x0112) in most cases but they can be
/// obtained from other metadata in the file.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize, Hash)]
#[allow(missing_docs)]
pub enum Orientation {
  Normal,
  HorizontalFlip,
  Rotate180,
  VerticalFlip,
  Transpose,
  Rotate90,
  Transverse,
  Rotate270,
  Unknown,
}

impl Orientation {
  /// Convert a u16 from the IFD tag Orientation (0x0112) into its corresponding
  /// enum value
  pub fn from_u16(orientation: u16) -> Orientation {
    match orientation {
      1 => Orientation::Normal,
      2 => Orientation::HorizontalFlip,
      3 => Orientation::Rotate180,
      4 => Orientation::VerticalFlip,
      5 => Orientation::Transpose,
      6 => Orientation::Rotate90,
      7 => Orientation::Transverse,
      8 => Orientation::Rotate270,
      _ => Orientation::Unknown,
    }
  }

  /// Extract orienation from a TiffIFD. If the given TiffIFD has an invalid
  /// value or contains no orientation data `Orientation::Unknown` is returned
  fn from_tiff(tiff: &IFD) -> Orientation {
    match tiff.get_entry(TiffCommonTag::Orientation) {
      Some(entry) => Orientation::from_u16(entry.force_usize(0) as u16),
      None => Orientation::Unknown,
    }
  }

  /// Convert orientation to an image flip operation tuple. The first field is
  /// if x and y coordinates should be swapped (transposed). The second and
  /// third field is horizontal and vertical flipping respectively. For a
  /// correct result, flipping must be done before transposing.
  pub fn to_flips(&self) -> (bool, bool, bool) {
    match *self {
      Orientation::Normal | Orientation::Unknown => (false, false, false),
      Orientation::VerticalFlip => (false, false, true),
      Orientation::HorizontalFlip => (false, true, false),
      Orientation::Rotate180 => (false, true, true),
      Orientation::Transpose => (true, false, false),
      Orientation::Rotate90 => (true, false, true),
      Orientation::Rotate270 => (true, true, false),
      Orientation::Transverse => (true, true, true),
    }
  }

  /// Does the opposite of to_flips()
  pub fn from_flips(flips: (bool, bool, bool)) -> Self {
    match flips {
      (false, false, false) => Orientation::Normal,
      (false, false, true) => Orientation::VerticalFlip,
      (false, true, false) => Orientation::HorizontalFlip,
      (false, true, true) => Orientation::Rotate180,
      (true, false, false) => Orientation::Transpose,
      (true, false, true) => Orientation::Rotate90,
      (true, true, false) => Orientation::Rotate270,
      (true, true, true) => Orientation::Transverse,
    }
  }

  /// Convert orientation to the Tiff Orientation value
  pub fn to_u16(&self) -> u16 {
    match *self {
      Orientation::Unknown => 0,
      Orientation::Normal => 1,
      Orientation::HorizontalFlip => 2,
      Orientation::Rotate180 => 3,
      Orientation::VerticalFlip => 4,
      Orientation::Transpose => 5,
      Orientation::Rotate90 => 6,
      Orientation::Transverse => 7,
      Orientation::Rotate270 => 8,
    }
  }
}

pub(crate) fn ok_cfa_image(camera: Camera, cpp: usize, wb_coeffs: [f32; 4], image: PixU16, dummy: bool) -> Result<RawImage> {
  assert_eq!(cpp, 1);
  Ok(RawImage::new(
    camera.clone(),
    image,
    cpp,
    wb_coeffs,
    RawPhotometricInterpretation::Cfa(CFAConfig::new_from_camera(&camera)),
    None,
    None,
    dummy,
  )?)
}

pub(crate) fn ok_cfa_image_with_blacklevels(camera: Camera, cpp: usize, wb_coeffs: [f32; 4], blacks: [u32; 4], image: PixU16, dummy: bool) -> Result<RawImage> {
  assert_eq!(cpp, 1);
  let blacklevel = BlackLevel::new(&blacks, camera.cfa.width, camera.cfa.height, cpp);
  let img = RawImage::new(
    camera.clone(),
    image,
    cpp,
    wb_coeffs,
    RawPhotometricInterpretation::Cfa(CFAConfig::new_from_camera(&camera)),
    Some(blacklevel),
    None,
    dummy,
  )?;
  Ok(img)
}

/*
pub(crate) fn ok_cfa_image_with_black_white(camera: Camera, cpp: usize, wb_coeffs: [f32; 4], black: u32, white: u32, image: PixU16, dummy: bool) -> Result<RawImage> {
  assert_eq!(cpp, 1);
  let blacklevel = BlackLevel::new(&vec![black; cpp], 1, 1, cpp);
  let whitelevel = WhiteLevel::new(vec![white; cpp]);
  let img = RawImage::new(
    camera.clone(),
    image,
    cpp,
    wb_coeffs,
    RawPhotometricInterpretation::Cfa(CFAConfig::new_from_camera(&camera)),
    Some(blacklevel),
    Some(whitelevel),
    dummy,
  )?;
  Ok(img)
}
   */

pub(crate) fn dynamic_image_from_jpeg_interchange_format(ifd: &IFD, rawsource: &RawSource) -> Result<DynamicImage> {
  let offset = fetch_tiff_tag!(ifd, ExifTag::JPEGInterchangeFormat).force_usize(0) as u64;
  let size = fetch_tiff_tag!(ifd, ExifTag::JPEGInterchangeFormatLength).force_usize(0) as u64;
  let buf = rawsource.subview(offset, size)?;
  image::load_from_memory_with_format(buf, ImageFormat::Jpeg).map_err(|err| RawlerError::DecoderFailed(format!("Failed to read JPEG image: {:?}", err)))
}

pub(crate) fn dynamic_image_from_ifd(ifd: &IFD, rawsource: &RawSource) -> Result<DynamicImage> {
  let tiff_width = fetch_tiff_tag!(ifd, TiffCommonTag::ImageWidth).force_usize(0);
  let tiff_height = fetch_tiff_tag!(ifd, TiffCommonTag::ImageLength).force_usize(0);
  let cpp = fetch_tiff_tag!(ifd, TiffCommonTag::SamplesPerPixel).force_usize(0);
  let bits = fetch_tiff_tag!(ifd, TiffCommonTag::BitsPerSample).force_u32(0);
  let image = plain_image_from_ifd(ifd, rawsource)?;
  match image {
    RawImageData::Integer(samples) => match bits {
      8 => {
        let buf: Vec<u8> = samples.into_iter().map(|p| p as u8).collect();
        match cpp {
          1 => Ok(DynamicImage::ImageLuma8(
            ImageBuffer::<Luma<u8>, Vec<u8>>::from_raw(tiff_width as u32, tiff_height as u32, buf.to_vec())
              .ok_or(RawlerError::DecoderFailed(format!("Create RGB thumbnail from strip failed")))?,
          )),
          3 => Ok(DynamicImage::ImageRgb8(
            ImageBuffer::<Rgb<u8>, Vec<u8>>::from_raw(tiff_width as u32, tiff_height as u32, buf.to_vec())
              .ok_or(RawlerError::DecoderFailed(format!("Create RGB thumbnail from strip failed")))?,
          )),
          // Rawtonic patch (RWH1): errors, not panics, for other sample counts.
          _ => Err(RawlerError::DecoderFailed(format!("Unsupported thumbnail with {} samples per pixel", cpp))),
        }
      }
      9..=16 => {
        let samples = if bits == 16 {
          samples
        } else {
          samples.into_par_iter().map(|p| scale_u16(p, bits)).collect()
        };
        match cpp {
          1 => Ok(DynamicImage::ImageLuma16(
            ImageBuffer::<Luma<u16>, Vec<u16>>::from_raw((tiff_width) as u32, tiff_height as u32, samples)
              .ok_or(RawlerError::DecoderFailed(format!("Create Y image failed")))?,
          )),
          3 => Ok(DynamicImage::ImageRgb16(
            ImageBuffer::<Rgb<u16>, Vec<u16>>::from_raw((tiff_width) as u32, tiff_height as u32, samples)
              .ok_or(RawlerError::DecoderFailed(format!("Create RGB image failed")))?,
          )),
          // Rawtonic patch (RWH1): errors, not panics, for other sample counts.
          _ => Err(RawlerError::DecoderFailed(format!("Unsupported thumbnail with {} samples per pixel", cpp))),
        }
      }
      _ => Err(RawlerError::DecoderFailed(format!("Unsupported image with {} samples per pixel", cpp))),
    },
    RawImageData::Float(samples) => match cpp {
      3 => Ok(DynamicImage::ImageRgb32F(
        // This may not work, rescaling required.
        ImageBuffer::<Rgb<f32>, Vec<f32>>::from_raw(tiff_width as u32, tiff_height as u32, samples)
          .ok_or(RawlerError::DecoderFailed(format!("Create RGB image failed")))?,
      )),
      _ => Err(RawlerError::DecoderFailed(format!("Unsupported image with {} samples per pixel", cpp))),
    },
  }
}

/// Start of a single uncompressed strip whose StripByteCounts is smaller
/// than ImageWidth × ImageLength needs; `None` for regular files.
fn short_single_strip(ifd: &IFD, row_samples: usize, height: usize, bits: u32) -> Option<(u64, usize)> {
  let counts = ifd.get_entry(TiffCommonTag::StripByteCounts)?;
  let offsets = ifd.get_entry(TiffCommonTag::StripOffsets)?;
  if counts.value.count() != 1 || offsets.value.count() != 1 {
    return None;
  }
  let needed = (row_samples * height * bits as usize).div_ceil(8);
  (counts.value.force_usize(0) < needed).then(|| ((ifd.base as usize + offsets.value.force_usize(0)) as u64, needed))
}

pub(crate) fn plain_image_from_ifd(ifd: &IFD, rawsource: &RawSource) -> Result<RawImageData> {
  plain_image_from_ifd_ext(ifd, rawsource, false)
}

/// Rawtonic patch (RAWL1; dnglab 8599522): [`plain_image_from_ifd`], with
/// `ljpeg_dng_bug` for the lossless JPEG of DNG files before version 1.1,
/// whose category 16 differences carry 16 extra bits.
pub(crate) fn plain_image_from_ifd_ext(ifd: &IFD, rawsource: &RawSource, ljpeg_dng_bug: bool) -> Result<RawImageData> {
  let endian = ifd.endian;
  let tiff_width = fetch_tiff_tag!(ifd, TiffCommonTag::ImageWidth).force_usize(0);
  let tiff_height = fetch_tiff_tag!(ifd, TiffCommonTag::ImageLength).force_usize(0);
  let cpp = fetch_tiff_tag!(ifd, TiffCommonTag::SamplesPerPixel).force_usize(0);
  let bits = fetch_tiff_tag!(ifd, TiffCommonTag::BitsPerSample).force_u32(0);
  let sample_format = SampleFormat::extract(ifd)?.unwrap_or(SampleFormat::Uint);
  let compression = CompressionMethod::extract(ifd)?.unwrap_or(CompressionMethod::None);
  let pi = PhotometricInterpretation::extract(ifd)?.unwrap_or(PhotometricInterpretation::BlackIsZero);

  log::debug!(
    "TIFF image: {}x{}, cpp={}, bits={}, compression={:?}, sample_format={:?}, data_mode={:?}, endian={:?}",
    tiff_width,
    tiff_height,
    cpp,
    bits,
    compression,
    sample_format,
    ifd.data_mode()?,
    endian,
  );

  // Rawtonic patch (RWH1; dnglab a03f99d0, ab0672e5 check the same): an
  // error for an empty image, empty tiles or a size beyond the limits of
  // `alloc_image_plain!` (which panicked), before the buffer is allocated.
  if tiff_width == 0 || tiff_height == 0 || cpp == 0 {
    return Err(RawlerError::DecoderFailed(format!(
      "TIFF: invalid image size {}x{} with {} samples",
      tiff_width, tiff_height, cpp
    )));
  }
  let (decode_width, decode_height) = match ifd.data_mode()? {
    DataMode::Strips => (tiff_width, tiff_height),
    DataMode::Tiles => {
      let twidth = fetch_tiff_tag!(ifd, TiffCommonTag::TileWidth).force_usize(0);
      let tlength = fetch_tiff_tag!(ifd, TiffCommonTag::TileLength).force_usize(0);
      if twidth == 0 || tlength == 0 {
        return Err(RawlerError::DecoderFailed(format!("TIFF: invalid tile size {}x{}", twidth, tlength)));
      }
      (
        tiff_width.div_ceil(twidth).saturating_mul(twidth),
        tiff_height.div_ceil(tlength).saturating_mul(tlength),
      )
    }
  };
  crate::packed::check_image("TIFF", decode_width.saturating_mul(cpp), decode_height)?;

  match sample_format {
    SampleFormat::Uint => {
      let mut pixbuf: PixU16 = alloc_image_plain!(decode_width * cpp, decode_height, false);
      match (compression, ifd.data_mode()?) {
        (CompressionMethod::None, DataMode::Strips) => {
          // RAWTONIC: DJI/Hasselblad L2D-20c files state 5280-sample rows in
          // StripByteCounts but store all 5376 (the strip ends exactly at
          // the end of the file); read the full strip when the file holds it.
          let full = short_single_strip(ifd, tiff_width * cpp, tiff_height, bits).and_then(|(offset, needed)| rawsource.subview(offset, needed as u64).ok());
          if let Some(src) = full {
            let width = pixbuf.width;
            PackedDecompressor::new(bits, endian).decompress(src, 0, pixbuf.pixel_rows_mut(), width)?;
          } else {
            decode_strips::<u16>(&mut pixbuf, rawsource, ifd, PackedDecompressor::new(bits, endian))?;
          }
        }
        (CompressionMethod::None, DataMode::Tiles) => {
          decode_tiles::<u16>(&mut pixbuf, rawsource, ifd, PackedDecompressor::new(bits, endian))?;
        }
        (CompressionMethod::ModernJPEG, DataMode::Strips) => {
          if (pi == PhotometricInterpretation::YCbCr && bits == 8) || (pi == PhotometricInterpretation::BlackIsZero && bits == 8) {
            decode_strips::<u16>(&mut pixbuf, rawsource, ifd, JpegDecompressor::new())?;
          } else {
            decode_strips::<u16>(&mut pixbuf, rawsource, ifd, LJpegDecompressor::new_with_dng_bug(ljpeg_dng_bug))?;
          }
        }
        (CompressionMethod::ModernJPEG, DataMode::Tiles) => {
          if (pi == PhotometricInterpretation::YCbCr && bits == 8) || (pi == PhotometricInterpretation::BlackIsZero && bits == 8) {
            decode_tiles::<u16>(&mut pixbuf, rawsource, ifd, JpegDecompressor::new())?;
          } else {
            decode_tiles::<u16>(&mut pixbuf, rawsource, ifd, LJpegDecompressor::new_with_dng_bug(ljpeg_dng_bug))?;
          }
        }
        (CompressionMethod::LossyJPEG, DataMode::Strips) => {
          decode_strips::<u16>(&mut pixbuf, rawsource, ifd, JpegDecompressor::new())?;
        }
        (CompressionMethod::LossyJPEG, DataMode::Tiles) => {
          decode_tiles::<u16>(&mut pixbuf, rawsource, ifd, JpegDecompressor::new())?;
        }
        (CompressionMethod::JPEGXL, DataMode::Strips) => decode_strips::<u16>(&mut pixbuf, rawsource, ifd, JpegXLDecompressor::new(bits))?,
        (CompressionMethod::JPEGXL, DataMode::Tiles) => decode_tiles::<u16>(&mut pixbuf, rawsource, ifd, JpegXLDecompressor::new(bits))?,
        _ => {
          return Err(RawlerError::DecoderFailed(format!(
            "Unsupported compression method: {:?}, storage: {:?}",
            compression,
            ifd.data_mode()?
          )));
        }
      }

      // We need to crop first, before we do stuff like deinterleaving.
      // Padded pixels on output by LJPEG compression will corrupt deinterleave.
      pixbuf = pixbuf.into_crop(Rect::new(Point::zero(), Dim2::new(tiff_width * cpp, tiff_height)));

      if let Some(lintable) = ifd.get_entry(TiffCommonTag::Linearization) {
        apply_linearization(&mut pixbuf, &lintable.value, bits);
      }

      // DNG 1.7.1 may store JPEG-XL data in interleaved format
      let col_ilf = ifd.get_entry(DngTag::ColumnInterleaveFactor).map(|tag| tag.force_u16(0)).unwrap_or(1);
      let row_ilf = ifd.get_entry(DngTag::RowInterleaveFactor).map(|tag| tag.force_u16(0)).unwrap_or(1);
      match (row_ilf, col_ilf) {
        (1, 1) => {}
        (2, 2) => {
          // Make sure pixbuf is properly cropped (e.g. LJPEG padding)
          pixbuf = deinterleave2x2(&pixbuf)?;
        }
        // Rawtonic patch (RWH1): an error, not a panic.
        _ => return Err(RawlerError::DecoderFailed(format!("Unsupported row/column interleave {}x{}", row_ilf, col_ilf))),
      }
      return Ok(RawImageData::Integer(pixbuf.into_inner()));
    }
    // Floating Point (IEEE) storage
    SampleFormat::IEEEFP => {
      let mut pixbuf: PixF32 = alloc_image_f32_plain!(decode_width * cpp, decode_height, false);
      match (compression, ifd.data_mode()?) {
        (CompressionMethod::None, DataMode::Strips) => {
          decode_strips::<f32>(&mut pixbuf, rawsource, ifd, PackedDecompressor::new(bits, endian))?;
        }
        (CompressionMethod::None, DataMode::Tiles) => {
          decode_tiles::<f32>(&mut pixbuf, rawsource, ifd, PackedDecompressor::new(bits, endian))?;
        }
        (CompressionMethod::Deflate, DataMode::Tiles) => {
          let predictor = fetch_tiff_tag!(ifd, TiffCommonTag::Predictor).force_u16(0);
          decode_tiles::<f32>(&mut pixbuf, rawsource, ifd, DeflateDecompressor::new(cpp, predictor, bits, endian))?;
        }
        // RAWTONIC: JPEG XL float tiles (DNG 1.7).
        (CompressionMethod::JPEGXL, DataMode::Tiles) => decode_tiles::<f32>(&mut pixbuf, rawsource, ifd, JpegXLDecompressor::new(bits))?,
        (CompressionMethod::JPEGXL, DataMode::Strips) => decode_strips::<f32>(&mut pixbuf, rawsource, ifd, JpegXLDecompressor::new(bits))?,
        _ => {
          return Err(RawlerError::DecoderFailed(format!(
            "Unsupported compression method: {:?}, storage: {:?}",
            compression,
            ifd.data_mode()?
          )));
        }
      }

      // We need to crop first, before we do stuff like deinterleaving.
      // Padded pixels on output by LJPEG compression will corrupt deinterleave.
      pixbuf = pixbuf.into_crop(Rect::new(Point::zero(), Dim2::new(tiff_width * cpp, tiff_height)));

      // TODO: other corrections (see u16 code above)?

      return Ok(RawImageData::Float(pixbuf.into_inner()));
    }
    // Rawtonic patch (RWH1): an error, not a panic.
    _ => Err(RawlerError::DecoderFailed(format!("Unsupported sample format {:?}", sample_format))),
  }
}

#[multiversion(targets("x86_64+avx+avx2", "x86+sse", "aarch64+neon"))]
pub(super) fn decode_strips<'a, T>(pixbuf: &'a mut Pix2D<T>, file: &RawSource, raw: &IFD, dc: impl Decompressor<'a, T>) -> Result<()>
where
  T: SubPixel + 'a,
{
  let (strips, cont) = raw.strip_data(file)?;
  let height = fetch_tiff_tag!(raw, TiffCommonTag::ImageLength).force_usize(0);
  let rows_per_strip = raw.get_entry(TiffCommonTag::RowsPerStrip).map(|tag| tag.force_usize(0)).unwrap_or(height);
  // Rawtonic patch (RWH1; dnglab a03f99d0): no strips of 0 rows, and fewer
  // strips than the rows need is an error instead of an index panic.
  if rows_per_strip == 0 || pixbuf.width == 0 {
    return Err(RawlerError::DecoderFailed("TIFF: strips of 0 rows or 0 samples".to_string()));
  }
  let line_width = pixbuf.width;
  // If we have a continous buffer, we can optimize decompression of multiple strips.
  if let Some(src) = cont {
    // Some decompressors performing badly when skip_rows is > 0, because they need to
    // decompress the skipped rows anyway.
    if dc.strips_optimized() {
      decode_threaded_prealloc(pixbuf, &|line, row| dc.decompress(src, row, std::iter::once(line), line_width))?;
    } else {
      dc.decompress(src, 0, pixbuf.pixel_rows_mut(), line_width)?;
    }
  } else {
    decode_threaded_multiline_prealloc(pixbuf, rows_per_strip, &|lines, strip, _row| {
      let src = strips.get(strip).ok_or_else(|| format!("TIFF: strip {} is missing", strip))?;
      dc.decompress(src, 0, lines, line_width)
    })?;
  }

  Ok(())
}

#[multiversion(targets("x86_64+avx+avx2", "x86+sse", "aarch64+neon"))]
pub(super) fn decode_tiles<'a, T>(pixbuf: &'a mut Pix2D<T>, file: &RawSource, raw: &IFD, dc: impl Decompressor<'a, T>) -> Result<()>
where
  T: SubPixel + 'a,
{
  use crate::tiles::TilesMut;

  let tiles_src = raw.tile_data(file)?;

  let width = fetch_tiff_tag!(raw, TiffCommonTag::ImageWidth).force_usize(0);
  let height = fetch_tiff_tag!(raw, TiffCommonTag::ImageLength).force_usize(0);
  let cpp = fetch_tiff_tag!(raw, TiffCommonTag::SamplesPerPixel).force_usize(0);
  let twidth = fetch_tiff_tag!(raw, TiffCommonTag::TileWidth).force_usize(0); // * cpp;
  let tlength = fetch_tiff_tag!(raw, TiffCommonTag::TileLength).force_usize(0);
  // Rawtonic patch (RWH1; dnglab a03f99d0): checked tile geometry.
  if width == 0 || height == 0 || cpp == 0 || twidth == 0 || tlength == 0 {
    return Err(RawlerError::DecoderFailed(format!(
      "TIFF: invalid tile geometry {}x{} in {}x{}",
      twidth, tlength, width, height
    )));
  }
  let coltiles = width.div_ceil(twidth);
  let rowtiles = height.div_ceil(tlength);
  if coltiles.checked_mul(rowtiles) != Some(tiles_src.len()) {
    return Err(format_args!("DNG: trying to decode {} tiles from {} offsets", coltiles * rowtiles, tiles_src.len()).into());
  }

  let tiles = pixbuf
    .data
    .into_tiles_iter_mut(pixbuf.width / cpp, cpp, twidth, tlength)
    .map_err(|_| RawlerError::DecoderFailed(format!("Unable to divide source image into tiles")))?;

  let line_width = twidth * cpp;
  tiles
    .enumerate()
    .par_bridge()
    .map(|(tile_id, tile)| {
      //eprintln!("Decode tile id {}", tile_id);
      dc.decompress(tiles_src[tile_id], 0, tile.into_iter_mut(), line_width)
    })
    .collect::<std::result::Result<Vec<()>, _>>()?;

  Ok(())
}

/// Rawtonic patch (RWH1; dnglab 2284d01e): the dither seed of a row, the
/// first four bytes (zero-padded for rows shorter than that, which panicked).
pub(crate) fn dither_seed(bytes: &[u8]) -> u32 {
  let mut seed = [0_u8; 4];
  let n = bytes.len().min(4);
  seed[..n].copy_from_slice(&bytes[..n]);
  u32::from_le_bytes(seed)
}

pub(crate) fn apply_linearization(image: &mut PixU16, tbl: &Value, bits: u32) {
  match tbl {
    Value::Short(points) => {
      if points.is_empty() {
        return;
      }
      let table = LookupTable::new_with_bits(points, bits);
      image.par_pixel_rows_mut().for_each(|row| {
        let mut random = dither_seed(row.as_bytes());
        row.iter_mut().for_each(|p| {
          *p = table.dither(*p, &mut random);
        })
      });
    }
    _ => {
      panic!("Unsupported linear table");
    }
  }
}

/// The struct that holds all the info about the cameras and is able to decode a file
#[derive(Debug, Clone, Default)]
pub struct RawLoader {
  cameras: HashMap<(String, String, String), Camera>,
  #[allow(dead_code)] // TODO: remove once naked cams supported again
  naked: HashMap<usize, Camera>,
}

impl RawLoader {
  /// Creates a new raw loader using the camera information included in the library
  pub fn new() -> RawLoader {
    let toml = match CAMERAS_TOML.parse::<toml::Value>() {
      Ok(val) => val,
      Err(e) => panic!("{}", format!("Error parsing cameras.toml: {:?}", e)),
    };

    let mut cams = Vec::new();
    for camera in toml.get("cameras").unwrap().as_array().unwrap() {
      // Create a list of all the camera modes including the base one
      let mut cammodes = Vec::new();
      let ct = camera.as_table().unwrap();
      cammodes.push(ct);
      if let Some(val) = ct.get("modes") {
        for mode in val.as_array().unwrap() {
          cammodes.push(mode.as_table().unwrap());
        }
      }

      // Start with the basic camera
      let mut cam = Camera::new();
      cam.update_from_toml(cammodes[0]);
      // Create a list of alias names including the base one
      let mut camnames = vec![(cam.model.clone(), cam.clean_model.clone())];
      if let Some(val) = ct.get("model_aliases") {
        for alias in val.as_array().unwrap() {
          camnames.push((alias[0].as_str().unwrap().to_string().clone(), alias[1].as_str().unwrap().to_string().clone()));
        }
      }

      // For each combination of alias and mode (including the base ones) create Camera
      for (model, clean_model) in camnames {
        for ct in cammodes.clone() {
          let mut mcam = cam.clone();
          mcam.update_from_toml(ct);
          mcam.model = model.clone();
          mcam.clean_model = clean_model.clone();
          // Rawtonic patch: keep the base entry's name for aliases.
          mcam.canonical_model = cam.clean_model.clone();
          cams.push(mcam);
        }
      }
    }

    let mut map = HashMap::new();
    let mut naked = HashMap::new();
    for cam in cams {
      map.insert((cam.make.clone(), cam.model.clone(), cam.mode.clone()), cam.clone());
      if cam.filesize > 0 {
        naked.insert(cam.filesize, cam);
      }
    }

    RawLoader { cameras: map, naked }
  }

  /// Get list of cameras
  pub fn get_cameras(&self) -> &HashMap<(String, String, String), Camera> {
    &self.cameras
  }

  /// Metadata for RAW containers whose headers can be parsed by seeking.
  /// Keep the decoder's metadata interpretation, including maker notes.
  pub fn read_header_metadata(&self, mut reader: impl std::io::Read + std::io::Seek) -> Result<RawMetadata> {
    let mut magic = [0; 8];
    reader.read_exact(&mut magic)?;
    reader.rewind()?;
    if &magic == b"FUJIFILM" {
      return raf::RafDecoder::from_reader(&mut reader, self)?.header_metadata();
    }
    // Proprietary TIFF magic values used by Olympus and Panasonic.
    if !matches!(&magic[..4], b"IIRO" | b"MMOR" | b"IIRS" | b"IIU\0") {
      return Err("No supported RAW header".into());
    }
    let tiff = GenericTiffReader::new(&mut reader, 0, 0, None, &[])?;
    if tiff.has_entry(DngTag::DNGVersion) {
      return Err("DNG requires the regular metadata reader".into());
    }
    let make = tiff
      .get_entry(TiffCommonTag::Make)
      .and_then(|entry| entry.value.as_string().map(|s| s.trim_end()));
    match make {
      Some("OLYMPUS IMAGING CORP." | "OLYMPUS CORPORATION" | "OLYMPUS OPTICAL CO.,LTD" | "OM Digital Solutions") => {
        orf::OrfDecoder::from_reader(&mut reader, tiff, self)?.header_metadata()
      }
      Some("Panasonic" | "LEICA" | "LEICA CAMERA AG") => rw2::Rw2Decoder::from_tiff(tiff, self)?.header_metadata(),
      _ => Err("No supported RAW header".into()),
    }
  }

  /// Returns a decoder for a given buffer
  pub fn get_decoder<'b>(&'b self, rawfile: &RawSource) -> Result<Box<dyn Decoder + 'b>> {
    if mrw::is_mrw(rawfile) {
      let dec = Box::new(mrw::MrwDecoder::new(rawfile, self)?);
      return Ok(dec as Box<dyn Decoder>);
    }

    if raf::is_raf(rawfile) {
      let dec = Box::new(raf::RafDecoder::new(rawfile, self)?);
      return Ok(dec as Box<dyn Decoder>);
    }

    if ari::is_ari(rawfile) {
      let dec = Box::new(ari::AriDecoder::new(rawfile, self)?);
      return Ok(dec as Box<dyn Decoder>);
    }

    if qtk::is_qtk(rawfile) {
      let dec = Box::new(qtk::QtkDecoder::new(rawfile, self)?);
      return Ok(dec as Box<dyn Decoder>);
    }

    if ciff::is_ciff(rawfile) {
      let dec = Box::new(crw::CrwDecoder::new(rawfile, self)?);
      return Ok(dec as Box<dyn Decoder>);
    }

    if jfif::is_exif(rawfile) {
      let exif = jfif::Jfif::new(rawfile)?;
      if let Some(make) = exif
        .exif_ifd()
        .and_then(|ifd| ifd.get_entry(TiffCommonTag::Make))
        .and_then(|entry| entry.value.as_string().map(|s| s.as_str().trim_end()))
      {
        match make {
          "Konica Minolta Photo Imaging, Inc." => {
            let dec = Box::new(mrw::MrwDecoder::new_jfif(rawfile, exif, self)?);
            return Ok(dec as Box<dyn Decoder>);
          }
          _ => {
            log::warn!("Unknown make for EXIF file: {}", make);
          }
        }
      }
    }

    if x3f::is_x3f(rawfile) {
      let dec = Box::new(x3f::X3fDecoder::new(rawfile, self)?);
      return Ok(dec as Box<dyn Decoder>);
    }

    match Bmff::new(&mut rawfile.reader()) {
      Ok(bmff) => {
        if bmff.compatible_brand("crx ") {
          return Ok(Box::new(cr3::Cr3Decoder::new(rawfile, bmff, self)?));
        }
      }
      Err(e) => {
        debug!("It's not a BMFF file: {:?}", e);
      }
    }

    match GenericTiffReader::new(&mut rawfile.reader(), 0, 0, None, &[]) {
      Ok(tiff) => {
        debug!("File is a TIFF file!");

        macro_rules! use_decoder {
          ($dec:ty, $buf:ident, $tiff:ident, $rawdec:ident) => {
            Ok(Box::new(<$dec>::new(rawfile, $tiff, $rawdec)?) as Box<dyn Decoder>)
          };
        }

        if tiff.has_entry(DngTag::DNGVersion) {
          return Ok(Box::new(dng::DngDecoder::new(rawfile, tiff, self)?));
        }

        // The DCS560C is really a CR2 camera so we just special case it here
        if let Some(model) = tiff.get_entry(TiffCommonTag::Model) {
          if model.get_string().ok() == Some(&String::from("DCS560C")) {
            return use_decoder!(cr2::Cr2Decoder, rawfile, tiff, self);
          }
        }

        if let Some(make) = tiff
          .get_entry(TiffCommonTag::Make)
          .and_then(|entry| entry.value.as_string().map(|s| s.as_str().trim_end()))
        {
          match make {
            "Canon" => return use_decoder!(cr2::Cr2Decoder, rawfile, tiff, self),
            "PENTAX" => return use_decoder!(pef::PefDecoder, rawfile, tiff, self),
            "PENTAX Corporation" => return use_decoder!(pef::PefDecoder, rawfile, tiff, self),
            "RICOH IMAGING COMPANY, LTD." => return use_decoder!(pef::PefDecoder, rawfile, tiff, self),
            "Phase One" => return use_decoder!(iiq::IiqDecoder, rawfile, tiff, self),
            "Phase One A/S" => return use_decoder!(iiq::IiqDecoder, rawfile, tiff, self),
            "Leaf" => return use_decoder!(iiq::IiqDecoder, rawfile, tiff, self),
            "Hasselblad" => return use_decoder!(tfr::TfrDecoder, rawfile, tiff, self),
            "SONY" => return use_decoder!(arw::ArwDecoder, rawfile, tiff, self),
            // Rawtonic: rebranded bodies (Lunar = NEX-7, GX-1L = K110D).
            "HASSELBLAD" => return use_decoder!(arw::ArwDecoder, rawfile, tiff, self),
            "SAMSUNG TECHWIN" => return use_decoder!(pef::PefDecoder, rawfile, tiff, self),
            "Mamiya-OP Co.,Ltd." => return use_decoder!(mef::MefDecoder, rawfile, tiff, self),
            "OLYMPUS IMAGING CORP." => return use_decoder!(orf::OrfDecoder, rawfile, tiff, self),
            "OLYMPUS CORPORATION" => return use_decoder!(orf::OrfDecoder, rawfile, tiff, self),
            "OLYMPUS OPTICAL CO.,LTD" => return use_decoder!(orf::OrfDecoder, rawfile, tiff, self),
            "OM Digital Solutions" => return use_decoder!(orf::OrfDecoder, rawfile, tiff, self),
            "SAMSUNG" => return use_decoder!(srw::SrwDecoder, rawfile, tiff, self),
            "SEIKO EPSON CORP." => return use_decoder!(erf::ErfDecoder, rawfile, tiff, self),
            "EASTMAN KODAK COMPANY" => return use_decoder!(kdc::KdcDecoder, rawfile, tiff, self),
            "Eastman Kodak Company" => return use_decoder!(kdc::KdcDecoder, rawfile, tiff, self),
            "KODAK" => return use_decoder!(dcs::DcsDecoder, rawfile, tiff, self),
            "Kodak" => return use_decoder!(dcr::DcrDecoder, rawfile, tiff, self),
            "Panasonic" => return use_decoder!(rw2::Rw2Decoder, rawfile, tiff, self),
            "LEICA" => return use_decoder!(rw2::Rw2Decoder, rawfile, tiff, self),
            "LEICA CAMERA AG" => return use_decoder!(rw2::Rw2Decoder, rawfile, tiff, self),
            "FUJIFILM" => {
              let dec = Box::new(raf::RafDecoder::new(rawfile, self)?);
              return Ok(dec as Box<dyn Decoder>);
            }
            "NIKON" => return use_decoder!(nrw::NrwDecoder, rawfile, tiff, self),
            "Nikon" => return use_decoder!(nef::NefDecoder, rawfile, tiff, self),
            "NIKON CORPORATION" => return use_decoder!(nef::NefDecoder, rawfile, tiff, self),
            x => {
              return Err(RawlerError::Unsupported {
                what: format!("Couldn't find a decoder for make \"{}\"", x),
                make: make.to_string(),
                model: tiff
                  .get_entry(TiffCommonTag::Model)
                  .and_then(|entry| entry.as_string().cloned())
                  .unwrap_or_default(),
                mode: String::new(),
              });
            }
          }
        }

        if tiff.has_entry(TiffCommonTag::Software) {
          // Last ditch effort to identify Leaf cameras without Make and Model
          if fetch_tiff_tag!(tiff, TiffCommonTag::Software).as_string() == Some(&"Camera Library".to_string()) {
            return use_decoder!(mos::MosDecoder, rawfile, tiff, self);
          }
        }
      }
      Err(e) => {
        debug!("File is not a tiff file: {:?}", e);
      }
    }

    // If all else fails see if we match by filesize to one of those CHDK style files
    let data = rawfile.as_vec()?;
    if let Some(cam) = self.naked.get(&data.len()) {
      return Ok(Box::new(nkd::NakedDecoder::new(cam.clone(), self)?));
    }

    Err(RawlerError::Unsupported {
      what: String::from("No decoder found"),
      model: "".to_string(),
      make: "".to_string(),
      mode: "".to_string(),
    })
  }

  /// Check support
  fn check_supported_with_everything<'a>(&'a self, make: &str, model: &str, mode: &str) -> Result<Camera> {
    match self.cameras.get(&(make.to_string(), model.to_string(), mode.to_string())) {
      Some(cam) => Ok(cam.clone()),
      None => Err(RawlerError::Unsupported {
        what: String::from("Unknown camera"),
        model: model.to_string(),
        make: make.to_string(),
        mode: mode.to_string(),
      }),
    }
  }

  fn check_supported_with_mode(&self, ifd0: &IFD, mode: &str) -> Result<Camera> {
    let make = fetch_tiff_tag!(ifd0, TiffCommonTag::Make).get_string()?.trim_end();
    let model = fetch_tiff_tag!(ifd0, TiffCommonTag::Model).get_string()?.trim_end();
    self.check_supported_with_everything(make, model, mode)
  }

  #[allow(dead_code)]
  fn check_supported(&self, ifd0: &IFD) -> Result<Camera> {
    self.check_supported_with_mode(ifd0, "")
  }

  fn decode_unsafe(&self, rawfile: &RawSource, params: &RawDecodeParams, dummy: bool) -> Result<RawImage> {
    let decoder = self.get_decoder(rawfile)?;
    decoder.raw_image(rawfile, params, dummy)
  }

  /// Decodes an input into a RawImage
  pub fn decode(&self, rawfile: &RawSource, params: &RawDecodeParams, dummy: bool) -> Result<RawImage> {
    //let buffer = Buffer::new(reader)?;

    match panic::catch_unwind(AssertUnwindSafe(|| self.decode_unsafe(rawfile, params, dummy))) {
      Ok(val) => val,
      Err(_) => Err(RawlerError::DecoderFailed(format!("Caught a panic while decoding.{}", BUG))),
    }
  }

  /// Decodes a file into a RawImage
  pub fn decode_file(&self, path: &Path) -> Result<RawImage> {
    let rawfile = RawSource::new(path)?;
    self.decode(&rawfile, &RawDecodeParams::default(), false)
  }

  /// Decodes a file into a RawImage
  pub fn raw_image_count_file(&self, path: &Path) -> Result<usize> {
    let rawfile = RawSource::new(path).map_err(|err| RawlerError::with_io_error("raw_image_count_file()", path, err))?;
    let decoder = self.get_decoder(&rawfile)?;
    decoder.raw_image_count()
  }

  // Decodes an unwrapped input (just the image data with minimal metadata) into a RawImage
  // This is only useful for fuzzing really
  #[doc(hidden)]
  pub fn decode_unwrapped(&self, rawfile: &RawSource) -> Result<RawImageData> {
    match panic::catch_unwind(AssertUnwindSafe(|| unwrapped::decode_unwrapped(rawfile))) {
      Ok(val) => val,
      Err(_) => Err(RawlerError::DecoderFailed(format!("Caught a panic while decoding.{}", BUG))),
    }
  }
}

pub fn decode_unthreaded<F>(width: usize, height: usize, dummy: bool, closure: &F) -> PixU16
where
  F: Fn(&mut [u16], usize) + Sync,
{
  let mut out: PixU16 = alloc_image!(width, height, dummy);
  out.pixels_mut().chunks_exact_mut(width).enumerate().for_each(|(row, line)| {
    closure(line, row);
  });
  out
}

pub fn decode_threaded<F>(width: usize, height: usize, dummy: bool, closure: &F) -> PixU16
where
  F: Fn(&mut [u16], usize) + Sync,
{
  let mut out: PixU16 = alloc_image!(width, height, dummy);
  // Rawtonic patch (RWH1): the helpers below skip or refuse an image of zero
  // width (or zero lines per chunk) instead of panicking on a zero chunk size.
  if width == 0 {
    return out;
  }
  out.pixels_mut().par_chunks_exact_mut(width).enumerate().for_each(|(row, line)| {
    closure(line, row);
  });
  out
}

pub fn decode_threaded_prealloc<'a, T, F>(pixbuf: &'a mut Pix2D<T>, closure: &F) -> std::result::Result<(), String>
where
  F: Fn(&'a mut [T], usize) -> std::result::Result<(), String> + Sync,
  T: SubPixel + 'a,
{
  let width = pixbuf.width;
  if width == 0 {
    return Err("image of width 0".to_string());
  }
  pixbuf
    .pixels_mut()
    .par_chunks_exact_mut(width)
    .enumerate()
    .map(|(row, line)| closure(line, row))
    .collect::<std::result::Result<Vec<()>, _>>()?;
  Ok(())
}

pub fn decode_threaded_multiline<F>(width: usize, height: usize, lines: usize, dummy: bool, closure: &F) -> std::result::Result<PixU16, String>
where
  F: Fn(&mut [u16], usize) -> std::result::Result<(), String> + Sync,
{
  let mut out: PixU16 = alloc_image_ok!(width, height, dummy);
  if width * lines == 0 {
    return Err("image of width 0 or strips of 0 lines".to_string());
  }
  out
    .pixels_mut()
    .par_chunks_mut(width * lines)
    .enumerate()
    .map(|(row, line)| closure(line, row * lines))
    .collect::<std::result::Result<Vec<()>, _>>()?;
  Ok(out)
}

/// Split pixbuf by `lines`.
/// Caution: The last chunk may not be equal to `lines`.
pub fn decode_threaded_multiline_prealloc<'a, T, F>(pixbuf: &'a mut Pix2D<T>, lines: usize, closure: &F) -> std::result::Result<(), String>
where
  F: Fn(&mut (dyn LineIteratorMut<'a, T>), usize, usize) -> std::result::Result<(), String> + Sync,
  T: SubPixel + 'a,
{
  let width = pixbuf.width;
  let chunksize = pixbuf.width * lines;
  if chunksize == 0 {
    return Err("image of width 0 or strips of 0 lines".to_string());
  }
  pixbuf
    .pixels_mut()
    .par_chunks_mut(chunksize)
    .enumerate()
    .map(|(strip, chunk)| closure(&mut chunk.chunks_exact_mut(width), strip, strip * lines))
    .collect::<std::result::Result<Vec<()>, _>>()?;
  Ok(())
}

/// This is used for streams where not chunked at line boundaries.
pub fn decode_threaded_chunked<F>(width: usize, height: usize, chunksize: usize, dummy: bool, closure: &F) -> PixU16
where
  F: Fn(&mut [u16], usize) + Sync,
{
  let mut out: PixU16 = alloc_image!(width, height, dummy);
  if chunksize == 0 {
    return out;
  }
  out.pixels_mut().par_chunks_mut(chunksize).enumerate().for_each(|(chunk_id, chunk)| {
    closure(chunk, chunk_id);
  });
  out
}
