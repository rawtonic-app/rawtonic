use std::cmp;
use std::io::Cursor;

use image::DynamicImage;
use log::debug;

use crate::RawImage;
use crate::RawLoader;
use crate::RawlerError;
use crate::Result;
use crate::alloc_image;
use crate::alloc_image_ok;
use crate::bits::*;
use crate::decoders::decode_threaded;
use crate::decoders::decode_threaded_multiline;
use crate::decompressors::ljpeg::LjpegDecompressor;
use crate::exif::Exif;
use crate::formats::tiff::Entry;
use crate::formats::tiff::GenericTiffReader;
use crate::formats::tiff::IFD;
use crate::formats::tiff::Value;
use crate::formats::tiff::ifd::OffsetMode;
use crate::formats::tiff::reader::TiffReader;
use crate::imgop::Dim2;
use crate::imgop::Point;
use crate::imgop::Rect;
use crate::imgop::yuv::interpolate_yuv;
use crate::imgop::yuv::ycbcr_to_rgb;
use crate::lens::LensDescription;
use crate::lens::LensResolver;
use crate::packed::decode_12le;
use crate::packed::decode_14be_unpacked;
use crate::packed::decode_16be;
use crate::packed::decode_16le;
use crate::pixarray::PixU16;
use crate::pumps::BitPump;
use crate::pumps::BitPumpLSB;
use crate::pumps::BitPumpMSB;
use crate::rawimage::BlackLevel;
use crate::rawimage::CFAConfig;
use crate::rawimage::RawPhotometricInterpretation;
use crate::rawimage::WhiteLevel;
use crate::rawsource::RawSource;
use crate::tags::ExifTag;
use crate::tags::TiffCommonTag;

use super::Camera;
use super::Decoder;
use super::FormatHint;
use super::RawDecodeParams;
use super::RawMetadata;
use super::ok_cfa_image;

const SONY_E_MOUNT: &str = "e-mount";
const SONY_A_MOUNT: &str = "a-mount";

#[derive(Debug, Clone)]
pub struct ArwDecoder<'a> {
  #[allow(unused)]
  rawloader: &'a RawLoader,
  tiff: GenericTiffReader,
  makernote: IFD,
  camera: Camera,
}

impl<'a> ArwDecoder<'a> {
  pub fn new(file: &RawSource, tiff: GenericTiffReader, rawloader: &'a RawLoader) -> Result<ArwDecoder<'a>> {
    let camera = rawloader.check_supported(tiff.root_ifd())?;

    let makernote = if let Some(exif) = tiff.find_first_ifd_with_tag(ExifTag::MakerNotes) {
      exif.parse_makernote(&mut file.reader(), OffsetMode::Absolute, &[])?
    } else {
      log::warn!("ARW makernote not found");
      None
    }
    .ok_or("File has not makernotes")?;

    //makernote.dump::<ExifTag>(0).iter().for_each(|line| eprintln!("DUMP: {}", line));

    Ok(ArwDecoder {
      tiff,
      rawloader,
      makernote,
      camera,
    })
  }
}

impl<'a> Decoder for ArwDecoder<'a> {
  fn raw_image(&self, file: &RawSource, _params: &RawDecodeParams, dummy: bool) -> Result<RawImage> {
    let data = self.tiff.find_ifds_with_tag(TiffCommonTag::StripOffsets);
    if data.is_empty() {
      if self.camera.model == "DSLR-A100" {
        return self.image_a100(file, dummy);
      } else {
        // try decoding as SRF
        return self.image_srf(file, dummy);
      }
    }
    let raw = data[0];
    let width = fetch_tiff_tag!(raw, TiffCommonTag::ImageWidth).force_usize(0);
    let mut height = fetch_tiff_tag!(raw, TiffCommonTag::ImageLength).force_usize(0);
    let offset = fetch_tiff_tag!(raw, TiffCommonTag::StripOffsets).force_usize(0);
    let count = fetch_tiff_tag!(raw, TiffCommonTag::StripByteCounts).force_usize(0);
    let compression = fetch_tiff_tag!(raw, TiffCommonTag::Compression).force_u32(0);
    let bps = if let Some(forced_bps) = &self.camera.bps {
      *forced_bps
    } else {
      fetch_tiff_tag!(raw, TiffCommonTag::BitsPerSample).force_usize(0)
    };

    let params = self.get_params(file)?;
    debug!("Params: {:?}", params);

    //assert!(params.blacklevel.is_some());
    //assert!(params.whitelevel.is_some()); // DSC-R1 is SR2 format and has no whitelevel

    let mut white = params.whitelevel.map(|x| x[0]);
    let mut black = params.blacklevel;

    let src = file.subview_until_eof(offset as u64)?;
    let mut cpp = 1;

    let mut image = match compression {
      1 => {
        if self.camera.model == "DSC-R1" {
          decode_14be_unpacked(src, width, height, dummy)?
        } else {
          decode_16le(src, width, height, dummy)?
        }
      }
      7 => {
        cpp = fetch_tiff_tag!(raw, TiffCommonTag::SamplesPerPixel).force_usize(0);
        // Starting with A-1, image is compressed in tiles with LJPEG92.
        // Data is RGGB for bayer readout and YCbCr for reduced resolution files.
        ArwDecoder::decode_ljpeg(&self.camera, file, raw, dummy)?
      }
      32767 => {
        if (width * height * bps) != count * 8 {
          height += 8;
          // Rawtonic patch: ARW1 decodes to 12 bits, but the SR2 levels of
          // these bodies (DSLR-A200 to A390) are on the 14-bit scale (white
          // 15360), which rendered them two stops dark; Adobe DNG Converter
          // writes white 4095 for them.
          if white.is_some_and(|white| white > 4095) {
            white = Some(4095);
          }
          ArwDecoder::decode_arw1(src, width, height, dummy)?
        } else {
          match bps {
            8 => {
              let curve = ArwDecoder::get_curve(raw)?;
              ArwDecoder::decode_arw2(src, width, height, &curve, dummy)?
            }
            12 => {
              /*
                Some cameras like the A700 have an uncompressed mode where the output is 12bit and
                does not require any curve. For these all we need to do is set 12bit black and white
                points instead of the 14bit ones of the normal compressed 8bit -> 10bit -> 14bit mode.

                We set these 12bit points by shifting down the 14bit points. It might make sense to
                have a separate camera mode instead but since the values seem good we don't bother.
              */
              white = white.map(|x| x >> 2);
              black = black.map(|mut x| {
                x.iter_mut().for_each(|x| *x >>= 2);
                x
              });
              decode_12le(src, width, height, dummy)?
            }
            _ => return Err(RawlerError::DecoderFailed(format!("ARW2: Don't know how to decode images with {} bps", bps))),
          }
        }
      }
      // Rawtonic patch: ARW 6 "Compressed RAW 2" (ILCE-7M5 Compressed /
      // Compressed HQ), ported from LibRaw; levels as Adobe DNG Converter
      // writes them for these files.
      32766 => {
        let strip = src.get(..count).unwrap_or(src);
        black = Some([crate::decompressors::sony_arw6::SONY_ARW6_BLACK; 4]);
        white = Some(crate::decompressors::sony_arw6::SONY_ARW6_WHITE);
        if dummy {
          PixU16::new_uninit(width, height)
        } else {
          crate::decompressors::sony_arw6::decode_sony_arw6(strip, width, height).map_err(RawlerError::DecoderFailed)?
        }
      }
      _ => return Err(RawlerError::DecoderFailed(format!("ARW: Don't know how to decode type {}", compression))),
    };

    // Rawtonic patch: the SR2 white level is a nominal 15360 (3840 for
    // 12-bit data) on every body, but the sensor data reach full scale;
    // Adobe DNG Converter writes 16300-16383 (4095), so the nominal value
    // rendered every Sony file 0.09 EV brighter than Camera Raw (204
    // raw.pixls.us files, 2026-10-05).
    white = white.map(|white| match white {
      15360 => 16383,
      3840 => 4095,
      other => other,
    });

    // Rawtonic patch (SYCC1, SONYMS1): the YCbCr raws hold white-balanced
    // RGB; turn them back into camera RGB so the SR2 multipliers stay the
    // as-shot white balance. The gains in the samples are those of tag 0x7039,
    // which can differ from the as-shot multipliers; without the tag they are
    // taken to be the as-shot ones. Without levels or multipliers the data
    // stay balanced and the white balance is unity, as before.
    let mut wb = params.wb;
    if cpp == 3 {
      let black_yuv = black.map(|black| black[0].saturating_mul(2));
      let baked = raw
        .get_entry(ExifTag::SonyBakedWhiteBalance)
        .and_then(|entry| baked_white_balance(&entry.value))
        .unwrap_or([wb[0], wb[1], wb[2]]);
      match black_yuv
        .zip(white)
        .and_then(|(black, white)| ycbcr_camera_rgb_scale(wb, baked, black, white).map(|scale| (black, scale)))
      {
        Some((black, (gains, scaled_white))) => {
          if !dummy {
            unbalance_rgb(&mut image.data, gains, black);
          }
          white = Some(scaled_white);
        }
        None => wb = [1.0, 1.0, 1.0, f32::NAN],
      }
    }

    let blacklevel = black.map(|black| match cpp {
      1 => BlackLevel::new(&black, self.camera.cfa.width, self.camera.cfa.height, cpp),
      // For YUV data, the blacklevel needs to be multiplicated by 2
      3 => BlackLevel::new(&[black[0] * 2, black[0] * 2, black[0] * 2], 1, 1, cpp),
      _ => panic!("Unsupported cpp == {}", cpp),
    });
    let whitelevel = white.map(|white| WhiteLevel(vec![white as u32; cpp]));

    let photometric = match cpp {
      1 => RawPhotometricInterpretation::Cfa(CFAConfig::new_from_camera(&self.camera)),
      3 => RawPhotometricInterpretation::LinearRaw,
      // Rawtonic patch (RWH1): an error, not a panic.
      _ => return Err(RawlerError::DecoderFailed(format!("ARW: {} samples per pixel", cpp))),
    };

    let mut img = RawImage::new(self.camera.clone(), image, cpp, wb, photometric, blacklevel, whitelevel, dummy)?;

    if let Some(raw_image_size) = self.get_raw_image_size(raw)? {
      log::debug!("Found SONYRAWIMAGESIZE tag, using as active_area");
      img.active_area = Some(raw_image_size);
    } else {
      img.active_area = self.camera.active_area.map(|area| Rect::new_with_borders(Dim2::new(width, height), &area));
    }
    img.crop_area = Rect::from_tiff(raw).or_else(|| self.camera.crop_area.map(|area| Rect::new_with_borders(Dim2::new(width, height), &area)));

    log::debug!("raw dim: {}x{}", width, height);
    log::debug!("crop_area: {:?}", img.crop_area);
    log::debug!("active_area: {:?}", img.active_area);
    Ok(img)
  }

