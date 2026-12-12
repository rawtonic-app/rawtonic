use byteorder::BigEndian;
use byteorder::LittleEndian;
use byteorder::ReadBytesExt;
use image::DynamicImage;
use std::collections::BTreeMap;
use std::io::Cursor;
use std::io::SeekFrom;
use std::io::{Read, Seek};
use std::mem::size_of;

use crate::CFA;
use crate::RawImage;
use crate::RawLoader;
use crate::RawlerError;
use crate::Result;
use crate::alloc_image;
use crate::alloc_image_plain;
use crate::analyze::FormatDump;
use crate::bits::BEu32;
use crate::bits::Endian;
use crate::decoders::raf::fuji_decompressor::decompress_fuji;
use crate::exif::Exif;
use crate::formats::jfif::Jfif;
use crate::formats::tiff::ifd::OffsetMode;
use crate::formats::tiff::*;
use crate::imgop::Dim2;
use crate::imgop::Point;
use crate::imgop::Rect;
use crate::packed::*;
use crate::pixarray::PixU16;
use crate::rawimage::BlackLevel;
use crate::rawimage::CFAConfig;
use crate::rawimage::RawPhotometricInterpretation;
use crate::rawimage::WhiteLevel;
use crate::rawsource::RawSource;
use crate::tags::DngTag;
use crate::tags::ExifTag;
use crate::tags::TiffCommonTag;

use super::Camera;
use super::Decoder;
use super::FormatHint;
use super::RawDecodeParams;
use super::RawMetadata;

mod dbp;
mod fuji_decompressor;

/// RAF decoder
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct RafDecoder<'a> {
  #[allow(unused)]
  rawloader: &'a RawLoader,
  ifd: IFD,
  makernotes: IFD,
  camera: Camera,
  /// Rawtonic patch (from rawler 0.8.0): the camera's `compressed` mode
  /// (its own active area), used for lossless/lossy compressed RAFs.
  camera_compressed: Option<Camera>,
}

/// Check if file has RAF signature
pub fn is_raf(file: &RawSource) -> bool {
  match file.subview(0, 8) {
    Ok(buf) => buf[0..8] == b"FUJIFILM"[..],
    Err(_) => false,
  }
}

/// We need to inject a virtual IFD into main IFD.
/// The RAF data block is not a regular TIFF structure but
/// a proprietary structure. This tag id should be unlikely
/// to appear in main IFD.
const RAF_TAG_VIRTUAL_RAF_DATA: u16 = 0xfaaa;

/// Parse a proprietary RAF data structure and return a virtual IFD.
/// Unfortunately, Fujifilm forgot to add a type field to these
/// tags, so we need to match by tag.
fn parse_raf_format(stream: &mut (impl Read + Seek), offset: u32) -> Result<IFD> {
  let mut entries = BTreeMap::new();
  stream.seek(SeekFrom::Start(offset as u64))?;
  let num = stream.read_u32::<BigEndian>()?; // Directory entries in this IFD
  if num > 4000 {
    return Err(format_args!("too many entries in IFD ({})", num).into());
  }
  for _ in 0..num {
    let tag = stream.read_u16::<BigEndian>()?;
    let len = stream.read_u16::<BigEndian>()? as usize;
    //eprintln!("RAF tag: 0x{:X}, len: {}", tag, len);

    match RafTags::try_from(tag) {
      Ok(RafTags::RawImageFullSize)
      | Ok(RafTags::RawImageCropTopLeft)
      | Ok(RafTags::RawImageCroppedSize)
      | Ok(RafTags::RawImageAspectRatio)
      | Ok(RafTags::WB_GRGBLevels) => {
        let n = len / size_of::<u16>();
        let entry = Entry {
          tag,
          value: Value::Short((0..n).map(|_| stream.read_u16::<BigEndian>()).collect::<std::io::Result<Vec<_>>>()?),
          embedded: None,
        };
        entries.insert(tag, entry);
      }
      Ok(RafTags::FujiLayout) | Ok(RafTags::XTransLayout) => {
        let n = len / size_of::<u8>();
        let entry = Entry {
          tag,
          value: Value::Byte((0..n).map(|_| stream.read_u8()).collect::<std::io::Result<Vec<_>>>()?),
          embedded: None,
        };
        entries.insert(tag, entry);
      }
      // This one is in other byte-order...
      Ok(RafTags::RAFData) => {
        let n = len / size_of::<u32>();
        let entry = Entry {
          tag,
          value: Value::Long((0..n).map(|_| stream.read_u32::<LittleEndian>()).collect::<std::io::Result<Vec<_>>>()?),
          embedded: None,
        };
        entries.insert(tag, entry);
      }
      // Skip other tags
      _ => {
        stream.seek(SeekFrom::Current(len as i64))?;
      }
    }
  }
  Ok(IFD {
    entries,
    endian: Endian::Big,
    offset: 0,
    base: offset as u32,
    corr: 0,
    next_ifd: 0,
    sub: Default::default(),
    chain: Default::default(),
  })
}

