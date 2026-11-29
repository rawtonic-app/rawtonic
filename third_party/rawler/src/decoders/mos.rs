use crate::RawImage;
use crate::RawLoader;
use crate::RawlerError;
use crate::Result;
use crate::alloc_image_ok;
use crate::analyze::FormatDump;
use crate::decompressors::ljpeg::LjpegDecompressor;
use crate::exif::Exif;
use crate::formats::tiff::GenericTiffReader;
use crate::formats::tiff::reader::TiffReader;
use crate::packed::decode_16be;
use crate::packed::decode_16le;
use crate::pixarray::PixU16;
use crate::rawsource::RawSource;
use crate::tags::TiffCommonTag;

use super::Camera;
use super::Decoder;
use super::FormatHint;
use super::RawDecodeParams;
use super::RawMetadata;
use super::ok_cfa_image;

#[derive(Debug, Clone)]
pub struct MosDecoder<'a> {
  #[allow(unused)]
  rawloader: &'a RawLoader,
  tiff: GenericTiffReader,
  camera: Camera,
}

impl<'a> MosDecoder<'a> {
  pub fn new(_file: &RawSource, tiff: GenericTiffReader, rawloader: &'a RawLoader) -> Result<MosDecoder<'a>> {
    let make = Self::xmp_tag(&tiff, "Make")?;
    let model_full = Self::xmp_tag(&tiff, "Model")?;
    let model = model_full.split_terminator('(').next().unwrap();
    let camera = rawloader.check_supported_with_everything(&make, model, "")?;

    Ok(MosDecoder { tiff, rawloader, camera })
  }
}

impl<'a> Decoder for MosDecoder<'a> {
  fn raw_image(&self, file: &RawSource, _params: &RawDecodeParams, dummy: bool) -> Result<RawImage> {
    let raw = self
      .tiff
      .find_first_ifd_with_tag(TiffCommonTag::TileOffsets)
      .ok_or_else(|| RawlerError::DecoderFailed(format!("Failed to find a IFD with TileOffsets tag")))?;
    let width = fetch_tiff_tag!(raw, TiffCommonTag::ImageWidth).force_usize(0);
    let height = fetch_tiff_tag!(raw, TiffCommonTag::ImageLength).force_usize(0);
    let offset = fetch_tiff_tag!(raw, TiffCommonTag::TileOffsets).force_usize(0);
    let src = file.subview_until_eof(offset as u64)?;

    let image = match fetch_tiff_tag!(raw, TiffCommonTag::Compression).force_usize(0) {
      1 => {
        if self.tiff.little_endian() {
          decode_16le(src, width, height, dummy)?
        } else {
          decode_16be(src, width, height, dummy)?
        }
      }
      7 | 99 => self.decode_compressed(&self.camera, src, width, height, dummy)?,
      x => return Err(RawlerError::unsupported(&self.camera, format!("MOS: unsupported compression {}", x))),
    };

    let cpp = 1;
    ok_cfa_image(self.camera.clone(), cpp, self.get_wb()?, image, dummy)
  }

  fn format_dump(&self) -> FormatDump {
    todo!()
  }

  fn raw_metadata(&self, _file: &RawSource, _params: &RawDecodeParams) -> Result<RawMetadata> {
    let mut exif = Exif::new(self.tiff.root_ifd())?;
    // Rawtonic patch (DECOV1): Leaf backs record how the sensor sat in the
    // Leaf metadata, not in a TIFF Orientation tag; without it a back
    // turned a quarter developed on its side (Aptus 22 against its own
    // preview).
    if exif.orientation.is_none() {
      exif.orientation = self.leaf_orientation();
    }
    let mdata = RawMetadata::new(&self.camera, exif);
    Ok(mdata)
  }

  fn format_hint(&self) -> FormatHint {
    FormatHint::MOS
  }
}

impl<'a> MosDecoder<'a> {
  fn get_wb(&self) -> Result<[f32; 4]> {
    let meta = fetch_tiff_tag!(self.tiff, TiffCommonTag::LeafMetadata).get_data();
    let mut pos = 0;
    // We need at least 16+45+10 bytes for the NeutObj_neutrals section itself
    while pos + 70 < meta.len() {
      if meta[pos..pos + 16] == b"NeutObj_neutrals"[..] {
        let data = &meta[pos + 44..];
        if let Some(endpos) = data.iter().position(|&x| x == 0) {
          let nums = String::from_utf8_lossy(&data[0..endpos])
            .split_terminator('\n')
            .map(|x| x.parse::<f32>().unwrap_or(f32::NAN))
            .collect::<Vec<f32>>();
          if nums.len() == 4 {
            return Ok([nums[0] / nums[1], nums[0] / nums[2], nums[0] / nums[3], f32::NAN]);
          }
        }
        break;
      }
      pos += 1;
    }
    Ok([f32::NAN, f32::NAN, f32::NAN, f32::NAN])
  }

  /// The EXIF orientation of the Leaf metadata's turn for viewing:
  /// `ImgProf_rotation_angle` less the turn the raw data were already stored
  /// with (`CaptProf_raw_data_rotation`), as LibRaw's `parse_mos` nets them,
  /// mapped 90 → 6, 180 → 3, 270 → 8.
  fn leaf_orientation(&self) -> Option<u16> {
    let meta = self.tiff.get_entry(TiffCommonTag::LeafMetadata)?.get_data();
    leaf_net_orientation(leaf_value(meta, b"ImgProf_rotation_angle")?, leaf_value(meta, b"CaptProf_raw_data_rotation"))
  }