  /// Return the embedded JPEG preview
  /// Exiftool docs says there is a tag 0x2002 including the image, but this tag
  /// exists in none of the samples?! Instead, we can use the JPEG thumbnail
  /// tags which exists for most samples.
  fn full_image(&self, file: &RawSource, params: &RawDecodeParams) -> Result<Option<DynamicImage>> {
    if params.image_index != 0 {
      return Ok(None);
    }
    let root = self.tiff.root_ifd();
    if let Some(preview_off) = root.get_entry(ExifTag::JPEGInterchangeFormat) {
      if let Some(preview_len) = root.get_entry(ExifTag::JPEGInterchangeFormatLength) {
        let buf = file.subview(preview_off.force_u64(0), preview_len.force_u64(0))?;
        let img = image::load_from_memory_with_format(buf, image::ImageFormat::Jpeg)
          .map_err(|err| RawlerError::DecoderFailed(format!("Failed to read JPEG image: {:?}", err)))?;
        return Ok(Some(img));
      }
    }
    Ok(None)
  }

  fn format_dump(&self) -> crate::analyze::FormatDump {
    todo!()
  }

  fn raw_metadata(&self, _file: &RawSource, _params: &RawDecodeParams) -> Result<RawMetadata> {
    let mut exif = Exif::new(self.tiff.root_ifd())?;
    exif.extend_from_ifd(self.get_exif()?)?; // TODO: is this required?
    let mdata = RawMetadata::new_with_lens(&self.camera, exif, self.get_lens_description()?.cloned());
    Ok(mdata)
  }

  fn format_hint(&self) -> FormatHint {
    FormatHint::ARW
  }
}

impl<'a> ArwDecoder<'a> {
  fn get_exif(&self) -> Result<&IFD> {
    self
      .tiff
      .find_first_ifd_with_tag(ExifTag::MakerNotes)
      .ok_or_else(|| "EXIF IFD not found".into())
  }

  /// Get lens description by analyzing TIFF tags and makernotes
  fn get_lens_description(&self) -> Result<Option<&'static LensDescription>> {
    // Try tag 0x9416
    if let Some(Entry {
      value: Value::Undefined(params),
      ..
    }) = self.makernote.get_entry(ArwMakernoteTag::Tag_9416)
    {
      let dechiphered_9416 = sony_tag9cxx_decipher(params);
      let lens_id = LEu16(&dechiphered_9416, 0x004b);
      debug!("Lens Id tag: {}", lens_id);

      let resolver = LensResolver::new()
        .with_camera(&self.camera)
        .with_lens_id((lens_id as u32, 0))
        .with_mounts(&[SONY_E_MOUNT.into(), SONY_A_MOUNT.into()]);
      return Ok(resolver.resolve());
    }

    // Try tag 0x9050
    if let Some(Entry {
      value: Value::Undefined(params),
      ..
    }) = self.makernote.get_entry(ArwMakernoteTag::Tag_9050)
    {
      if params.len() >= 263 + 2 {
        let dechiphered_9050 = sony_tag9cxx_decipher(params);
        let lens_id = LEu16(&dechiphered_9050, 263);
        debug!("Lens Id tag: {}", lens_id);

        let resolver = LensResolver::new()
          .with_camera(&self.camera)
          .with_lens_id((lens_id as u32, 0))
          .with_mounts(&[SONY_E_MOUNT.into(), SONY_A_MOUNT.into()]);
        return Ok(resolver.resolve());
      }
    }

    // Try tag 0x940C
    if let Some(Entry {
      value: Value::Undefined(params),
      ..
    }) = self.makernote.get_entry(ArwMakernoteTag::Tag_940C)
    {
      let dechiphered_940c = sony_tag9cxx_decipher(params);
      let lens_id = LEu16(&dechiphered_940c, 9);
      debug!("Lens Id tag: {}", lens_id);

      let resolver = LensResolver::new()
        .with_camera(&self.camera)
        .with_lens_id((lens_id as u32, 0))
        .with_mounts(&[SONY_E_MOUNT.into(), SONY_A_MOUNT.into()]);
      return Ok(resolver.resolve());
    }
    Ok(None)
  }