/// RAF format contains multiple TIFF and TIFF-like structures.
/// This creates a IFD with all other IFDs found collected as SubIFDs.
fn parse_raf(stream: &mut (impl Read + Seek)) -> Result<IFD> {
  const RAF_TIFF1_PTR_OFFSET: u64 = 84;
  const RAF_TIFF2_PTR_OFFSET: u64 = 100;
  const RAF_TAGS_PTR_OFFSET: u64 = 92;
  //const RAF_BLOCK_PTR_OFFSET2: u64 = 120; TODO: ?!?
  log::debug!("parse RAF");
  stream.seek(SeekFrom::Start(RAF_TIFF1_PTR_OFFSET))?;
  let offset = stream.read_u32::<BigEndian>()?;

  // Main IFD
  let mut main = IFD::new_root(stream, offset + 12)?;

  //main.dump::<TiffCommonTag>(10).iter().for_each(|line| eprintln!("MAIN: {}", line));

  // There is a second TIFF structure, the pointer is stored at offset 100.
  // If it is not a valid TIFF structure, the pointer itself is the RAF offset.
  stream.seek(SeekFrom::Start(RAF_TIFF2_PTR_OFFSET))?;
  let ioffset = stream.read_u32::<BigEndian>()?;

  match IFD::new_root_with_correction(stream, 0, ioffset, 0, 10, &[FujiIFD::FujiIFD.into()]) {
    Ok(val) => {
      log::debug!("Found valid FujiIFD (0xF000)");
      //val.dump::<FujiIFD>(10).iter().for_each(|line| eprintln!("FujiIFD: {}", line));
      main.sub.insert(FujiIFD::FujiIFD as u16, vec![val]);
    }
    Err(_) => {
      // We fake an FujiIFD to pass the StripOffsets
      log::debug!("Unable to find FujiIFD (0xF000), let's fake it");
      let mut entries = BTreeMap::<u16, Entry>::new();
      entries.insert(
        FujiIFD::StripOffsets as u16,
        Entry {
          tag: FujiIFD::StripOffsets as u16,
          value: Value::Long(vec![ioffset]), // The ioffset is absolute to the file start.
          embedded: Some(RAF_TIFF2_PTR_OFFSET as u32),
        },
      );
      let fake = IFD {
        offset: 0,
        base: 0, // For the faked IFD, the offsets are already absolute to the file start.
        corr: 0,
        next_ifd: 0,
        entries,
        endian: main.endian,
        sub: Default::default(),
        chain: Default::default(),
      };
      main.sub.insert(FujiIFD::FujiIFD as u16, vec![fake]);
    }
  }
  // And we maybe have a RAF data block, try to parse it.
  stream.seek(SeekFrom::Start(RAF_TAGS_PTR_OFFSET))?;
  let raf_offset = stream.read_u32::<BigEndian>()?;
  match parse_raf_format(stream, raf_offset) {
    Ok(val) => {
      //val.dump::<RafTags>(10).iter().for_each(|line| eprintln!("RAFTAGS: {}", line));
      main.sub.insert(RAF_TAG_VIRTUAL_RAF_DATA, vec![val]);
    }
    Err(_) => {
      log::debug!("RAF block pointer is not valid, ignoring");
    }
  }

  Ok(main)
}

impl<'a> RafDecoder<'a> {
  pub(super) fn header_metadata(&self) -> Result<RawMetadata> {
    let mut exif = Exif::new(&self.ifd)?;
    // Fuji RAF has all EXIF tags we need and there is no LensID or something
    // we can lookup. So this is an exception, we just pass the information.
    // TODO: better imeplement LensData::from_exif()?
    if let Some(ifd) = self.ifd.get_sub_ifd(TiffCommonTag::ExifIFDPointer) {
      exif.lens_make = ifd.get_entry(ExifTag::LensMake).and_then(|entry| entry.as_string().cloned());
      exif.lens_model = ifd.get_entry(ExifTag::LensModel).and_then(|entry| entry.as_string().cloned());
      exif.lens_spec = ifd.get_entry(ExifTag::LensSpecification).and_then(|entry| match &entry.value {
        Value::Rational(data) => Some([data[0], data[1], data[2], data[3]]),
        _ => None,
      });
    }
    let mdata = RawMetadata::new(&self.camera, exif);
    Ok(mdata)
  }