  fn xmp_tag(tiff: &GenericTiffReader, tag: &str) -> Result<String> {
    let xmp_bytes = fetch_tiff_tag!(tiff, TiffCommonTag::Xmp).get_data();
    let xmp = String::from_utf8_lossy(xmp_bytes);
    let error = format!("MOS: Couldn't find XMP tag {}", tag);
    let start = xmp.find(&format!("<tiff:{}>", tag)).ok_or_else(|| error.clone())?;
    let end = xmp.find(&format!("</tiff:{}>", tag)).ok_or(error)?;

    Ok(xmp[start + tag.len() + 7..end].to_string())
  }

  pub fn decode_compressed(&self, cam: &Camera, src: &[u8], width: usize, height: usize, dummy: bool) -> Result<PixU16> {
    let interlaced = cam.find_hint("interlaced");
    Self::do_decode(src, interlaced, width, height, dummy)
  }

  pub(crate) fn do_decode(src: &[u8], interlaced: bool, width: usize, height: usize, dummy: bool) -> Result<PixU16> {
    if dummy {
      return Ok(PixU16::new_uninit(width, height));
    }

    let decompressor = LjpegDecompressor::new_full(src, true, true)?;
    let ljpegout = decompressor.decode_leaf(width, height)?;
    if interlaced {
      let mut out = alloc_image_ok!(width, height, dummy);
      for (row, line) in ljpegout.pixels().chunks_exact(width).enumerate() {
        let orow = if row & 1 == 1 { height - 1 - row / 2 } else { row / 2 };
        out[orow * width..(orow + 1) * width].copy_from_slice(line);
      }
      Ok(out)
    } else {
      Ok(ljpegout)
    }
  }
}

/// The text value of the Leaf metadata packet `name` ("PKTS", version,
/// 40-byte name, big-endian size, value; LibRaw's parse_mos), up to its NUL.
fn leaf_value<'m>(meta: &'m [u8], name: &[u8]) -> Option<&'m str> {
  let mut pos = 0;
  while let Some(found) = meta.get(pos..)?.windows(4).position(|w| w == b"PKTS") {
    let start = pos + found;
    let packet_name = meta.get(start + 8..start + 48)?;
    let size = u32::from_be_bytes(meta.get(start + 48..start + 52)?.try_into().ok()?) as usize;
    if packet_name.split(|&b| b == 0).next() == Some(name) {
      let value = meta.get(start + 52..(start + 52).checked_add(size)?)?;
      let value = value.split(|&b| b == 0).next()?;
      return std::str::from_utf8(value).ok();
    }
    pos = start + 4;
  }
  None
}

/// The orientation of a view turn `angle` less the stored turn `raw` (both
/// degrees; a missing or unreadable stored turn counts as 0).
fn leaf_net_orientation(angle: &str, raw: Option<&str>) -> Option<u16> {
  // i64: a damaged value at the ends of i32 cannot overflow the difference.
  let angle = angle.trim().parse::<i32>().ok()? as i64;
  let raw = raw.and_then(|r| r.trim().parse::<i32>().ok()).unwrap_or(0) as i64;
  leaf_rotation_orientation(angle - raw)
}

fn leaf_rotation_orientation(degrees: i64) -> Option<u16> {
  match degrees.rem_euclid(360) {
    0 => Some(1),
    90 => Some(6),
    180 => Some(3),
    270 => Some(8),
    _ => None,
  }
}

#[cfg(test)]
mod tests {
  use super::{leaf_net_orientation, leaf_value};

  fn packet(name: &str, value: &str) -> Vec<u8> {
    let mut p = b"PKTS".to_vec();
    p.extend_from_slice(&1u32.to_be_bytes());
    let mut n = name.as_bytes().to_vec();
    n.resize(40, 0);
    p.extend_from_slice(&n);
    let mut v = value.as_bytes().to_vec();
    v.push(0);
    p.extend_from_slice(&(v.len() as u32).to_be_bytes());
    p.extend_from_slice(&v);
    p
  }

  #[test]
  fn leaf_rotation_angle_gives_the_orientation() {
    let mut meta = packet("CaptProf_raw_data_rotation", "0");
    meta.extend(packet("ImgProf_rotation_angle", "90"));
    meta.extend(packet("SelObj_orientation", "0"));
    assert_eq!(leaf_value(&meta, b"ImgProf_rotation_angle"), Some("90"));
    assert_eq!(leaf_value(&meta, b"ImgProf_rotation"), None);
    let orientation = |angle| leaf_net_orientation(angle, Some("0"));
    assert_eq!(
      ["0", "90", "180", "270", "-90", "45", "x"].map(orientation),
      [Some(1), Some(6), Some(3), Some(8), Some(8), None, None]
    );
    // Raw data already stored turned: only the rest of the turn is left
    // (both 90 → upright as stored; 270 view on 90 stored → 180).
    assert_eq!(leaf_net_orientation("90", Some("90")), Some(1));
    assert_eq!(leaf_net_orientation("270", Some("90")), Some(3));
    assert_eq!(leaf_net_orientation("0", Some("90")), Some(8));
    assert_eq!(leaf_net_orientation("90", None), Some(6));
    assert_eq!(leaf_net_orientation("90", Some("x")), Some(6));
    // Damaged extreme values: no overflow, a quarter-turn multiple or nothing.
    assert_eq!(leaf_net_orientation("-2147483648", Some("2147483647")), None);
    assert_eq!(leaf_net_orientation("2147483647", Some("-2147483648")), None);
    assert_eq!(leaf_net_orientation("2147483520", Some("-2147483610")), Some(6));
    // A truncated packet is no value, not a panic.
    assert_eq!(leaf_value(&meta[..meta.len() - 3], b"SelObj_orientation"), None);
  }
}