  fn image_a100(&self, file: &RawSource, dummy: bool) -> Result<RawImage> {
    // We've caught the elusive A100 in the wild, a transitional format
    // between the simple sanity of the MRW custom format and the wordly
    // wonderfullness of the Tiff-based ARW format, let's shoot from the hip
    let data = self.tiff.find_ifds_with_tag(TiffCommonTag::SubIFDs);
    if data.is_empty() {
      return Err(RawlerError::DecoderFailed("ARW: Couldn't find the data IFD!".to_string()));
    }
    let raw = data[0];
    let width = 3880;
    let height = 2608;
    let offset = fetch_tiff_tag!(raw, TiffCommonTag::SubIFDs).force_usize(0);

    let src = file.subview_until_eof(offset as u64)?;
    let image = ArwDecoder::decode_arw1(src, width, height, dummy)?;

    // Get the WB the MRW way
    // DNGPrivateTag contains 4 bytes forming a LE u32 offset value.
    let priv_offset = {
      let entry = fetch_tiff_tag!(self.tiff, TiffCommonTag::DNGPrivateArea);
      assert_eq!(entry.value_type(), 0x1);
      LEu32(entry.get_data(), 0)
    };
    let buf = file.subview_until_eof(priv_offset as u64)?;
    if BEu32(buf, 0) != 0x4D5249 {
      // MRI
      return Err(format!("Invalid DNGPRIVATEDATA tag: 0x{:X}, expected 0x4D5249 ", BEu32(buf, 0)).into());
    }
    let mut currpos: usize = 8;
    let mut wb_coeffs: [f32; 4] = [1.0, 1.0, 1.0, f32::NAN];
    // At most we read 20 bytes from currpos so check we don't step outside that
    while currpos + 20 < buf.len() {
      let tag: u32 = BEu32(buf, currpos);
      let len: usize = LEu32(buf, currpos + 4) as usize;
      if tag == 0x574247 {
        // WBG
        wb_coeffs[0] = LEu16(buf, currpos + 12) as f32;
        wb_coeffs[1] = LEu16(buf, currpos + 14) as f32;
        wb_coeffs[2] = LEu16(buf, currpos + 14) as f32;
        wb_coeffs[3] = LEu16(buf, currpos + 18) as f32;
        break;
      }
      currpos += len + 8;
    }

    let cpp = 1;
    ok_cfa_image(self.camera.clone(), cpp, normalize_wb(wb_coeffs), image, dummy)
  }

  fn image_srf(&self, file: &RawSource, dummy: bool) -> Result<RawImage> {
    let data = self.tiff.find_ifds_with_tag(TiffCommonTag::ImageWidth);
    if data.is_empty() {
      return Err(RawlerError::DecoderFailed("ARW: Couldn't find the data IFD!".to_string()));
    }
    let raw = data[0];

    let width = fetch_tiff_tag!(raw, TiffCommonTag::ImageWidth).force_usize(0);
    let height = fetch_tiff_tag!(raw, TiffCommonTag::ImageLength).force_usize(0);

    let image = if dummy {
      PixU16::new_uninit(width, height)
    } else {
      let buffer = file.as_vec()?;
      let len = width * height * 2;

      // Constants taken from dcraw
      let off: usize = 862144;
      let key_off: usize = 200896;
      let head_off: usize = 164600;

      // Replicate the dcraw contortions to get the "decryption" key
      let offset = (buffer[key_off] as usize) * 4;
      let first_key = BEu32(&buffer, key_off + offset);
      let head = ArwDecoder::sony_decrypt(&buffer, head_off, 40, first_key)?;
      let second_key = LEu32(&head, 22);

      // "Decrypt" the whole image buffer
      let image_data = ArwDecoder::sony_decrypt(&buffer, off, len, second_key)?;
      decode_16be(&image_data, width, height, dummy)?
    };
    let cpp = 1;
    ok_cfa_image(self.camera.clone(), cpp, [f32::NAN, f32::NAN, f32::NAN, f32::NAN], image, dummy)
  }

  pub(crate) fn decode_arw1(buf: &[u8], width: usize, height: usize, dummy: bool) -> Result<PixU16> {
    // Rawtonic patch (RWH1; dnglab 10815d22): size checked, the sum wraps
    // (release builds wrapped before, so valid files decode the same) and
    // data that ends early is an error.
    crate::packed::check_image("ARW1", width, height)?;
    let mut out = alloc_image_ok!(width, height, dummy);
    let mut pump = BitPumpMSB::new(buf);

    let mut sum: i32 = 0;
    for x in 0..width {
      let col = width - 1 - x;
      let mut row = 0;
      while row <= height {
        if row == height {
          row = 1;
        }

        let mut len: u32 = 4 - pump.get_bits(2);
        if len == 3 && pump.get_bits(1) != 0 {
          len = 0;
        } else if len == 4 {
          let zeros = pump.peek_bits(13).leading_zeros() - 19;
          len += zeros;
          pump.get_bits(cmp::min(13, zeros + 1));
        }
        let diff: i32 = pump.get_ibits(len);
        sum = sum.wrapping_add(diff);
        if len > 0 && (diff & (1 << (len - 1))) == 0 {
          sum = sum.wrapping_sub((1 << len) - 1);
        }
        out[row * width + col] = sum as u16;
        row += 2
      }
      if pump.overrun() {
        return Err(RawlerError::DecoderFailed("ARW1: compressed data ends early".to_string()));
      }
    }
    Ok(out)
  }

  pub(crate) fn decode_arw2(buf: &[u8], width: usize, height: usize, curve: &LookupTable, dummy: bool) -> Result<PixU16> {
    // Rawtonic patch (RWH1; dnglab ece9d380): every row starts inside the
    // data; `max - min` wraps as release builds did before.
    crate::packed::check_rows("ARW2", buf, width, height, width, dummy)?;
    Ok(decode_threaded(
      width,
      height,
      dummy,
      &(|out: &mut [u16], row| {
        let mut pump = BitPumpLSB::new(&buf[(row * width)..]);

        let mut random = pump.peek_bits(16);
        for out in out.chunks_exact_mut(32) {
          // Process 32 pixels at a time in interleaved fashion
          for j in 0..2 {
            let max = pump.get_bits(11);
            let min = pump.get_bits(11);
            let delta = max.wrapping_sub(min);
            // Calculate the size of the data shift needed by how large the delta is
            // A delta with 11 bits requires a shift of 4, 10 bits of 3, etc
            let delta_shift: u32 = cmp::max(0, (32 - (delta.leading_zeros() as i32)) - 7) as u32;
            let imax = pump.get_bits(4) as usize;
            let imin = pump.get_bits(4) as usize;

            for i in 0..16 {
              let val = if i == imax {
                max
              } else if i == imin {
                min
              } else {
                cmp::min(0x7ff, (pump.get_bits(7) << delta_shift) + min)
              };
              out[j + (i * 2)] = curve.dither((val << 1) as u16, &mut random);
            }
          }
        }
      }),
    ))
  }