  pub fn new(file: &RawSource, rawloader: &'a RawLoader) -> Result<RafDecoder<'a>> {
    Self::from_reader(&mut file.reader(), rawloader)
  }

  pub(super) fn from_reader(reader: &mut (impl Read + Seek), rawloader: &'a RawLoader) -> Result<Self> {
    let ifd = parse_raf(reader)?;
    let camera = rawloader.check_supported(&ifd)?;
    // Rawtonic patch (from rawler 0.8.0): compressed RAFs of some bodies
    // (X-T2, X-Pro2, X-E3, X-T20) have a different active area.
    let camera_compressed = rawloader.check_supported_with_mode(&ifd, "compressed").ok();
    let makernotes = if let Some(exif) = ifd.find_first_ifd_with_tag(ExifTag::MakerNotes) {
      exif.parse_makernote(reader, OffsetMode::Absolute, &[])?
    } else {
      None
    }
    .ok_or("File has not makernotes")?;
    //makernotes.dump::<RafMakernotes>(10).iter().for_each(|line| eprintln!("MKND: {}", line));
    Ok(RafDecoder {
      ifd,
      makernotes,
      rawloader,
      camera,
      camera_compressed,
    })
  }
}

impl<'a> Decoder for RafDecoder<'a> {
  fn raw_image(&self, file: &RawSource, _params: &RawDecodeParams, dummy: bool) -> Result<RawImage> {
    let rotated_layout = self.camera.find_hint("fuji_rotation") || self.camera.find_hint("fuji_rotation_alt");

    let raw = self.ifd.find_first_ifd_with_tag(FujiIFD::StripOffsets).ok_or("No StripOffsets found")?;
    let (width, height) = if raw.has_entry(FujiIFD::RawImageFullWidth) {
      (
        fetch_tiff_tag!(raw, FujiIFD::RawImageFullWidth).force_usize(0),
        fetch_tiff_tag!(raw, FujiIFD::RawImageFullHeight).force_usize(0),
      )
    } else {
      let raf = &self
        .ifd
        .sub_ifds()
        .get(&RAF_TAG_VIRTUAL_RAF_DATA)
        .and_then(|ifds| ifds.get(0))
        .ok_or("No RAF data IFD found")?;
      let sizes = fetch_tiff_tag!(raf, TiffCommonTag::ImageWidth);
      (sizes.force_usize(1), sizes.force_usize(0))
    };

    let bps = match raw.get_entry(TiffCommonTag::RafBitsPerSample) {
      Some(val) => val.force_u32(0) as usize,
      None => 16,
    };

    // Rotation is only used for SuperCCD sensors, so we handle X-Trans CFA only here.
    // Some cameras like X-T20 uses different CFA when compression is enabled, so we
    // read the correct pattern from metadata.
    let corrected_cfa = if let Some(cfa) = self.get_xtrans_cfa()? {
      log::debug!(
        "Found X-Trans CFA pattern in metadata, use this instead of camera config file. Pattern is: {}",
        cfa
      );
      cfa
    } else {
      self.camera.cfa.clone()
    };

    // Strip offset is relative to IFD base
    let offset = raw.base as u64 + fetch_tiff_tag!(raw, FujiIFD::StripOffsets).force_u64(0);
    let src = if raw.has_entry(FujiIFD::StripByteCounts) {
      let strip_count = fetch_tiff_tag!(raw, FujiIFD::StripByteCounts).force_u64(0);
      // Rawtonic patch (CRD2): no strip copy for a dummy decode.
      file.subview_padded_for(offset, strip_count, dummy)?
    } else {
      // Some models like DBP don't have a byte count, so we read until EOF
      // Rawtonic patch (CRD2): no strip copy for a dummy decode.
      file.subview_until_eof_padded_for(offset, dummy)?
    };

    log::debug!("BPS: {}, width: {}, height: {}, offset: {}", bps, width, height, offset);

    // Rawtonic patch (from rawler 0.8.0): replaced by the `compressed` mode
    // for compressed data.
    let mut camera = self.camera.clone();

    let image = if self.camera.find_hint("double_width") {
      // Some fuji SuperCCD cameras include a second raw image next to the first one
      // that is identical but darker to the first. The two combined can produce
      // a higher dynamic range image. Right now we're ignoring it.
      decode_16le_skiplines(&src, width, height, dummy)?
    } else if self.camera.find_hint("jpeg32") {
      match bps {
        12 => decode_12be_msb32(&src, width, height, dummy)?,
        14 => decode_14be_msb32(&src, width, height, dummy)?,
        _ => return Err(RawlerError::unsupported(&self.camera, format!("RAF: Don't know how to decode bps {}", bps))),
      }
    } else if self.camera.clean_model == "DBP for GX680" {
      assert_eq!(bps, 16);
      dbp::decode_dbp(&src, width, height, dummy)?
    } else if src.len() < bps * width * height / 8 {
      if let Some(cam_compr) = self.camera_compressed.clone() {
        camera = cam_compr;
      }
      if !dummy {
        decompress_fuji(&src, width, height, bps, &corrected_cfa)?
      } else {
        alloc_image_plain!(width, height, dummy)
      }
    } else {
      match bps {
        12 => decode_12le(&src, width, height, dummy)?,
        14 => decode_14le_unpacked(&src, width, height, dummy)?,
        16 => {
          if self.ifd.endian == Endian::Little {
            decode_16le(&src, width, height, dummy)?
          } else {
            decode_16be(&src, width, height, dummy)?
          }
        }
        _ => {
          return Err(RawlerError::unsupported(&self.camera, format!("RAF: Don't know how to decode bps {}", bps)));
        }
      }
    };

    let blacklevel = self.get_blacklevel(&corrected_cfa)?;
    log::debug!("RAF Blacklevels: {:?}", blacklevel);

    // For now, we put the rotated data into DNG. Much better solution
    // would be to support staggered layouts, but this is not used much
    // and complicated to implement, because we need rectangular CFA patterns like 2x4.
    // The code path for staggered data is already implemented here, but remains unused.
    let rotate_for_dng = false;
    let cpp = 1;
    if rotated_layout {
      log::debug!("Apply Fuji image rotation");
      let rotated = if rotate_for_dng {
        if self.camera.find_hint("fuji_rotation") {
          fuji_raw_rotate(&image, dummy) // Only required for fuji_rotation
        } else {
          image
        }
      } else {
        // Rawtonic patch (PGRAF1): a dummy decode has no samples to turn and
        // `pixels()` asserts on its uninitialized image (SF14), so it passes
        // none; `rotate_image` then gives the frame in rotated dimensions,
        // which callers reading colour and frame from the metadata need.
        let samples: &[u16] = if dummy { &[] } else { image.pixels() };
        Self::rotate_image(samples, &self.camera, width, height, dummy)?
      };

      camera.cfa = corrected_cfa;
      let photometric = RawPhotometricInterpretation::Cfa(CFAConfig::new_from_camera(&camera));
      let mut image = RawImage::new(
        self.camera.clone(),
        rotated,
        cpp,
        normalize_wb(self.get_wb()?),
        photometric,
        blacklevel,
        None,
        dummy,
      )?;

      if rotate_for_dng {
        image.add_dng_tag(TiffCommonTag::CFARepeatPatternDim, [2, 4]);
        image.add_dng_tag(DngTag::CFALayout, 2_u16);
        image.add_dng_tag(TiffCommonTag::CFAPattern, &[0_u8, 1, 2, 1, 2, 1, 0, 1][..]);

        todo!();
        //image.add_dng_tag(DngTag::BlackLevel, image.blacklevel[0]);
        //image.add_dng_tag(DngTag::BlackLevelRepeatDim, [1_u16, 1_u16]);
      }

      // Reset crops because we have rotated the data.
      image.active_area = None;
      image.crop_area = None;
      Ok(image)
    } else {
      //ok_image(self.camera.clone(), width, height, cpp, self.get_wb()?, image.into_inner())

      camera.cfa = corrected_cfa;
      let whitelevel = if self.camera.whitelevel.is_none() {
        match bps {
          12 | 14 | 16 => {
            let max_value: u32 = (1_u32 << bps) - 1;
            Some(WhiteLevel::new(vec![max_value; cpp]))
          }
          _ => None,
        }
      } else {
        None
      };
      let photometric = RawPhotometricInterpretation::Cfa(CFAConfig::new_from_camera(&camera));
      let mut image = RawImage::new(camera, image, cpp, normalize_wb(self.get_wb()?), photometric, blacklevel, whitelevel, dummy)?;

      // Overwrite crop if available in metadata
      if let Some(crop) = self.get_crop()? {
        log::debug!("RAW file metadata contains crop info, overriding toml definitions: {:?}", crop);
        image.crop_area = Some(crop);
      }

      // Ideally, someone would expect that area is at bayer pattern
      // boundary. This is not the case, so we don't check this here.
      // if let Some(_area) = image.active_area.as_ref() {
      //   assert_eq!(area.d.w % image.cfa.width , 0);
      //   assert_eq!(area.d.h % image.cfa.height , 0);
      // }
      Ok(image)
    }
  }

  fn raw_metadata(&self, _file: &RawSource, _params: &RawDecodeParams) -> Result<RawMetadata> {
    self.header_metadata()
  }

  fn xpacket(&self, file: &RawSource, _params: &RawDecodeParams) -> Result<Option<Vec<u8>>> {
    let jpeg_buf = self.read_embedded_jpeg(file)?;
    let mut cur = Cursor::new(jpeg_buf);
    let jfif = Jfif::parse(&mut cur)?;
    match jfif.xpacket().cloned() {
      Some(xpacket) => {
        log::debug!("Found XPacket data in embedded JPEG preview");
        Ok(Some(xpacket))
      }
      None => {
        log::debug!("Found no XPacket data");
        Ok(None)
      }
    }
  }

  fn full_image(&self, file: &RawSource, params: &RawDecodeParams) -> Result<Option<DynamicImage>> {
    if params.image_index != 0 {
      return Ok(None);
    }
    let jpeg_buf = self.read_embedded_jpeg(file)?;
    let img = image::load_from_memory_with_format(jpeg_buf, image::ImageFormat::Jpeg)
      .map_err(|err| RawlerError::DecoderFailed(format!("Failed to read JPEG: {:?}", err)))?;
    Ok(Some(img))
  }

  fn format_dump(&self) -> FormatDump {
    todo!()
  }

  fn format_hint(&self) -> FormatHint {
    FormatHint::RAF
  }
}

impl<'a> RafDecoder<'a> {
  fn get_wb(&self) -> Result<[f32; 4]> {
    let raw = self.ifd.find_first_ifd_with_tag(FujiIFD::StripOffsets).ok_or("No StripOffsets found")?;
    match raw.get_entry(FujiIFD::WB_GRBLevels) {
      Some(levels) => Ok([levels.force_f32(1), levels.force_f32(0), levels.force_f32(0), levels.force_f32(2)]),
      None => {
        let raf = &self
          .ifd
          .sub_ifds()
          .get(&RAF_TAG_VIRTUAL_RAF_DATA)
          .and_then(|ifds| ifds.get(0))
          .ok_or("No RAF data IFD found")?;
        let levels = fetch_tiff_tag!(raf, TiffCommonTag::RafOldWB);
        let wb = [levels.force_f32(1), levels.force_f32(0), levels.force_f32(0), levels.force_f32(3)];
        // Rawtonic: Adobe reads the 2002-2003 bodies' levels (F700, S2Pro,
        // S5000, S7000) with red and blue 1.110 / 1.130 times lower, in
        // every scene (Adobe DNG Converter AsShotNeutral).
        if self.camera.find_hint("adobe_old_wb") {
          return Ok([wb[0] / 1.110, wb[1], wb[2], wb[3] / 1.130]);
        }
        Ok(wb)
      }
    }
  }

  fn get_blacklevel(&self, cfa: &CFA) -> Result<Option<BlackLevel>> {
    if let Some(fuji) = self.ifd.get_sub_ifd(FujiIFD::FujiIFD) {
      if let Some(Entry { value: Value::Long(black), .. }) = fuji.get_entry_recursive(FujiIFD::BlackLevel) {
        let levels: Vec<u16> = black.iter().copied().map(|v| v as u16).collect();
        return Ok(Some(BlackLevel::new(&levels, cfa.width, cfa.height, 1)));
      } else {
        log::debug!("Unable to find black level data");
      }
    }
    Ok(None)
  }

  /// Get crop from metadata
  /// Nearly all models have this parameter, except of FinePix HS10
  fn get_crop(&self) -> Result<Option<Rect>> {
    if let Some(raf) = &self.ifd.sub_ifds().get(&RAF_TAG_VIRTUAL_RAF_DATA).and_then(|ifds| ifds.get(0)) {
      let crops = raf.get_entry(RafTags::RawImageCropTopLeft);
      let size = raf.get_entry(RafTags::RawImageCroppedSize);
      if let (Some(crops), Some(size)) = (crops, size) {
        return Ok(Some(Rect::new(
          Point::new(crops.force_usize(1), crops.force_usize(0)),
          Dim2::new(size.force_usize(1), size.force_usize(0)),
        )));
      }
    }
    Ok(None)
  }