  /// Some newer cameras like Alpha-1 uses LJPEG compression, but in an awkward way.
  /// The image is split into 512x512 tiles with cpp = 1, but the LJPEG stream is
  /// compressed as 256x256 with cpp = 4. So the total of bytes matches, but the dimension
  /// is wrong. Actually, the LJPEG stream is two lines packed into a single line each
  /// decompressed line has the bayer pattern: RGGBRGGBRGGB...
  /// So we need to decompress first, then unpack the bayer pattern from one line
  /// into two lines.
  /// For resolution-reduced files (cpp=3), pixels are encoded in YCbCr color space.
  pub(crate) fn decode_ljpeg(camera: &Camera, file: &RawSource, raw: &IFD, dummy: bool) -> Result<PixU16> {
    let offsets = raw.get_entry(TiffCommonTag::TileOffsets).ok_or("Unable to find TileOffsets")?;
    let width = fetch_tiff_tag!(raw, TiffCommonTag::ImageWidth).force_usize(0);
    let height = fetch_tiff_tag!(raw, TiffCommonTag::ImageLength).force_usize(0);
    let twidth = fetch_tiff_tag!(raw, TiffCommonTag::TileWidth).force_usize(0);
    let tlength = fetch_tiff_tag!(raw, TiffCommonTag::TileLength).force_usize(0);
    let cpp = fetch_tiff_tag!(raw, TiffCommonTag::SamplesPerPixel).force_usize(0);
    // Rawtonic patch (RWH1; dnglab 844a22e2, 9e427333): checked tile
    // geometry and offsets, tile copies clipped to the strip.
    if width == 0 || height == 0 {
      return Err(RawlerError::DecoderFailed(format!("ARW LJPEG: invalid image size {}x{}", width, height)));
    }
    // The tiles are decoded into buffers of 512x512 pixels
    if twidth != 512 || tlength != 512 {
      return Err(RawlerError::unsupported(camera, format!("ARW LJPEG: tiles of {}x{} pixels", twidth, tlength)));
    }
    let coltiles = width.div_ceil(twidth);
    let rowtiles = height.div_ceil(tlength);

    log::debug!("Sony ARW LJPEG raw: width: {}, height: {}, cpp: {}", width, height, cpp);
    log::debug!("LJPEG tile parameters: width: {}, length: {}, cpp: {}", twidth, tlength, cpp);

    if coltiles.checked_mul(rowtiles) != Some(offsets.count() as usize) {
      return Err(RawlerError::unsupported(
        camera,
        format!("ARW LJPEG: trying to decode {} tiles from {} offsets", coltiles * rowtiles, offsets.count()),
      ));
    }
    // Rawtonic patch (CRD2): borrowed, not a copy of the whole file.
    let buffer = file.buf();

    if cpp == 3 {
      let mut image = decode_threaded_multiline(
        width * cpp,
        height,
        tlength,
        dummy,
        &(|strip: &mut [u16], row| {
          let row = row / tlength;
          for col in 0..coltiles {
            log::debug!("Decode tile: row({}), col({})", row, col);
            let offset = offsets.force_usize(row * coltiles + col);
            let src = buffer
              .get(offset..)
              .ok_or_else(|| format!("ARW LJPEG: offset {offset} of tile ({row},{col}) is behind EOF"))?;
            let decompressor =
              LjpegDecompressor::new(src).map_err(|err| format!("Creating LJPEG decompressor for ARW LJPEG tile ({row},{col}) failed: {err}"))?;
            let cpp = 3;
            let w = 512;
            let h = 512;
            let mut data = vec![0; h * w * cpp];

            decompressor.decode_sony(&mut data, 0, w * cpp, w * cpp, h, dummy)?;
            interpolate_yuv(decompressor.super_h(), decompressor.super_v(), w * cpp, h, &mut data);

            copy_tile(strip, width * cpp, col * twidth * cpp, &data, w * cpp);
          }
          Ok(())
        }),
      )?;
      // Convert YC'bC'r data to RGB.
      ycbcr_to_rgb(&mut image.data);
      Ok(image)
    } else if cpp == 1 {
      decode_threaded_multiline(
        width,
        height,
        tlength,
        dummy,
        &(|strip: &mut [u16], row| {
          let row = row / tlength;
          for col in 0..coltiles {
            let offset = offsets.force_usize(row * coltiles + col);
            let src = buffer
              .get(offset..)
              .ok_or_else(|| format!("ARW LJPEG: offset {offset} of tile ({row},{col}) is behind EOF"))?;
            let decompressor = LjpegDecompressor::new(src)?;
            let cpp = 4;
            let w = 256;
            let h = 256;
            let mut data = vec![0; h * w * cpp];

            decompressor.decode(&mut data, 0, w * cpp, w * cpp, h, dummy)?;

            copy_rggb_tile(strip, width, col * twidth, &data, w * cpp);
          }
          Ok(())
        }),
      )
      .map_err(RawlerError::DecoderFailed)
    } else {
      Err(RawlerError::unsupported(
        camera,
        format!("NRW files with LJPEG compression and unsupported cpp: {}", cpp),
      ))
    }
  }

  /// Rawtonic patch: the decrypted SR2SubIFD of a Sony ARW. Older bodies
  /// (NEX, early ILCE) store their lens correction parameters (0x7032
  /// vignetting, 0x7035 chromatic aberration, 0x7037 distortion) only here.
  pub fn sr2_subifd(file: &RawSource) -> Result<IFD> {
    let tiff = GenericTiffReader::new(&mut file.reader(), 0, 0, None, &[])?;
    let priv_offset = {
      let tag = fetch_tiff_tag!(tiff, TiffCommonTag::DNGPrivateArea).get_data();
      // Rawtonic patch (RWH1): a tag shorter than 4 bytes is an error.
      LEu32(
        if tag.len() >= 4 {
          tag
        } else {
          return Err(RawlerError::DecoderFailed("ARW: 32-bit tag too short".to_string()));
        },
        0,
      )
    };
    let priv_tiff = IFD::new(&mut file.reader(), priv_offset, 0, 0, Endian::Little, &[])?;
    let sony_offset = fetch_tiff_tag!(priv_tiff, TiffCommonTag::SonyOffset).force_u32(0);
    let sony_length = fetch_tiff_tag!(priv_tiff, TiffCommonTag::SonyLength).force_usize(0);
    let sony_key = {
      let tag = fetch_tiff_tag!(priv_tiff, TiffCommonTag::SonyKey).get_data();
      // Rawtonic patch (RWH1): a tag shorter than 4 bytes is an error.
      LEu32(
        if tag.len() >= 4 {
          tag
        } else {
          return Err(RawlerError::DecoderFailed("ARW: 32-bit tag too short".to_string()));
        },
        0,
      )
    };
    // Rawtonic patch (CRD2): borrowed, not a copy of the whole file.
    let buffer = file.buf();
    let decrypted_buf = ArwDecoder::sony_decrypt(&buffer, sony_offset as usize, sony_length, sony_key)?;
    Ok(IFD::new(&mut Cursor::new(decrypted_buf), 0, 0, -(sony_offset as i32), Endian::Little, &[])?)
  }

  /// Rawtonic: the decrypted SR2 sub-IFD from the "SR2 " block Adobe DNG
  /// Converter keeps in DNGPrivateData (byte order, original offset, then the
  /// SR2Private directory and data, with offsets into the original file).
  pub fn sr2_subifd_from_adobe_block(block: &[u8]) -> Result<IFD> {
    if block.len() < 8 {
      return Err(RawlerError::DecoderFailed("SR2 block too short".to_string()));
    }
    let endian = if &block[..2] == b"MM" { Endian::Big } else { Endian::Little };
    let original = u32::from_be_bytes([block[2], block[3], block[4], block[5]]) as usize;
    // Rebuild the original offsets: the block's data starts at `original`.
    let mut buffer = vec![0u8; original];
    buffer.extend_from_slice(&block[6..]);
    let private = IFD::new(&mut Cursor::new(&buffer), original as u32, 0, 0, endian, &[])?;
    let sony_offset = fetch_tiff_tag!(private, TiffCommonTag::SonyOffset).force_u32(0);
    let sony_length = fetch_tiff_tag!(private, TiffCommonTag::SonyLength).force_usize(0);
    let sony_key = {
      let tag = fetch_tiff_tag!(private, TiffCommonTag::SonyKey).get_data();
      // Rawtonic patch (RWH1): a tag shorter than 4 bytes is an error.
      LEu32(
        if tag.len() >= 4 {
          tag
        } else {
          return Err(RawlerError::DecoderFailed("ARW: 32-bit tag too short".to_string()));
        },
        0,
      )
    };
    // Adobe keeps the sub-IFD data shortened by the size of the SR2Private
    // directory in front of it; the stream decryption works on the part
    // that is there.
    if sony_offset as usize >= buffer.len() {
      return Err(RawlerError::DecoderFailed("SR2 data outside the block".to_string()));
    }
    let sony_length = sony_length.min(buffer.len() - sony_offset as usize) & !3;
    let decrypted_buf = ArwDecoder::sony_decrypt(&buffer, sony_offset as usize, sony_length, sony_key)?;
    Ok(IFD::new(&mut Cursor::new(decrypted_buf), 0, 0, -(sony_offset as i32), Endian::Little, &[])?)
  }

  fn get_params(&self, file: &RawSource) -> Result<ArwImageParams> {
    let priv_offset = {
      let tag = fetch_tiff_tag!(self.tiff, TiffCommonTag::DNGPrivateArea).get_data();
      // Rawtonic patch (RWH1): a tag shorter than 4 bytes is an error.
      LEu32(
        if tag.len() >= 4 {
          tag
        } else {
          return Err(RawlerError::DecoderFailed("ARW: 32-bit tag too short".to_string()));
        },
        0,
      )
    };
    let priv_tiff = IFD::new(&mut file.reader(), priv_offset, 0, 0, Endian::Little, &[])?;

    //priv_tiff.dump::<ExifTag>(0).iter().for_each(|line| println!("DUMPXX: {}", line));

    let sony_offset = fetch_tiff_tag!(priv_tiff, TiffCommonTag::SonyOffset).force_u32(0);
    let sony_length = fetch_tiff_tag!(priv_tiff, TiffCommonTag::SonyLength).force_usize(0);
    // This tag is of type UNDEFINED and contains a 32 bit value
    let sony_key = {
      let tag = fetch_tiff_tag!(priv_tiff, TiffCommonTag::SonyKey).get_data();
      // Rawtonic patch (RWH1): a tag shorter than 4 bytes is an error.
      LEu32(
        if tag.len() >= 4 {
          tag
        } else {
          return Err(RawlerError::DecoderFailed("ARW: 32-bit tag too short".to_string()));
        },
        0,
      )
    };
    // Rawtonic patch (CRD2): borrowed, not a copy of the whole file.
    let buffer = file.buf();
    let decrypted_buf = ArwDecoder::sony_decrypt(&buffer, sony_offset as usize, sony_length, sony_key)?;

    let decrypted_tiff = IFD::new(&mut Cursor::new(decrypted_buf), 0, 0, -(sony_offset as i32), Endian::Little, &[])?;

    let wb = self.get_wb(&decrypted_tiff)?;

    let blacklevel = self.get_blacklevel(&decrypted_tiff);
    let whitelevel = self.get_whitelevel(&decrypted_tiff);

    Ok(ArwImageParams { wb, blacklevel, whitelevel })
  }

  fn get_blacklevel(&self, sr2: &IFD) -> Option<[u16; 4]> {
    if let Some(entry) = sr2.get_entry(SR2SubIFD::BlackLevel2) {
      if entry.count() == 4 {
        return Some([entry.force_u16(0), entry.force_u16(1), entry.force_u16(2), entry.force_u16(3)]);
      } else {
        return Some([entry.force_u16(0), entry.force_u16(0), entry.force_u16(0), entry.force_u16(0)]);
      }
    }
    if let Some(entry) = sr2.get_entry(SR2SubIFD::BlackLevel1) {
      if entry.count() == 4 {
        return Some([entry.force_u16(0), entry.force_u16(1), entry.force_u16(2), entry.force_u16(3)]);
      } else {
        return Some([entry.force_u16(0), entry.force_u16(0), entry.force_u16(0), entry.force_u16(0)]);
      }
    }
    None
  }

  fn get_whitelevel(&self, sr2: &IFD) -> Option<[u16; 4]> {
    if let Some(entry) = sr2.get_entry(SR2SubIFD::WhiteLevel) {
      if entry.count() == 4 {
        return Some([entry.force_u16(0), entry.force_u16(1), entry.force_u16(2), entry.force_u16(3)]);
      } else {
        return Some([entry.force_u16(0), entry.force_u16(0), entry.force_u16(0), entry.force_u16(0)]);
      }
    }
    None
  }

  fn get_wb(&self, sr2: &IFD) -> Result<[f32; 4]> {
    let grbg_levels = sr2.get_entry(SR2SubIFD::SonyGRBG);
    let rggb_levels = sr2.get_entry(SR2SubIFD::SonyRGGB);
    if let Some(levels) = grbg_levels {
      Ok(normalize_wb([
        levels.force_u32(1) as f32,
        levels.force_u32(0) as f32,
        levels.force_u32(3) as f32,
        levels.force_u32(2) as f32,
      ]))
    } else if let Some(levels) = rggb_levels {
      Ok(normalize_wb([
        levels.force_u32(0) as f32,
        levels.force_u32(1) as f32,
        levels.force_u32(2) as f32,
        levels.force_u32(3) as f32,
      ]))
    } else {
      Err(RawlerError::DecoderFailed("ARW: Couldn't find GRGB or RGGB levels".to_string()))
    }
  }

  fn get_curve(raw: &IFD) -> Result<LookupTable> {
    let centry = fetch_tiff_tag!(raw, TiffCommonTag::SonyCurve);
    let mut curve: [usize; 6] = [0, 0, 0, 0, 0, 4095];

    for i in 0..4 {
      curve[i + 1] = ((centry.force_u32(i) >> 2) & 0xfff) as usize;
    }

    Ok(Self::calculate_curve(curve))
  }

  pub(crate) fn calculate_curve(curve: [usize; 6]) -> LookupTable {
    let mut out = vec![0_u16; curve[5] + 1];
    for i in 0..5 {
      for j in (curve[i] + 1)..(curve[i + 1] + 1) {
        out[j] = out[j - 1] + (1 << i);
      }
    }

    LookupTable::new(&out)
  }