  /// Get the X-Trans CFA pattern
  /// This is encoded in RAF metadata block in XTransLayout.
  /// For unknown reason, the values are stored in reverse order and
  /// also falsely reported by exiftoool.
  fn get_xtrans_cfa(&self) -> Result<Option<CFA>> {
    Ok(
      if let Some(raf) = &self
        .ifd
        .sub_ifds()
        .get(&RAF_TAG_VIRTUAL_RAF_DATA)
        .and_then(|ifds| ifds.get(0).and_then(|ifd| ifd.get_entry(RafTags::XTransLayout)))
      {
        match &raf.value {
          Value::Byte(data) => {
            let patname: String = data
              .iter()
              .rev()
              .map(|v| match v {
                0 => 'R',
                1 => 'G',
                2 => 'B',
                _ => 'X', // Unknown, let CFA::new() fail...
              })
              .collect();
            // Rawtonic patch (RWH1): an error for an unknown layout, not a panic.
            Some(CFA::try_new(&patname)?)
          }
          _ => {
            return Err("Invalid XTransLayout data type".into());
          }
        }
      } else {
        None
      },
    )
  }

  fn read_embedded_jpeg<'b>(&self, file: &'b RawSource) -> Result<&'b [u8]> {
    // The offset and len of JPEG preview is in the RAF structure
    let buf = file.subview(0, 84 + 8)?;
    let jpeg_off = BEu32(buf, 84) as u64;
    let jpeg_len = BEu32(buf, 84 + 4) as u64;
    log::debug!("JPEG off: {}, len: {}", jpeg_off, jpeg_len);
    Ok(file.subview(jpeg_off, jpeg_len)?)
  }

  // Rawtonic patch: validate SuperCCD rotation geometry before touching samples or allocating.
  fn rotate_image(src: &[u16], camera: &Camera, width: usize, height: usize, dummy: bool) -> Result<PixU16> {
    let [x, y, right, bottom] = camera
      .active_area
      .ok_or_else(|| RawlerError::DecoderFailed("no active_area for fuji_rotate".to_string()))?;
    let invalid_crop = || RawlerError::DecoderFailed("RAF rotation active area leaves no pixels inside the source image".to_string());
    let cropwidth = width
      .checked_sub(right)
      .and_then(|end| end.checked_sub(x))
      .filter(|&size| size > 0)
      .ok_or_else(invalid_crop)?;
    let cropheight = height
      .checked_sub(bottom)
      .and_then(|end| end.checked_sub(y))
      .filter(|&size| size > 0)
      .ok_or_else(invalid_crop)?;

    let alt = camera.find_hint("fuji_rotation_alt");
    let (full, halved) = if alt { (cropheight, cropwidth) } else { (cropwidth, cropheight) };
    // With an odd halved extent, the alternate mapping underflows in the first
    // row, while the normal mapping writes past the output in the last row.
    if !halved.is_multiple_of(2) {
      return Err(RawlerError::DecoderFailed(
        "RAF rotation requires an even cropped extent on the halved axis".to_string(),
      ));
    }
    let invalid_output = || RawlerError::DecoderFailed("RAF rotated dimensions exceed the image size limit".to_string());
    let rotatedwidth = full.checked_add(halved / 2).ok_or_else(invalid_output)?;
    let rotatedheight = rotatedwidth.checked_sub(1).ok_or_else(invalid_output)?;
    // Match alloc_image_plain!'s limits, but return a decoder error for bad input.
    if rotatedwidth > 50_000 || rotatedheight > 50_000 || rotatedwidth.checked_mul(rotatedheight).is_none_or(|size| size > 500_000_000) {
      return Err(invalid_output());
    }
    if !dummy {
      // Only require the samples through the last cropped column on the last
      // cropped row. The unused right and bottom margins may be absent.
      let last_row = height - bottom - 1;
      let end = last_row.checked_mul(width).and_then(|offset| offset.checked_add(width - right));
      if end.is_none_or(|end| end > src.len()) {
        return Err(RawlerError::DecoderFailed(
          "RAF rotation source buffer is too short for the active area".to_string(),
        ));
      }
    }

    let mut out = alloc_image_plain!(rotatedwidth, rotatedheight, dummy);
    if !dummy {
      for row in 0..cropheight {
        let start = (row + y) * width + x;
        let inb = &src[start..start + cropwidth];
        for (col, &sample) in inb.iter().enumerate() {
          let (out_row, out_col) = if alt {
            (rotatedwidth - (cropheight + 1 - row + (col >> 1)), ((col + 1) >> 1) + row)
          } else {
            (cropwidth - 1 - col + (row >> 1), ((row + 1) >> 1) + col)
          };
          out[out_row * rotatedwidth + out_col] = sample;
        }
      }
    }
    Ok(out)
  }
}

fn normalize_wb(raw_wb: [f32; 4]) -> [f32; 4] {
  log::debug!("RAF raw wb: {:?}", raw_wb);
  // We never have more then RGB colors so far (no RGBE etc.)
  // So we combine G1 and G2 to get RGB wb.
  let div = raw_wb[1];
  let mut norm = raw_wb;
  norm.iter_mut().for_each(|v| {
    if v.is_normal() {
      *v /= div
    }
  });
  [norm[0], (norm[1] + norm[2]) / 2.0, norm[3], f32::NAN]
}

crate::tags::tiff_tag_enum!(RafMakernotes);
crate::tags::tiff_tag_enum!(FujiIFD);
crate::tags::tiff_tag_enum!(RafTags);