  pub(crate) fn sony_decrypt(buf: &[u8], offset: usize, length: usize, key: u32) -> crate::Result<Vec<u8>> {
    if buf.len() < offset + 4 * (length / 4) {
      return Err(RawlerError::DecoderFailed("sony_decrypt() failed: buffer to short".into()));
    }
    let mut pad: [u32; 128] = [0_u32; 128];
    let mut mkey = key;
    // Initialize the decryption pad from the key
    for p in 0..4 {
      mkey = mkey.wrapping_mul(48828125).wrapping_add(1);
      pad[p] = mkey;
    }
    pad[3] = (pad[3] << 1) | ((pad[0] ^ pad[2]) >> 31);
    for p in 4..127 {
      pad[p] = ((pad[p - 4] ^ pad[p - 2]) << 1) | ((pad[p - 3] ^ pad[p - 1]) >> 31);
    }
    for p in 0..127 {
      pad[p] = u32::from_be(pad[p]);
    }

    let mut out = Vec::with_capacity(length + 4);
    //for i in 0..(length / 4 + 1) {
    for i in 0..(length / 4) {
      let p = i + 127;
      pad[p & 127] = pad[(p + 1) & 127] ^ pad[(p + 1 + 64) & 127];
      let output = LEu32(buf, offset + i * 4) ^ pad[p & 127];
      out.push(((output >> 0) & 0xff) as u8);
      out.push(((output >> 8) & 0xff) as u8);
      out.push(((output >> 16) & 0xff) as u8);
      out.push(((output >> 24) & 0xff) as u8);
    }
    Ok(out)
  }

  fn get_raw_image_size(&self, raw_ifd: &IFD) -> Result<Option<Rect>> {
    if let Some(entry) = raw_ifd.get_entry(ExifTag::SonyRawImageSize) {
      Ok(Some(Rect::new(Point::default(), Dim2::new(entry.force_usize(0), entry.force_usize(1)))))
    } else {
      Ok(None)
    }
  }
}

/// Rawtonic patch (RWH1), from dnglab 844a22e2: copy the lines of a decoded
/// tile of `tile_width` samples per line into the lines of `strip`, which
/// have `strip_width` samples, starting at sample `x`. The parts of the tile
/// outside of the strip are dropped.
fn copy_tile(strip: &mut [u16], strip_width: usize, x: usize, tile: &[u16], tile_width: usize) {
  for (dst, src) in strip.chunks_exact_mut(strip_width).zip(tile.chunks_exact(tile_width)) {
    if let Some(dst) = dst.get_mut(x..) {
      let len = dst.len().min(src.len());
      dst[..len].copy_from_slice(&src[..len]);
    }
  }
}

/// Rawtonic patch (RWH1), from dnglab 844a22e2: copy a decoded tile of RGGB
/// blocks, in lines of `tile_width` samples, into the lines of `strip`, which
/// have `width` pixels, starting at pixel `x`. Each line of the tile becomes
/// two lines of the strip, the first one is RGRG… and the second one GBGB….
/// The parts of the tile outside of the strip are dropped.
fn copy_rggb_tile(strip: &mut [u16], width: usize, x: usize, tile: &[u16], tile_width: usize) {
  for (lines, src) in strip.chunks_exact_mut(2 * width).zip(tile.chunks_exact(tile_width)) {
    let (upper, lower) = lines.split_at_mut(width);
    let (Some(upper), Some(lower)) = (upper.get_mut(x..), lower.get_mut(x..)) else {
      continue;
    };
    for ((upper, lower), block) in upper.chunks_mut(2).zip(lower.chunks_mut(2)).zip(src.as_chunks::<4>().0) {
      upper.iter_mut().zip(&block[..2]).for_each(|(dst, src)| *dst = *src);
      lower.iter_mut().zip(&block[2..]).for_each(|(dst, src)| *dst = *src);
    }
  }
}

/// Rawtonic patch (SYCC1): per-channel gains and the new white level that
/// turn the white-balanced RGB of a Sony YCbCr raw (the M and S raw sizes and
/// some crop modes of recent bodies: ILCE-9M3, ILCE-7M4, ILCE-7RM5,
/// ILCE-7CR, ...) back into camera RGB. The camera multiplies the samples by
/// `baked` (`baked_white_balance`) before the YCbCr encoding and stores the
/// as-shot multipliers `wb` in the SR2 data; dividing `baked` out lets `wb`
/// work as the as-shot white balance, as for the same body's Bayer files
/// (rawler used unity, so an ILCE-9M3 file read 3304 K / tint -192 where
/// Camera Raw reads 5300 K / +17). Every channel is scaled by
/// `gain / baked[c]`, `gain` the largest baked multiplier, and the white level
/// by `gain`, so no gain is below 1 and no code up to the white level merges
/// with its neighbour. Green keeps its brightness whatever the two balances
/// are, as in the same body's Bayer files. `gain` is capped so the white level
/// stays in 16 bits (about 4.2 at the 14-bit levels, against multipliers of
/// 1.2 to 3.2 in the files checked); past the cap the channels with the
/// largest multipliers are scaled down and lose that part of their
/// precision. Samples so far above the white level that they exceed 16 bits
/// after scaling saturate there. `None` if a level or multiplier is unusable.
fn ycbcr_camera_rgb_scale(wb: [f32; 4], baked: [f32; 3], black: u16, white: u16) -> Option<([f32; 3], u16)> {
  let wb = [wb[0], wb[1], wb[2]];
  if white <= black || wb.iter().chain(&baked).any(|m| !m.is_finite() || *m <= 0.0) {
    return None;
  }
  let range = (white - black) as f32;
  let headroom = (u16::MAX - black) as f32 / range;
  let gain = baked.iter().copied().fold(0.0f32, f32::max).min(headroom);
  let scaled_white = (black as f32 + range * gain).round().min(u16::MAX as f32) as u16;
  Some((baked.map(|m| gain / m), scaled_white))
}

/// Rawtonic patch (SONYMS1): the white balance gains a Sony camera multiplied
/// into the samples of a YCbCr raw, green at 1, from tag 0x7039 of the raw
/// IFD: three rationals, as-shot multiplier over gain in the samples. The two
/// differ by up to 7 % per channel in the files checked. `None` unless there
/// are three usable gains.
fn baked_white_balance(value: &Value) -> Option<[f32; 3]> {
  let Value::Rational(ratios) = value else {
    return None;
  };
  let [red, green, blue] = ratios.as_slice() else {
    return None;
  };
  if red.d == 0 || green.d == 0 || blue.d == 0 {
    return None;
  }
  Some([red.d as f32 / green.d as f32, 1.0, blue.d as f32 / green.d as f32])
}

/// Rawtonic patch (SYCC1): applies `ycbcr_camera_rgb_scale`'s gains to
/// three-colour samples above `black`.
fn unbalance_rgb(data: &mut [u16], gains: [f32; 3], black: u16) {
  use rayon::prelude::*;
  let black = black as f32;
  data.par_chunks_exact_mut(3).for_each(|pixel| {
    for (value, gain) in pixel.iter_mut().zip(gains) {
      *value = (black + (*value as f32 - black) * gain).round().clamp(0.0, u16::MAX as f32) as u16;
    }
  });
}

fn normalize_wb(raw_wb: [f32; 4]) -> [f32; 4] {
  debug!("ARW raw wb: {:?}", raw_wb);
  // We never have more then RGB colors so far (no RGBE etc.)
  // So we combine G1 and G2 to get RGB wb.
  let div = raw_wb[1]; // G1 should be 1024 and we use this as divisor
  let mut norm = raw_wb;
  norm.iter_mut().for_each(|v| {
    if v.is_normal() {
      *v /= div
    }
  });
  [norm[0], (norm[1] + norm[2]) / 2.0, norm[3], f32::NAN]
}

crate::tags::tiff_tag_enum!(ArwMakernoteTag);

/// Specific Makernotes tags.
/// These are only related to the Makernote IFD.
#[derive(Debug, Copy, Clone, PartialEq, enumn::N)]
#[repr(u16)]
#[allow(non_camel_case_types)]
pub enum ArwMakernoteTag {
  CameraInfo = 0x0010,
  Tag_940C = 0x940C,
  Tag_9050 = 0x9050,
  Tag_9405 = 0x9405,
  Tag_9416 = 0x9416, // replaces 0x9405 for the Sony ILCE-7SM3, from July 2020
}

/// Decipher/encipher Sony tag 0x2010, 0x900b, 0x9050 and 0x940x data
/// Extracted from exiftool, comment from PH:
/// This is a simple substitution cipher, so use a hardcoded translation table for speed.
/// The formula is: $c = ($b*$b*$b) % 249, where $c is the enciphered data byte
/// note that bytes with values 249-255 are not translated, and 0-1, 82-84,
/// 165-167 and 248 have the same enciphered value)
const fn sony_tag9cxx_decipher_table() -> [u8; 256] {
  let mut tbl = [0; 256];

  let mut i = 0;
  loop {
    if i >= 249 {
      tbl[i] = i as u8;
    } else {
      tbl[i * i * i % 249] = i as u8;
    }
    i += 1;
    if i >= tbl.len() {
      break;
    }
  }
  tbl
}

const SONY_TAG_940X_DECIPHER_TABLE: [u8; 256] = sony_tag9cxx_decipher_table();

fn sony_tag9cxx_decipher(data: &[u8]) -> Vec<u8> {
  let mut buf = Vec::from(data);
  buf.iter_mut().for_each(|v| *v = SONY_TAG_940X_DECIPHER_TABLE[*v as usize]);
  buf
}

#[derive(Debug)]
struct ArwImageParams {
  wb: [f32; 4],
  blacklevel: Option<[u16; 4]>,
  whitelevel: Option<[u16; 4]>,
}

crate::tags::tiff_tag_enum!(SR2SubIFD);

/// Specific Canon CR2 Makernotes tags.
/// These are only related to the Makernote IFD.
#[derive(Debug, Copy, Clone, PartialEq, enumn::N)]
#[repr(u16)]
#[allow(non_camel_case_types)]
pub enum SR2SubIFD {
  SonyGRBG = 0x7303,
  SonyRGGB = 0x7313,
  BlackLevel1 = 0x7300,
  BlackLevel2 = 0x7310,
  WhiteLevel = 0x787f,
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::formats::tiff::Rational;

  /// Rawtonic (SYCC1): ILCE-9M3 YCbCr raw levels and SR2 as-shot multipliers
  /// (2191 / 1024 / 1724, normalised as `normalize_wb` does).
  const WB: [f32; 4] = [2191.0 / 1024.0, 1.0, 1724.0 / 1024.0, f32::NAN];
  const AS_SHOT: [f32; 3] = [WB[0], WB[1], WB[2]];
  const BLACK: u16 = 1024;
  const WHITE: u16 = 16383;

  #[test]
  fn ycbcr_raw_becomes_camera_rgb_under_the_as_shot_multipliers() {
    let (gains, white) = ycbcr_camera_rgb_scale(WB, AS_SHOT, BLACK, WHITE).expect("usable levels");
    // Balanced grey, a balanced colour, black, a clipped white and a sample below black.
    let balanced: [[u16; 3]; 5] = [[5000, 5000, 5000], [9000, 4000, 2500], [BLACK; 3], [WHITE; 3], [1000, 1010, 1020]];
    let mut data: Vec<u16> = balanced.iter().flatten().copied().collect();
    unbalance_rgb(&mut data, gains, BLACK);
    let range = (white - BLACK) as f32;
    for (pixel, original) in data.chunks_exact(3).zip(balanced) {
      for c in 0..3 {
        // What the develop pipeline sees: (value - black) / (white - black) times the as-shot multiplier.
        let developed = (pixel[c] as f32 - BLACK as f32) / range * WB[c];
        let expected = (original[c] as f32 - BLACK as f32) / (WHITE - BLACK) as f32;
        assert!((developed - expected).abs() < 1e-4, "{original:?} channel {c}: {developed} != {expected}");
      }
    }
    // Camera RGB: grey is no longer equal in every channel, it follows 1 / multiplier.
    let grey = &data[..3];
    let ratio = |c: usize| (grey[c] - BLACK) as f32 / (grey[1] - BLACK) as f32;
    assert!((ratio(0) - 1.0 / WB[0]).abs() < 1e-3 && (ratio(2) - 1.0 / WB[2]).abs() < 1e-3, "{grey:?}");
    // No channel is scaled down: the largest multiplier's channel keeps its codes.
    assert!(gains.iter().all(|gain| *gain >= 1.0), "{gains:?}");
    assert_eq!(data[3], 9000);
  }

  #[test]
  fn ycbcr_white_level_stays_in_sixteen_bits() {
    let (gains, white) = ycbcr_camera_rgb_scale([1.0, 1.0, 9.0, f32::NAN], [1.0, 1.0, 9.0], BLACK, WHITE).expect("usable levels");
    assert_eq!(white, u16::MAX);
    // Past the cap the blue channel is scaled down: neighbouring codes may merge,
    // but every sample up to the white level still develops to its value within
    // half an output code.
    assert!(gains[2] < 1.0 && gains[0] > 1.0, "{gains:?}");
    let samples: Vec<u16> = (BLACK - 4..BLACK + 64).chain([5000, WHITE - 1, WHITE]).collect();
    let mut data: Vec<u16> = samples.iter().flat_map(|&v| [v; 3]).collect();
    unbalance_rgb(&mut data, gains, BLACK);
    let range = (white - BLACK) as f32;
    let multipliers = [1.0, 1.0, 9.0];
    for (pixel, &original) in data.chunks_exact(3).zip(&samples) {
      for c in 0..3 {
        let developed = (pixel[c] as f32 - BLACK as f32) / range * multipliers[c];
        let expected = (original as f32 - BLACK as f32) / (WHITE - BLACK) as f32;
        assert!(
          (developed - expected).abs() <= (0.5 / gains[c] + 0.01) / (WHITE - BLACK) as f32,
          "{original} channel {c}: {developed} != {expected}"
        );
      }
    }
    // The white level itself lands on the 16-bit maximum in the channels scaled up.
    assert_eq!(data[data.len() - 3], u16::MAX);
    // Above the white level those channels saturate: such samples read as clipped.
    let mut above = vec![WHITE + 1, WHITE + 1, WHITE + 1, 30000, 30000, 30000];
    unbalance_rgb(&mut above, gains, BLACK);
    assert_eq!([above[0], above[1], above[3], above[4]], [u16::MAX; 4]);
    assert!(above[2] < above[5] && above[5] < u16::MAX, "{above:?}");
  }

  #[test]
  fn ycbcr_without_usable_levels_or_multipliers_is_left_alone() {
    assert!(ycbcr_camera_rgb_scale([1.0, 1.0, f32::NAN, f32::NAN], AS_SHOT, BLACK, WHITE).is_none());
    assert!(ycbcr_camera_rgb_scale([0.0, 1.0, 1.5, f32::NAN], AS_SHOT, BLACK, WHITE).is_none());
    assert!(ycbcr_camera_rgb_scale(WB, AS_SHOT, WHITE, BLACK).is_none());
    assert!(ycbcr_camera_rgb_scale(WB, [0.0, 1.0, 1.0], BLACK, WHITE).is_none());
  }