/// Specific RAF Makernotes tags.
/// These are only related to the Makernote IFD.
#[derive(Debug, Copy, Clone, PartialEq, enumn::N)]
#[repr(u16)]
#[allow(non_camel_case_types)]
pub enum RafMakernotes {
  Version = 0x0000,
  InternalSerialNumber = 0x0010,
  Quality = 0x1000,
  Sharpness = 0x1001,
  WhiteBalance = 0x1002,
  Saturation = 0x1003,
  Contrast = 0x1004,
  ColorTemperature = 0x1005,
  Contrast2 = 0x1006,
  WhiteBalanceFineTune = 0x100a,
  NoiseReduction = 0x100b,
  NoiseReduction2 = 0x100e,
  FujiFlashMode = 0x1010,
  FlashExposureComp = 0x1011,
  Macro = 0x1020,
  FocusMode = 0x1021,
  AFMode = 0x1022,
  FocusPixel = 0x1023,
  PrioritySettings = 0x102b,
  FocusSettings = 0x102d,
  AFCSettings = 0x102e,
  SlowSync = 0x1030,
  PictureMode = 0x1031,
  ExposureCount = 0x1032,
  EXRAuto = 0x1033,
  EXRMode = 0x1034,
  ShadowTone = 0x1040,
  HighlightTone = 0x1041,
  DigitalZoom = 0x1044,
  LensModulationOptimizer = 0x1045,
  GrainEffect = 0x1047,
  ColorChromeEffect = 0x1048,
  BWAdjustment = 0x1049,
  CropMode = 0x104d,
  ColorChromeFXBlue = 0x104e,
  ShutterType = 0x1050,
  AutoBracketing = 0x1100,
  SequenceNumber = 0x1101,
  DriveSettings = 0x1103,
  PixelShiftShots = 0x1105,
  PixelShiftOffset = 0x1106,
  PanoramaAngle = 0x1153,
  PanoramaDirection = 0x1154,
  AdvancedFilter = 0x1201,
  ColorMode = 0x1210,
  BlurWarning = 0x1300,
  FocusWarning = 0x1301,
  ExposureWarning = 0x1302,
  GEImageSize = 0x1304,
  DynamicRange = 0x1400,
  FilmMode = 0x1401,
  DynamicRangeSetting = 0x1402,
  DevelopmentDynamicRange = 0x1403,
  MinFocalLength = 0x1404,
  MaxFocalLength = 0x1405,
  MaxApertureAtMinFocal = 0x1406,
  MaxApertureAtMaxFocal = 0x1407,
  AutoDynamicRange = 0x140b,
  ImageStabilization = 0x1422,
  SceneRecognition = 0x1425,
  Rating = 0x1431,
  ImageGeneration = 0x1436,
  ImageCount = 0x1438,
  DRangePriority = 0x1443,
  DRangePriorityAuto = 0x1444,
  DRangePriorityFixed = 0x1445,
  FlickerReduction = 0x1446,
  VideoRecordingMode = 0x3803,
  PeripheralLighting = 0x3804,
  VideoCompression = 0x3806,
  FrameRate = 0x3820,
  FrameWidth = 0x3821,
  FrameHeight = 0x3822,
  FullHDHighSpeedRec = 0x3824,
  FaceElementSelected = 0x4005,
  FacesDetected = 0x4100,
  FacePositions = 0x4103,
  NumFaceElements = 0x4200,
  FaceElementTypes = 0x4201,
  FaceElementPositions = 0x4203,
  FaceRecInfo = 0x4282,
  FileSource = 0x8000,
  OrderNumber = 0x8002,
  FrameNumber = 0x8003,
  Parallax = 0xb211,
}

/// These are only related to the additional FujiIFD in RAF files
#[derive(Debug, Copy, Clone, PartialEq, enumn::N)]
#[repr(u16)]
#[allow(non_camel_case_types)]
pub enum FujiIFD {
  FujiIFD = 0xf000,
  RawImageFullWidth = 0xf001,
  RawImageFullHeight = 0xf002,
  BitsPerSample = 0xf003,
  StripOffsets = 0xf007,
  StripByteCounts = 0xf008,
  BlackLevel = 0xf00a,
  GeometricDistortionParams = 0xf00b,
  WB_GRBLevelsStandard = 0xf00c,
  WB_GRBLevelsAuto = 0xf00d,
  WB_GRBLevels = 0xf00e,
  ChromaticAberrationParams = 0xf00f,
  VignettingParams = 0xf010,
}

/// These are only related to the additional RAF-tags in RAF files
#[derive(Debug, Copy, Clone, PartialEq, enumn::N)]
#[repr(u16)]
#[allow(non_camel_case_types)]
pub enum RafTags {
  RawImageFullSize = 0x0100,
  RawImageCropTopLeft = 0x0110,
  RawImageCroppedSize = 0x0111,
  RawImageAspectRatio = 0x0115,
  RawImageSize = 0x0121,
  FujiLayout = 0x0130,
  XTransLayout = 0x0131,
  WB_GRGBLevels = 0x2ff0,
  RelativeExposure = 0x9200,
  RawExposureBias = 0x9650,
  RAFData = 0xc000,
}

pub fn fuji_raw_rotate(img: &PixU16, dummy: bool) -> PixU16 {
  let mut out = alloc_image!(img.height, img.width, dummy);
  for row in 0..img.height {
    for col in 0..img.width {
      //*x.at_mut(row, col) = out[flip_index(row, col)];
      //*x.at_mut(row, col) = out[(width - 1 - col) * height + (height - 1 - row)];
      //*out.at_mut(img.width - 1 - col, img.height - 1 - row) = *img.at(row, col); //   out[row * width + col];
      *out.at_mut(col, row) = *img.at(row, col); //   out[row * width + col];
    }
  }
  out
}

/// Rawtonic patch: camera entries taken from rawler 0.8.0 (RAWTONIC_PATCHES.md).
#[cfg(test)]
mod rawtonic_tests {
  use super::{Camera, FujiIFD, RafDecoder, RawlerError};
  use crate::bits::Endian;
  use crate::decoders::{Decoder, RawDecodeParams};
  use crate::formats::tiff::{Entry, IFD, Value};
  use crate::rawsource::RawSource;
  use std::collections::BTreeMap;
  use std::sync::Arc;

  #[test]
  fn fuji_rotation_rejects_invalid_geometry_and_short_buffers() {
    for hint in ["fuji_rotation", "fuji_rotation_alt"] {
      let camera = Camera {
        active_area: Some([1, 1, 1, 1]),
        hints: vec![hint.into()],
        ..Camera::default()
      };
      for dummy in [false, true] {
        for (width, height) in [(0, 4), (4, 0), (1, 4), (4, 1), (2, 4), (4, 2)] {
          assert!(
            matches!(
              RafDecoder::rotate_image(&[], &camera, width, height, dummy),
              Err(RawlerError::DecoderFailed(msg)) if msg.contains("active area")
            ),
            "{hint}: {width}x{height}, dummy={dummy}"
          );
        }
        let odd = if hint == "fuji_rotation_alt" { (5, 4) } else { (4, 5) };
        assert!(matches!(
          RafDecoder::rotate_image(&[], &camera, odd.0, odd.1, dummy),
          Err(RawlerError::DecoderFailed(msg)) if msg.contains("even cropped extent")
        ));
        assert!(matches!(
          RafDecoder::rotate_image(&[], &camera, 50_002, 50_002, dummy),
          Err(RawlerError::DecoderFailed(msg)) if msg.contains("image size limit")
        ));
        assert!(matches!(
          RafDecoder::rotate_image(&[], &camera, 20_002, 20_002, dummy),
          Err(RawlerError::DecoderFailed(msg)) if msg.contains("image size limit")
        ));
      }
      assert!(matches!(
        RafDecoder::rotate_image(&[0; 10], &camera, 4, 4, false),
        Err(RawlerError::DecoderFailed(msg)) if msg.contains("source buffer is too short")
      ));
    }
  }

  #[test]
  fn fuji_rotation_preserves_pixels_and_dummy_dimensions() {
    let src: Vec<u16> = (0..11).collect();
    for (hint, expected) in [("fuji_rotation", [0, 6, 10, 5, 9, 0]), ("fuji_rotation_alt", [5, 6, 0, 0, 9, 10])] {
      let camera = Camera {
        active_area: Some([1, 1, 1, 1]),
        hints: vec![hint.into()],
        ..Camera::default()
      };
      let full = RafDecoder::rotate_image(&src, &camera, 4, 4, false).unwrap();
      assert_eq!((full.width, full.height), (3, 2));
      assert_eq!(full.pixels(), &expected);
      let dummy = RafDecoder::rotate_image(&[], &camera, 4, 4, true).unwrap();
      assert_eq!((dummy.width, dummy.height), (3, 2));
      assert!(!dummy.is_initialized());
    }
  }

  /// The four bodies whose compressed RAFs use their own active area, which
  /// `RafDecoder::raw_image` now selects.
  #[test]
  fn compressed_modes_have_their_own_active_area() {
    let cameras = crate::global_loader().get_cameras();
    for model in ["X-T2", "X-Pro2", "X-E3", "X-T20"] {
      let base = cameras.get(&("FUJIFILM".into(), model.into(), String::new())).expect("base mode");
      let compressed = cameras.get(&("FUJIFILM".into(), model.into(), "compressed".into())).expect("compressed mode");
      assert_eq!(compressed.active_area, Some([0, 5, 16, 1]), "{model}");
      assert_ne!(base.active_area, compressed.active_area, "{model}");
    }
  }

  #[test]
  fn canon_eos_c50_is_known() {
    let cameras = crate::global_loader().get_cameras();
    for mode in ["", "raw", "craw"] {
      let c50 = cameras.get(&("Canon".into(), "Canon EOS C50".into(), mode.into())).expect("EOS C50");
      assert_eq!(c50.clean_model, "EOS C50");
    }
  }

  fn ifd(entries: &[(u16, Value)]) -> IFD {
    let entries: BTreeMap<u16, Entry> = entries
      .iter()
      .map(|(tag, value)| {
        (
          *tag,
          Entry {
            tag: *tag,
            value: value.clone(),
            embedded: None,
          },
        )
      })
      .collect();
    IFD {
      offset: 0,
      base: 0,
      corr: 0,
      next_ifd: 0,
      entries,
      endian: Endian::Little,
      sub: Default::default(),
      chain: Default::default(),
    }
  }