  fn ratios(values: [(u32, u32); 3]) -> Value {
    Value::Rational(values.map(|(n, d)| Rational::new(n, d)).to_vec())
  }

  #[test]
  fn ycbcr_baked_gains_are_the_denominators_relative_to_green() {
    // An ILCE-9M3 file whose samples carry other gains than its as-shot 2191 / 1024 / 1724.
    let baked = baked_white_balance(&ratios([(2191, 2030), (1024, 1024), (1724, 1792)])).expect("three gains");
    assert_eq!(baked, [2030.0 / 1024.0, 1.0, 1792.0 / 1024.0]);
    let baked = baked_white_balance(&ratios([(1, 3000), (1, 1500), (1, 2250)])).expect("three gains");
    assert_eq!(baked, [2.0, 1.0, 1.5]);
    // Unusable: a zero gain, too few values, another type.
    assert!(baked_white_balance(&ratios([(2191, 2030), (1024, 0), (1724, 1792)])).is_none());
    assert!(baked_white_balance(&Value::Rational(vec![Rational::new(1, 1)])).is_none());
    assert!(baked_white_balance(&Value::Short(vec![2030, 1024, 1792])).is_none());
  }

  /// A little-endian IFD placed at file offset `at`: `(tag, type, count, data)`
  /// entries in tag order, data of more than four bytes behind the directory.
  fn ifd_bytes(at: usize, entries: &[(u16, u16, u32, Vec<u8>)]) -> Vec<u8> {
    let mut directory = (entries.len() as u16).to_le_bytes().to_vec();
    let mut values: Vec<u8> = Vec::new();
    let values_at = at + 2 + entries.len() * 12 + 4;
    for (tag, typ, count, data) in entries {
      directory.extend(tag.to_le_bytes());
      directory.extend(typ.to_le_bytes());
      directory.extend(count.to_le_bytes());
      if data.len() <= 4 {
        directory.extend(data);
        directory.resize(directory.len() + 4 - data.len(), 0);
      } else {
        directory.extend(((values_at + values.len()) as u32).to_le_bytes());
        values.extend(data);
      }
    }
    directory.extend(0u32.to_le_bytes());
    directory.extend(values);
    directory
  }

  fn long(tag: u16, value: u32) -> (u16, u16, u32, Vec<u8>) {
    (tag, 4, 1, value.to_le_bytes().to_vec())
  }

  fn shorts(tag: u16, values: [u16; 4]) -> (u16, u16, u32, Vec<u8>) {
    (tag, 3, 4, values.iter().flat_map(|v| v.to_le_bytes()).collect())
  }

  /// A synthetic YCbCr ARW with the ILCE-9M3 levels and as-shot multipliers of
  /// `WB`, and tag 0x7039 as given. No image data: decode it with `dummy`.
  fn ycbcr_arw(baked: Option<[(u32, u32); 3]>) -> Vec<u8> {
    const RAW_IFD: usize = 8;
    const PRIVATE_IFD: usize = 512;
    const SR2: usize = 640;
    const KEY: u32 = 0x1234_5678;
    let mut entries = vec![
      long(0x0100, 512),
      long(0x0101, 512),
      long(0x0102, 15),
      long(0x0103, 7),
      long(0x0111, SR2 as u32),
      long(0x0115, 3),
      long(0x0117, 0),
      long(0x0142, 512),
      long(0x0143, 512),
      long(0x0144, SR2 as u32),
    ];
    if let Some(ratios) = baked {
      let data: Vec<u8> = ratios.iter().flat_map(|(n, d)| [n.to_le_bytes(), d.to_le_bytes()].concat()).collect();
      entries.push((0x7039, 5, 3, data));
    }
    entries.push((0xC634, 1, 4, (PRIVATE_IFD as u32).to_le_bytes().to_vec()));

    let mut sr2 = ifd_bytes(
      SR2,
      &[shorts(0x7310, [512; 4]), shorts(0x7313, [2191, 1024, 1024, 1724]), shorts(0x787f, [15360; 4])],
    );
    sr2.resize(sr2.len().next_multiple_of(4), 0);
    // The stream cipher is its own inverse.
    let encrypted = ArwDecoder::sony_decrypt(&sr2, 0, sr2.len(), KEY).expect("encrypt");
    let private = ifd_bytes(
      PRIVATE_IFD,
      &[
        long(0x7200, SR2 as u32),
        long(0x7201, encrypted.len() as u32),
        (0x7221, 7, 4, KEY.to_le_bytes().to_vec()),
      ],
    );

    let mut file = b"II\x2a\x00\x08\x00\x00\x00".to_vec();
    file.extend(ifd_bytes(RAW_IFD, &entries));
    assert!(file.len() <= PRIVATE_IFD);
    file.resize(PRIVATE_IFD, 0);
    file.extend(private);
    file.resize(SR2, 0);
    file.extend(encrypted);
    file
  }

  #[test]
  fn ycbcr_raw_image_reads_tag_7039_and_falls_back_to_as_shot() {
    let loader = RawLoader::new();
    let decode = |baked| {
      let source = RawSource::new_from_slice(&ycbcr_arw(baked));
      let tiff = GenericTiffReader::new(&mut source.reader(), 0, 0, None, &[]).expect("tiff");
      let decoder = ArwDecoder {
        rawloader: &loader,
        makernote: tiff.root_ifd().clone(),
        camera: Camera::default(),
        tiff,
      };
      let image = decoder.raw_image(&source, &RawDecodeParams::default(), true).expect("raw image");
      assert_eq!(image.wb_coeffs[..3], AS_SHOT, "the as-shot white balance stays");
      image.whitelevel.0
    };
    // The white level is scaled by the largest gain taken to be in the samples.
    let range = (WHITE - BLACK) as f32;
    let white = |gain: f32| vec![(BLACK as f32 + range * gain).round() as u32; 3];
    assert_eq!(decode(Some([(2191, 2030), (1024, 1024), (1724, 1792)])), white(2030.0 / 1024.0));
    assert_eq!(decode(None), white(WB[0]));
    assert_eq!(decode(Some([(2191, 2030), (1024, 0), (1724, 1792)])), white(WB[0]));
  }

  #[test]
  fn ycbcr_samples_lose_the_baked_gains_not_the_as_shot_multipliers() {
    // A grey of the scene under the as-shot light: camera RGB is 1 / WB, the
    // samples hold that times the baked gains.
    let baked = [2030.0 / 1024.0, 1.0, 1792.0 / 1024.0];
    let (gains, white) = ycbcr_camera_rgb_scale(WB, baked, BLACK, WHITE).expect("usable levels");
    let mut data: Vec<u16> = (0..3).map(|c| (BLACK as f32 + 5000.0 * baked[c] / WB[c]).round() as u16).collect();
    unbalance_rgb(&mut data, gains, BLACK);
    let range = (white - BLACK) as f32;
    let developed: Vec<f32> = (0..3).map(|c| (data[c] as f32 - BLACK as f32) / range * WB[c]).collect();
    assert!(developed.iter().all(|v| (v / developed[1] - 1.0).abs() < 1e-3), "{developed:?}");
    // Green keeps the brightness it has in the samples.
    let green = 5000.0 / (WHITE - BLACK) as f32;
    assert!((developed[1] / green - 1.0).abs() < 1e-3, "{developed:?}");
  }
}