  /// A decoder whose frame geometry is a `width` x `height` 16-bit strip
  /// (twice as wide in bytes, for the bodies that store a second image).
  fn decoder<'a>(loader: &'a crate::decoders::RawLoader, camera: crate::decoders::Camera, width: u32, height: u32) -> RafDecoder<'a> {
    let mut main = ifd(&[]);
    main.sub.insert(
      FujiIFD::FujiIFD as u16,
      vec![ifd(&[
        (FujiIFD::StripOffsets as u16, Value::Long(vec![0])),
        (FujiIFD::StripByteCounts as u16, Value::Long(vec![width * height * 4])),
        (FujiIFD::RawImageFullWidth as u16, Value::Long(vec![width])),
        (FujiIFD::RawImageFullHeight as u16, Value::Long(vec![height])),
        (FujiIFD::WB_GRBLevels as u16, Value::Long(vec![1024, 1900, 1500, 1024])),
      ])],
    );
    RafDecoder {
      rawloader: loader,
      ifd: main,
      makernotes: ifd(&[]),
      camera,
      camera_compressed: None,
    }
  }

  #[test]
  fn raf_black_level_follows_camera_override_or_file_tag() {
    let loader = crate::global_loader();
    let file = RawSource::new_from_shared_vec(Arc::new(vec![0_u8; 192 * 64 * 4]));
    for (model, expected) in [("X-T10", vec![1024.0]), ("X-T2", vec![1028.0; 36])] {
      let camera = loader.get_cameras()[&("FUJIFILM".into(), model.into(), String::new())].clone();
      let mut decoder = decoder(loader, camera, 192, 64);
      let tag = FujiIFD::BlackLevel as u16;
      decoder.ifd.sub.get_mut(&(FujiIFD::FujiIFD as u16)).unwrap()[0].entries.insert(
        tag,
        Entry {
          tag,
          value: Value::Long(vec![1028; 36]),
          embedded: None,
        },
      );
      let image = decoder.raw_image(&file, &RawDecodeParams::default(), false).unwrap();
      assert_eq!(image.blacklevel.as_vec(), expected, "{model}");
    }
  }

  /// A dummy decode (frame geometry only, no samples) of a rotated SuperCCD
  /// RAF gives the frame and white balance a full decode gives, and never
  /// panics (PGRAF1). SF14 (PR #1465) made it an `Err` to avoid the
  /// `debug_assert!` in `PixU16::pixels()` on the uninitialized dummy image;
  /// the callers that read colour and frame from the metadata alone
  /// (`image_color_details`, the white-balance edits) then lost the photo
  /// and the photo gate failed on a FinePix E550 white-balance edit by up to
  /// +23.5 dE00. The dummy decode now passes no samples to `rotate_image`.
  ///
  /// The rotated bodies are taken from the camera database rather than one
  /// model. The private fixtures with real frames are not committed, so this
  /// builds the frame geometry (an IFD with a small 16-bit strip around each
  /// body's active area) by hand: it covers the frame and colour a dummy
  /// decode reports against the full decode of the same data, not the sample
  /// layout of a real rotated file.
  #[test]
  fn a_dummy_decode_of_a_rotated_raf_matches_the_full_frame() {
    let loader = crate::global_loader();
    let params = RawDecodeParams::default();

    // Every body the camera database gives a rotated layout, not one sample.
    let rotated: Vec<_> = loader
      .get_cameras()
      .iter()
      .filter(|(_, cam)| cam.find_hint("fuji_rotation") || cam.find_hint("fuji_rotation_alt"))
      .map(|(key, cam)| (key.clone(), cam.clone()))
      .collect();
    // Both layout kinds, the body SF14 came from and the one the gate
    // failed on are in the set.
    for model in ["FinePixS2Pro", "FinePix E550"] {
      assert!(rotated.iter().any(|(key, _)| key.1 == model), "no {model} in the rotation set");
    }
    for hint in ["fuji_rotation", "fuji_rotation_alt"] {
      assert!(rotated.iter().any(|(_, cam)| cam.find_hint(hint)), "no body with {hint}");
    }
    assert!(rotated.len() > 5, "expected more than a handful of rotated bodies, got {}", rotated.len());
    let mut compared = 0;
    for (key, camera) in rotated {
      let area = camera.active_area.expect("a rotated body needs its active area");
      let (width, height) = ((area[0] + area[2] + 64) as u32, (area[1] + area[3] + 48) as u32);
      let file = RawSource::new_from_shared_vec(Arc::new(vec![0_u8; (width * height * 4) as usize]));
      let dummy = decoder(loader, camera.clone(), width, height)
        .raw_image(&file, &params, true)
        .unwrap_or_else(|err| panic!("dummy decode of {} {}: {err}", key.0, key.1));
      let full = decoder(loader, camera, width, height)
        .raw_image(&file, &params, false)
        .unwrap_or_else(|err| panic!("full decode of {} {}: {err}", key.0, key.1));
      assert_eq!((dummy.width, dummy.height), (full.width, full.height), "{} {}", key.0, key.1);
      assert_ne!(
        (dummy.width, dummy.height),
        (width as usize, height as usize),
        "{} {}: not rotated",
        key.0,
        key.1
      );
      assert_eq!(format!("{:?}", dummy.wb_coeffs), format!("{:?}", full.wb_coeffs), "{} {}", key.0, key.1);
      assert_eq!(dummy.active_area, full.active_area, "{} {}", key.0, key.1);
      assert_eq!(dummy.crop_area, full.crop_area, "{} {}", key.0, key.1);
      compared += 1;
    }
    assert!(compared > 5);

    // An unrotated body keeps its frame.
    let xt2 = loader
      .get_cameras()
      .get(&("FUJIFILM".into(), "X-T2".into(), String::new()))
      .expect("X-T2")
      .clone();
    assert!(!xt2.find_hint("fuji_rotation") && !xt2.find_hint("fuji_rotation_alt"));
    let file = RawSource::new_from_shared_vec(Arc::new(vec![0_u8; 64 * 64 * 4]));
    let xt2_image = decoder(loader, xt2, 64, 64)
      .raw_image(&file, &params, true)
      .expect("a dummy decode of an unrotated body must still succeed");
    assert_eq!((xt2_image.width, xt2_image.height), (64, 64));
  }

  #[test]
  fn fujifilm_x_a20_is_known() {
    let cameras = crate::global_loader().get_cameras();
    let a10 = cameras.get(&("FUJIFILM".into(), "X-A10".into(), "".into())).expect("X-A10");
    let a20 = cameras.get(&("FUJIFILM".into(), "X-A20".into(), "".into())).expect("X-A20");
    assert_eq!(a20.clean_model, "X-A20");
    // A copy of the X-A10 as in dnglab c731331 (not measured on an X-A20).
    assert_eq!(a20.whitelevel, a10.whitelevel);
    assert_eq!(a20.whitelevel, Some(vec![4096]));
    assert!(a20.find_hint("jpeg32"));
    assert_eq!(a20.cfa, a10.cfa);
    assert_eq!(a20.color_matrix, a10.color_matrix);
  }
}
