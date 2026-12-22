# Rawtonic patches to rawler

Vendored from [CyberTimon/RapidRAW-DngLab](https://github.com/CyberTimon/RapidRAW-DngLab)
(RapidRAW's fork of [dnglab/dnglab](https://github.com/dnglab/dnglab)), commit
`934af4b213a12b95f77d69529627067056066294`, directory `rawler/`, on 2026-10-05.
License: LGPL-2.1 (`LICENSE`), Copyright Daniel Vogelbacher, Pedro Côrte-Real and
contributors (`AUTHORS`). The decision is recorded in
`docs/decisions/0007-vendored-rawler.md`.

Left out of the copy: `data/testdata/` (44 MB of sample checksums and reference
files for the upstream `samplecheck` feature), `benches/`, `fuzz/`. The
integration tests in `tests/` are gated behind `samplecheck` upstream and stay
inert; unit tests in `src/` run with `cargo test -p rawler`.

Every change to upstream code is marked `Rawtonic patch` in the source. Keep
this list current.

## Nikon High Efficiency

- `src/decoders/nef.rs` and `src/lib.rs`: report a typed unsupported-codec
  error for the existing HE and HE★ maker-note values. Check the length of
  the newer Nikon maker-note field before reading its compression mode.
  Identify the mode even if the camera is absent from the supported-camera
  table.

## Manifest

- `Cargo.toml`: removed the `[[bench]]` targets, the `criterion` and
  `serde_yaml` dev-dependencies (only used by the left-out benches and the
  `samplecheck` tests); added `[lints]` that allow upstream's clippy and
  unused-code warnings so Rawtonic's `-D warnings` gates only act on these
  patches. `rustfmt.toml` is upstream's (2-space, 160 columns), so
  `cargo fmt --all --check` leaves the vendored style alone.

## Formatting

- `cargo fmt -p rawler` with upstream's `rustfmt.toml` touched six files that
  upstream had left unformatted (`decoders/mod.rs`, `decompressors/packed.rs`,
  `imgop/develop.rs`, `imgop/sensor/bayer/superpixel.rs`,
  `imgop/sensor/xtrans/demosaic.rs`, `pixarray.rs`): whitespace and import
  order only, so `cargo fmt --all --check` passes.

## Decoder fixes

- `src/decoders/raf.rs`: reject invalid SuperCCD crop and rotation dimensions
  before allocating, and require only the source samples through the last
  cropped column on the last cropped row. Geometry-only decodes still take
  no samples. Synthetic tests cover both rotation layouts.

- `src/decompressors/ljpeg/mod.rs`, `src/decompressors/ljpeg/decompressors.rs`,
  `src/pumps.rs`: lossless JPEG restart intervals (DRI/RSTn markers, ITU T.81
  H.1.2.1). The predictors restart at every interval and the bit pump
  byte-aligns past the marker. Samsung Galaxy S22 Ultra / S23 / S23+ Expert
  RAW DNGs (linear, 3 components, one RST per row or per 16 rows) decoded to
  diagonal ramps before. Intervals that are not whole rows are refused with
  an error instead of producing garbage. Unit tests in `ljpeg/mod.rs`.
- `src/decoders/orf.rs`: the colour pattern is built from the selected camera
  mode. High-resolution ORFs of the E-M5 Mark II and PEN-F (`highres` mode,
  GRBG) rendered purple because the normal mode's RGGB was used.
- `src/formats/tiff/entry.rs`: TIFF type 13 (IFD) entries are read as 32-bit
  offsets like LONG. They were read as single unknown bytes, so the Parrot
  Bebop DNGs' SubIFDs (raw image) were lost ("Unsupported DNG compression").
  229 Fujifilm/Olympus/OM files that also carry type-13 entries export
  byte-identical. Unit test `rawtonic_tests` in the same file.
- `src/decoders/mod.rs`: a single uncompressed strip whose StripByteCounts is
  smaller than ImageWidth x ImageLength needs is read at full size when the
  file holds it. DJI/Hasselblad L2D-20c (Mavic 3) DNGs state 5280-sample rows
  but store 5376 (the strip ends exactly at the end of the file); they
  panicked before.
- `src/decoders/rw2/v4decompressor.rs` (`BitPumpPanasonic`): both bytes of a
  read are taken from the rotated 0x4000-byte block buffer, as LibRaw's
  `pana_data` reads them (two zero bytes past its end). In the split layout
  block byte 0x2008 is the block's first file byte; the pump read the file
  byte after 0x3fff instead (the next block's first), so the 14-pixel group
  crossing there decoded wrong: 0.010-0.026 % of samples, runs of four
  same-colour pixels off by 1-3840 codes. All 360 Panasonic/Leica v4 files of
  raw.pixls.us now equal LibRaw 0.22.2 on every sample (none did before); the
  other 1,541 decodable files decode byte-identically. Unit tests
  `rawtonic_tests` in the same file. No recipe version key (user decision
  2026-10-28): the fix applies to saved edits too, since the old samples were
  corrupt sensor data and not a look.

- `src/formats/bmff/mod.rs` (2026-11-15, EXT1 finding): `FileBox::parse` stopped with an EOF error when fewer than 8 bytes (less than a box header) followed the last box, so a CR3 with 2 appended bytes (card tools) failed with "No decoder found". Such trailing bytes are now ignored, as Camera Raw, LibRaw and exiftool do. A truncated file still fails: an `mdat` whose size runs past the end of the file is now an error (before, the parse ended silently). Unit test `trailing_bytes_tests`.

## Levels and white balance against Adobe DNG Converter (2026-10-05)

Checked on all 1,680 non-DNG raw.pixls.us files converted with Adobe DNG
Converter 18.7 (white/black levels from the DNG's raw IFD, AsShotNeutral):

- `src/decoders/arw.rs`: the SR2 white level is a nominal 15360 (3840 for
  12-bit data); Adobe writes 16300-16383 (4095), so every Sony file rendered
  0.09 EV bright. Mapped to full scale (203 of 204 Sony files now within
  0.01 EV). ARW1 bodies (DSLR-A200 to A390) decode to 12 bits but kept the
  14-bit white and rendered two stops dark: white 4095.
- `src/decoders/cr2.rs`, `src/decompressors/ljpeg/mod.rs` (`precision()`):
  ColorData levels are on the 14-bit scale also for the 12-bit EOS 1000D /
  Rebel XS / Kiss F (two stops dark): scaled to the LJPEG precision.
- `src/decoders/crw.rs`, `src/formats/ciff/mod.rs` (`ShotInfo`): the as-shot
  white balance preset comes from ShotInfo word 7 (LibRaw's parse_ciff). The
  camera's fixed `wb_offset` picked the Cloudy preset on the EOS 300D and a
  fixed preset on the PowerShot G3/G5/S45/S50; it is now only the fallback.
- `src/decoders/kdc.rs`: the KDC IFD (0xfe00) is parsed and its as-shot
  preset (0xfa0d) selects the RGB levels (0xfa25-0xfa2a); before, the Shade
  preset or garbage (60.6/15.7) was read on the EasyShare Z981/Z990/Z1015 and
  P712.
- `src/decoders/srw.rs`: black levels from the maker note (0xa028,
  decrypted with the EncryptionKey 0xa020 like ExifTool's Samsung::Crypt)
  instead of 0; equal to Adobe's BlackLevel on all 27 SRW files (NX1/NX500:
  128). 12-bit captures of bodies with a 14-bit white (NX500) scale it.
- `src/decoders/rw2.rs`: 12-bit captures of 14-bit bodies (S1R II) use white
  4095 instead of 16380; the pre-RW2 .RAW files (no RawDataOffset) get no +15
  black offset (Adobe: 0, data start at 1).
- `data/cameras/nikon/coolpix_p330.toml`: blackpoint 3210 (was 0).
- `data/cameras/olympus/e-m1x.toml`: colour pattern RGGB as in the file's
  CFAPattern (BGGR swapped red and blue).

- `src/decoders/dng.rs`: DNG 1.7 enhanced image data (NewSubFileType 16,
  e.g. Lightroom Denoise results stored beside the original CFA data) is
  preferred, as Camera Raw renders it; its missing default crop is taken
  from the main image (relative to the active area the enhanced image
  covers). A 7D Mark II Enhanced-NR DNG: luminance noise 4.47 → 1.12 (Camera
  Raw 0.90), frame 5472 × 3648 like Camera Raw.

- `src/decoders/nef.rs`, `data/cameras/nikon/d1.toml` (hint `prebalanced`):
  the D1 stores white-balanced data (Adobe: AsShotNeutral 1 1 1); its
  WB_RBLevels are no longer applied a second time (dE 10.9 → 0.9 to Camera
  Raw).
- `src/decoders/crw.rs`, `data/cameras/canon/{g5,g6,s45,s60,s70}.toml`
  (hint `nowb`): Adobe ignores the stored white balance of these bodies;
  the decoder reports none so the adapter uses Adobe's default white. The
  PowerShot Pro1 is not among them: Camera Raw uses its stored as-shot
  preset (ColorInfo1, key-mangled, preset slot from ShotInfo; params
  `wb_offset = 48`), dE 3.6 → 1.15 (the other five get 3-8 times worse).

- `src/decoders/tfr.rs`, `data/cameras/hasselblad/{h3d,h4d_50}.toml`
  (hints `signed15`, `file_matrix`): H4D backs with WhiteLevel 32767 store
  signed samples (the 60 MP back black-subtracted); offset by 514 like
  Adobe DNG Converter, black = file black + 514, white 32253 above it.
  H-series 3FR files reporting "Hasselblad H3D" use the IFD0 ColorMatrix1
  of the back. 60 MP H4D dE 16.7 → 1.0 to Camera Raw.
  Only black-subtracted data (BlackLevel 0, the 60 MP back) is signed
  (HSPK1, 2026-11-29): the H4D-50 (BlackLevel 256) stores unsigned samples
  whose highlights continue above 32767 to the clip at 65535; read as
  signed they wrapped to 0 and a bright sky beside its clip demosaiced to
  magenta/blue/red speckle. It keeps black 256 and white 32253 above it
  (the same scale as before), the range above stays highlight headroom.

- `src/decoders/cr2.rs`, `data/cameras/canon/{1dm4,1dxm2,40d,50d,5dmk2,5dmk3,5dmk4,5ds,5dsr,60d,6d,6dmk2,70d,7d,7dmk2,80d}.toml`
  (hint `sraw_specular_white`): sRAW/mRAW modes use black 0 and Adobe DNG
  Converter's white in rawler's units (4 x SpecularWhiteLevel on the 5D
  Mark IV, 80D, 1D X Mark II); inverted-coefficient bodies take the sRAW
  balance from the ColorData record before the one with green 1170
  (dcraw); the white is divided by the green gain Adobe's remaining
  as-shot balance implies. 31 files: median dE 3.79 -> 1.01 to Camera Raw.

- `data/cameras/olympus/e-10.toml`: colour pattern RGGB (file CFAPattern),
  black 128 / white 4092 (Adobe DNG Converter: 32 / 1023 on a quarter of
  this scale). dE 10.6 -> 0.8 to Camera Raw.
- `data/cameras/phase_one/p20.toml`: colour pattern GBRG at the active
  area origin (Adobe's RGGB frame starts one row lower). dE 10.9 -> 0.8.

- `data/cameras/canon/d30.toml`: hint `camera_raw_auto_wb` (Camera Raw
  renders D30 files with Auto white balance; the adapter uses a grey world).

- `src/decoders/dcr.rs`: Kodak IFD white balance Auto (0x03fc = 5) uses
  WB_RGBLevelsAuto (0x084d) as Adobe does (DCS Pro 14N/14nx/SLR/c).
- `src/decoders/cr2.rs`: an unknown ColorData layout falls through to the
  other white balance sources; PowerShot WBInfo (0x0029) is read from the
  maker note with the preset of ShotInfo word 7 (PowerShot G9).
- `data/cameras/mamiya/zd.toml`: hint `camera_raw_auto_wb` (Adobe writes an
  auto balance; the adapter uses a grey world).

- `src/decoders/dng.rs`: four-colour DNGs take their plane colours from
  CFAPlaneColor (the demosaic panicked with the default three planes).

## White levels and decoder fixes from the dnglab 2026-11-09 leads (RAWL1, 2026-11-19)

Checked against Adobe DNG Converter 18.7 on raw.pixls.us samples; evidence in
the notes (benchmark-results/rawl1-2026-11-19/). No recipe version key: these
are decoder defects (user decision 2026-10-28, PV4), so saved edits change too.

- `src/decoders/iiq.rs` (dnglab 5779679): the red-blue flat field looks the
  colour up at the raw position. It subtracted the sensor margins first, so
  on backs with an odd margin (H 25, P20+, P25, P25+, P30, P45, P45+) the red
  and blue multipliers went to green pixels and red and blue stayed
  uncorrected. G1/G2 spread over flat blocks now close to Adobe's DNG of
  the same file (H 25 1.60 % -> 0.41 %, Adobe 0.41 %; P20+ 4.11 -> 0.79,
  Adobe 0.76; P25 4.97 -> 0.63, Adobe 0.63; P25+ 4.16 -> 2.07, Adobe 2.11;
  P45+ 1.41 -> 0.49, Adobe 0.49). The other IIQ, Phase One TIF
  and MOS files of raw.pixls.us decode unchanged. Test `rawtonic_flatfield_tests`.
- `src/decompressors/ljpeg/huffman.rs`, `ljpeg/mod.rs`, `decompressors/jpeg.rs`,
  `decoders/mod.rs` (`plain_image_from_ifd_ext`), `decoders/dng.rs` (dnglab
  8599522 and its DNG-version wiring): DNG files before version 1.1 store
  lossless JPEG differences of category 16 in 16 extra bits (dcraw's
  `ljpeg_diff`); the DNG decoder read them as the compliant -32768 without
  the bits, which corrupted the rest of each such tile (XIAOYI YIAC 3, YDXJ 2:
  every raw sample now equals Adobe DNG Converter's DNG of the file). A
  missing, malformed or all-zero DNGVersion keeps the compliant decoding. Unlike dnglab, the
  Hasselblad and Leaf decoders keep skipping the bits for -32768
  (`category_16_value` stays off): with the value their files decode wrong.
  Tests `rawtonic_category_16_tests`, `rawtonic_dng_version_tests` (incl. a whole
  DNG written with category 16 differences at versions 1.0, 1.1, 1.6 and 0).
- `src/decoders/cr2.rs`, `data/cameras/canon/{1dm4,40d,50d,5dmk2,5dmk3,5dmk4,5ds,5dsr,60d,6d,6dmk2,70d,7d,7dmk2}.toml`
  (param `sraw_white_by_iso`): Adobe DNG Converter's sRAW/mRAW white follows
  the EXIF ISO (e.g. EOS 60D 12000 at ISO 100, 10900 at the 1/3-stop ISOs
  160/320/640/1250/2500, 13200 elsewhere; it ignores SpecularWhiteLevel),
  while the fixed white was the one of the corpus sample's ISO. The table
  holds Adobe's white per EXIF ISO (probed on copies with only the ISO
  patched, 16 bodies x 29 ISOs) in rawler's units. On copies of 31
  sRAW/mRAW files with the EXIF ISO set to 6 values, the variation with ISO
  of the exposure difference to our render of Adobe's DNGs went from a
  median 0.24 EV (max 0.95 EV) to <= 0.0014 EV; each file's constant
  difference (-0.17 to +0.33 EV, not against Camera Raw) is unchanged, and
  real captures at other ISOs are not checked yet. The raw.pixls.us sample
  files decode unchanged; other 5D Mark IV files at ISO 100 change where
  their SpecularWhiteLevel differs from the table. The 5D Mark IV loses `sraw_specular_white`: Adobe ignores
  its SpecularWhiteLevel (patched copy), unlike the 80D and 1D X Mark II.
  Tests `rawtonic_sraw_white_tests`.

## EXIF

- `src/exif.rs`: `Exif` also reads FocalPlaneXResolution / FocalPlaneResolutionUnit
  (0x920e/0x9210 and 0xa20e/0xa210) and ExifImageWidth, so the frame's
  physical width (crop-mode captures) is known for lens corrections.

## Camera names

- `src/decoders/camera.rs`, `src/decoders/mod.rs`: `Camera::canonical_model`
  and `RawMetadata::canonical_model` keep the base entry's clean model for
  regional aliases ("EOS Rebel T3i" -> "EOS 600D") so per-model tables can
  resolve them.

## Camera list

- New bodies (2026-10-05; matrices, levels and crops from Adobe DNG Converter,
  decoder parameters from the sibling model): `nikon/d1h.toml`,
  `nikon/1s1.toml` (1 J1 sensor), `nikon/1j4.toml` (1 V3 sensor),
  `nikon/coolpix_p7700.toml` (P7800), `minolta/dynax_5d.toml` (with Maxxum 5D,
  Alpha Sweet Digital, Alpha-5 Digital), `minolta/5.toml` (DiMAGE 5),
  `leica/dlux6.toml` (Panasonic LX7), `samsung/ek-gn120.toml` (Galaxy NX, NX300
  sensor); aliases: Pentax K2000 (K-m); modes: Panasonic DMC-GM1S 1:1, 3:2,
  16:9. All eleven render within dE 0.4-2.0 of Camera Raw.
- `data/cameras/hasselblad/cfv_50c_fff.toml`: Hasselblad CFV-50c FFF files
  (lossless-compressed, named "Hasselblad CFV-50c"; dE 0.6-1.2 to Camera Raw).
  X1D II FFF and CFV-50c 3FR still fail.
- `data/cameras/panasonic/fz80.toml`: alias `DC-FZ83` (Panasonic's firmware
  update service lists DC-FZ80/FZ81/FZ82/FZ83 as one model; the FZ83 RW2 has
  the FZ80's sensor size, borders, raw format and bit depth; checked on the
  four raw.pixls.us FZ83 samples). DC-FZ81 has no sample and stays unlisted. Test:
  `regional_aliases_resolve_to_the_base_camera_in_every_mode`.
- `data/cameras/sony/fx2.toml`: Sony ILME-FX2 (33 MP sensor of the ILCE-7M4;
  Adobe Standard profile matrices, identical to the ILCE-7M4's).

## Fujifilm 2002-2003 white balance

- `src/decoders/raf.rs` + hint `adobe_old_wb` in `data/cameras/fuji/{f700,s2pro,s5000,s7000}.toml`:
  Adobe reads these bodies' WB_GRGBLevels (0x2ff0) with red and blue divided
  by 1.110 and 1.130 in every scene (Adobe DNG Converter AsShotNeutral of all
  86 corpus RAFs: only these four differ, all by the same factors).

## Epson R-D1 white balance

- `src/decoders/erf.rs`: the EpsonWB levels are scaled by 567/65536 (red) and
  431/65536 (blue) as Adobe DNG Converter does (same ratio on R-D1, R-D1s and
  R-D1x); dcraw's 508 x 1.078 and 382 x 1.173 were 3.4 % / 4.0 % off.

## Olympus SP350/SP500UZ/SP510UZ/SP550UZ white balance

- `src/decoders/orf.rs` + hint `adobe_wb_green_267` in the four tomls: Adobe
  divides these compacts' red/blue levels by 266.67 rather than 256 (patched
  WB_RBLevelsUsed 443 -> 1.6613, 512 -> 1.92 in DNG Converter); the SP570UZ
  and the other Olympus models keep 256.

## Rebranded and renamed bodies

- `src/decoders/mod.rs`: make "HASSELBLAD" → ARW decoder (Lunar = Sony NEX-7),
  "SAMSUNG TECHWIN" → PEF decoder (GX-1L = Pentax K110D).
- New definitions with Adobe DNG Converter's matrices, levels and crops:
  `samsung/gx1l.toml`, `hasselblad/lunar.toml`, `hasselblad/cf132.toml`
  (3FR Model " Flash Sync"), `phase_one/p40.toml`; aliases for the CFV-50c
  3FR (" CFV-50c/Flash Sync") and CFV 100C ("CFV 100C/Electronic Shutter").

## Nikon small NEF levels

- `src/decoders/nef.rs`: the level reset for small (YCbCr) NEFs used a single
  default black value against three white levels; the level correction was
  skipped and the image came out white (D4S). Three zero black values now.

## Phase One backs with diagonal Adobe matrices

- `data/cameras/phase_one/{iq150,iq3_100mp,iq3_100mp_trichr}.toml`,
  `leaf/credo50.toml`: Adobe writes diagonal ColorMatrix tags for these backs
  (the neutral per illuminant only) and puts the colour in ForwardMatrix; the
  tables carried the diagonals, which rendered 34-70 % too saturated. Replaced
  by the equivalent matrices diag(neutral) x inverse(FM) x Bradford(illuminant
  -> D50) from Adobe DNG Converter's tags.

## DNG black level from masked areas

- `src/decoders/dng.rs`: MaskedAreas are read as (top, left, bottom, right)
  (the unused upstream helper swapped x and y) and, for CFA DNGs whose
  BlackLevel is zero, the mean of the masked pixels becomes the black level
  when it is at least 0.5 % of white (Adobe DNG Converter files of the
  EOS-1Ds Mark II: dE 14.4 -> 1.4 against Camera Raw). Already
  black-subtracted files (noise floor only) are left alone.

## DNG DefaultUserCrop

- `src/decoders/dng.rs`: the virtual raw-tag IFD also carries DefaultUserCrop
  (DNG 1.5), which Camera Raw uses as the default crop (the in-camera aspect
  ratio of Adobe DNG Converter files of Panasonic bodies), and
  DefaultCropSize (the frame an embedded lens profile refers to).

## Sony SR2 data inside Adobe DNGs

- `src/decoders/arw.rs`: `ArwDecoder::sr2_subifd_from_adobe_block` decrypts the
  SR2 sub-IFD from the "SR2 " block Adobe DNG Converter keeps in
  DNGPrivateData (original offsets restored; the stored data are shorter than
  SonyLength by the SR2Private directory, the stream decryption covers what
  is there).

## Upstream test fix

- `src/tiles.rs`: the `test_par_bridge*` unit tests built `Vec<i32>` which
  does not implement `SubPixel`; typed as `Vec<u16>` so `cargo test -p rawler`
  compiles.

## EXIF image height

- `src/exif.rs`: `Exif::exif_image_height` (ExifImageHeight, 0xa003) next to
  the existing width; the CR3 decoder exposes no IFDs, and the Canon lens
  data reader needs the recorded image's diagonal.

## Sony ARW 6 (Compressed RAW 2)

- `src/decompressors/sony_arw6.rs`: Rust port of LibRaw's `sony_arw6.cpp`
  (LGPL 2.1 / CDDL 1.0; copyright LibRaw LLC and Jiang Yaogeng, notices in
  the file) for TIFF compression 32766, the ILCE-7M5's Compressed and
  Compressed HQ modes. Output is bit-identical to LibRaw master's on the four
  raw.pixls.us samples and equal to Adobe DNG Converter's raw values.
- `src/decoders/arw.rs`: compression 32766 dispatches to it, with black 1024
  and white 32800 (Adobe DNG Converter's levels for these files).

## Wide-gamut develop

- `src/imgop/develop.rs`, `src/imgop/raw.rs`: `RawDevelop::keep_negative`
  (default false) skips the negative clip after Calibrate, so colours outside
  sRGB survive for wide-gamut exports; Rawtonic limits them to the ProPhoto
  gamut afterwards.

## JPEG XL float tiles (DNG 1.7 merges)

- `src/decompressors/jpegxl.rs`, `src/decoders/mod.rs`: float JPEG XL tiles
  and strips are decoded (Lightroom 15 writes HDR and panorama merges as lossy
  VarDCT float). jxl-oxide gets `force_wide_buffers` (encoders signal 16-bit
  modular buffers that the data overflows; libjxl ignores the hint), and
  XYB-coded tiles are rendered as linear sRGB and converted to the signalled
  primaries here, because jxl-oxide's conversion into e.g. linear BT.2100
  gamut-maps for a display and turned values above 1 grey. Checked against
  libjxl's djxl on a Lightroom HDR tile (equal to 1e-4); unit test with a
  synthetic 0.01–3000 ramp.

## Linear images developed in place

- `src/imgop/develop.rs` (`RawDevelop::develop_linear_in_place`),
  `src/imgop/raw.rs` (`map_3ch_to_rgb_in_place`): LinearRaw three-colour
  images (merges, phones) are rescaled and calibrated in their own buffer
  instead of `develop_intermediate`'s clone, pixel copy and calibrated copy;
  same arithmetic (unit test: bit-identical to `develop_intermediate` for
  integer and float data, with and without the gamut clip). A 50 MP float
  DNG decodes in 0.37 s instead of 2.47 s and peaks at 1.7 GB instead of
  2.5 GB.

## Fewer full-size copies when decoding DNGs

- `src/pixarray.rs` (`Pix2D::into_crop`): crops in place (rows moved
  forward, buffer truncated). Tiles pad the decode buffer, so every tiled DNG
  was copied once at full size to drop the padding.
- `src/rawimage.rs` (`RawImage::apply_scaling`): LinearRaw float data are
  scaled in place (`Cow::to_mut` on the borrowed data copied the image).
- `src/decoders/dng.rs` (`raw_image` with `dummy`): a metadata-only decode
  no longer decompresses the pixels, as rawler's other decoders do (colour
  data of a DNG cost a second full decode).
- 50 MP float DNG through the merge's frame loader (mimalloc): peak
  1889 → 1177 MB; exports byte-identical before/after on a merged float
  DNG, a Lightroom JPEG XL panorama, a PowerShot (CHDK) DNG, a Pixel DNG, a
  NEF and an ARW; unit test `into_crop_equals_crop`.

## Lightroom merges of integer raws; transparency masks

- `src/decompressors/jpegxl.rs`: lossy (XYB) 16-bit integer tiles take the
  float route (linear sRGB → signalled primaries) and get the signalled
  transfer curve (Lightroom's integer tiles are sRGB-encoded, its float tiles
  linear), then are quantised. Equal to libjxl's djxl to ±1 code on a
  Lightroom panorama tile; ignored test `dump_integer_tile`.
- `src/decoders/dng.rs`: the DNG 1.6 transparency mask (NewSubFileType 4)
  is read for three-colour LinearRaw images; transparent pixels (Lightroom's
  panorama edges, padded with smeared edge pixels) become black, ramped
  between mask values 0.1 and 0.9. Masks are no longer candidates for the
  raw IFD.
- The sRGB encoding itself is undone by OpcodeList2 MapPolynomials, applied
  in Rawtonic's `rawdecode` (`dng_opcodes::apply_map_polynomials`).

## Own bit-count table in the lossless JPEG encoder

- `src/ljpeg92.rs`: `build_num_bits_tbl` (bits needed for each value
  0–255) is Rawtonic's own one-line implementation with `leading_zeros`; the
  upstream version said its logic was copied from the Adobe DNG SDK. Same
  table, same output.

## raw.pixls.us fingerprint follow-ups (2026-10-14)

- `src/decoders/tfr.rs`: the raw IFD's Compression tag chooses between
  16-bit samples (1) and Hasselblad lossless JPEG (7); the camera's
  `uncompressed` hint only applies without the tag. The X2D 100C (and the
  X1D II's Phocus FFF) are compressed despite the X-series hint and
  panicked reading past the strip; truncated uncompressed data is an error.
- `src/pumps.rs` (`BitPumpMSB32`): the last partial word is padded with
  zero bytes and reading past the end yields zero bits. `peek_bits` always
  shifts by 32, so a short refill left stale bits and an out-of-bounds
  Huffman lookup at the end of the X1D II stream.
- `data/cameras/hasselblad/x1d2.toml`: alias `Hasselblad X1DM2-50c` (IFD0
  Model of the X1D II).
- `src/formats/tiff/entry.rs`, `src/formats/tiff/reader.rs`
  (`EndianReader::stream_len`): a tag value that would run past the end of
  the file is refused before its buffer is allocated (the reader is left at
  the end, as the failed read left it). Corrupt counts allocated up to
  5.4 GB per tag (Sony DSLR-A100, Xiaomi HM NOTE 1LTE DNG); the corpus
  fingerprint run peaked at 14.8 GB, now 5.2 GB, with identical facts.
- `src/decompressors/ljpeg/mod.rs`: a quantisation table (DCT JPEG) says
  so: Blackmagic's lossy DNGs store 12-bit DCT tiles under Compression 7.
  They stay unsupported.
- `data/cameras/canon/sx710hs.toml` (geometry 5344 x 3950, margins, matrix),
  `sx20is.toml`, `ixus160_chdk.toml` (new CHDK file sizes): raw geometry
  and colour matrices from LibRaw's tables (`identify.cpp` CHDK file-size
  table, `colordata.cpp`). CHDK files are identified by size only; the
  IXUS 160 entry also matches the IXUS 175 / ELPH 180, which writes the
  same size.
- `data/cameras/canon/pro70.toml` (was `.unsupp`): the PowerShot Pro70's
  8 x 2 CMYG mosaic, plane order, levels and crop as Adobe DNG Converter
  18.7 writes them for the sample; rawler's existing Pro70 unpacking. The
  4-colour 8 x 2 demosaic leaves horizontal line artefacts (also on Adobe's
  DNG of the file).
- `src/formats/bmff/mod.rs` (`claimed_capacity`, `read_payload`), `stsz.rs`,
  `stts.rs`, `stsc.rs`, `co64.rs`, `ext_cr3/ctmd.rs`, `ext_cr3/cmt1.rs`–`cmt4.rs`,
  `ext_cr3/cnop.rs`: an ISO BMFF (CR3) box's entry counts and payload sizes
  no longer allocate what they claim up front: vectors grow as entries are
  read, payloads as bytes arrive, and a short file ends in an error. A
  damaged CR3 claiming 2^32 samples or a terabyte CMT box aborted the
  process with a failed allocation (the library's background facts pass
  parses every CR3 it holds). Valid files parse as before.
- `src/formats/tiff/reader.rs` (`parse_file`), `src/formats/tiff/ifd.rs`
  (`new_root_with_correction`): without a chain limit, an IFD chain that
  points back to an IFD read before ends there. A damaged chain (or one
  the library's capture-facts pass rebuilds from a file's IFDs) was read
  forever, growing the chain until memory ran out. Chains that end, and
  every chain read with a limit, are read as before.
- `src/formats/tiff/ifd.rs` (`IFD::new`), `src/formats/tiff/entry.rs`
  (`Entry::parse_within`): an offset a sub-IFD tag (SubIFDs, EXIF, GPS, …)
  repeats is read once, at most 64 per tag, and the values an IFD and its
  sub-IFDs store outside their entries get at most twice the stream's
  length together (an entry past that is skipped, not allocated). A damaged
  entry listing one sub-IFD thousands of times read and kept it each time,
  and thousands of entries each claiming the whole file each allocated it
  (both can exhaust memory, which aborts the process). Valid files are read
  as before.

## Pieces of rawler 0.8.0 (2026-11-03)

rawler 0.8.0 (crates.io, dnglab, LGPL-2.1, same AUTHORS) was assessed and
not adopted as a whole (notes: benchmark-results/rwl-rawler-08-2026-11-03).
Three pieces were taken over, each from rawler 0.8.0's sources:

- `src/decoders/raf.rs` (`camera_compressed`): a compressed (lossless or
  lossy) RAF uses the camera's `compressed` mode, whose active area the
  tomls already held (X-T2, X-Pro2, X-E3, X-T20: `[0, 5, 16, 1]`). The
  base mode's 128 px right border, meant for the 6160 px uncompressed
  buffer, cut the 6048 px compressed buffer, so the recorded 6000 × 4000
  crop developed 5904 × 4000. Raw samples are unchanged; on the
  raw.pixls.us mirror exactly these four bodies' compressed files change
  (active area and mode). Rawtonic keeps the old frame for edits made
  before it (recipe `sourceFrameVersion` 3, `rawtonic-rawdecode`
  `source_frame.rs`). Unit test `rawtonic_tests` in the same file.
- `data/cameras/canon/c50.toml`: Canon EOS C50 (CR3 stills), rawler 0.8.0's
  entry unchanged (colour matrices from upstream). No C50 file was
  available to test it (none in the raw.pixls.us mirror on 2026-11-03).
  Test `canon_eos_c50_is_known` in `src/decoders/raf.rs`.
- `data/lenses/rf_mount/canon.toml`: the RF 200-800mm F6.3-9 IS USM with
  the RF1.4x and RF2x extenders carries its CR3 lens name (`key`) and the
  extended focal and aperture ranges (280-1120 mm f/9-13, 400-1600 mm
  f/13-18), as in rawler 0.8.0; they listed the bare lens's 200-800 mm
  f/6.3-9. Only lens metadata change (an export's LensSpecification), no
  pixels. Test `resolve_rf_200_800_with_extenders` in `src/lens.rs`.

## I/O errors are not logged as errors (2026-11-14, G76/WCC11)

`src/lib.rs` (`From<std::io::Error> for RawlerError`): logged every
converted I/O error as an ERROR with a backtrace. The library's capture
facts read a file's first MiB before more (`rawtonic-ingest`
`read_header`), and rawler's RAF parser runs past that prefix on every RAF
(13 of 13 local RAFs, no other format), so each import of a folder with a
RAF logged `I/O error: failed to fill whole buffer` and a backtrace, while
the facts read on and equal a whole-file read. The error still reaches the
caller; it is now a debug line without a backtrace.

## jiff instead of chrono (2026-11-17, DEPC1)

- `Cargo.toml`, `src/decoders/mod.rs` (`RawMetadata::last_modified`,
  `fixed_offset`, `local_earliest`), `src/dng/convert.rs` (DNG
  `ModifyDate`): chrono 0.4 is unmaintained (RUSTSEC-2026-0543), so dates
  use jiff 1.0. The results are chrono's: the EXIF form
  `%Y:%m:%d %H:%M:%S`, an `OffsetTime` read as chrono's `FixedOffset` read
  it (sign incl. U+2212, two hour digits, any colons or spaces, two minute
  digits, anything after, less than a day), and local wall time as
  chrono's `earliest()` gave it at daylight-saving changes (a repeated hour
  takes the offset after the change on Unix and the one before it on
  Windows, whose chrono backend ordered the pair the other way; the first
  second of a skipped hour the offset before it, a later second of it is
  no time; `local_earliest_in` and its unit test cover both).
  `tests/rawtonic_last_modified.rs` pins them; it passed with chrono before
  the change and with jiff after it.

- The EXIF modification time fallback and DNG creation use Rawtonic's shared
  local-time helper so a Windows process follows the Windows time zone even
  when `TZ` is set.

## Damaged files return errors (2026-11-18, RWH1, G66)

dnglab's fuzz-driven hardening of 2026-11-10 to 11-13 (`ec34d9e`..`a85f7a16`,
notes: reference/dnglab-2026-11-16-review.md) does not apply to this fork:
the first commits change the `BitPump`, `ByteStream` and `RawlerError` APIs
everything else builds on, and a trial `git am -3` of its 162 hardening
commits applied 39 (none of the decoder ones). The equivalent checks were
written here instead, found by a mutation fuzzer run over one to ten files of
every format of the raw.pixls.us mirror (scratch tool, not vendored; about
340,000 mutated files while fixing, then 95,200 on the final code in
release, overflow-checked and debug-assertion builds without a panic, hang
or allocation above 3 GB). Where a fix follows an upstream commit, its comment names it
(LGPL-2.1 like the rest of rawler; `copy_tile`/`copy_rggb_tile` in `arw.rs`
are taken from dnglab 844a22e2, the rest is our own code). Upstream commits
used as reference: 4e6de778, 3bc2e446, 9e427333, 10815d22, ece9d380,
844a22e2, 848c3e53, 89a6bfab, 182b56ff, 2284d01e, a6aa8e63, f65bbfef,
b4630649, 5ab840c0, 3a919463, 207d6510, 3a97f152, c0fdedec, bddf34c1,
8c6d1bb5, 1d3d0fe7, f47512be, a091bc3e, e89ee405, 016bd9cd, 4d110dac,
f738645d, 7738ea62, 13806054, fb9a9592, 16c4df5f, 94fa6789, ad9a62bb,
77011dff, 650558fa, 939411ba, 19624fcd, a5f4ddc8, 457dc5ad, a11a56d9,
b51a292a, 9e2a257f, 0c6150e2, cbfe1400, d38fb159, 64492f9a, 6c218dc2,
59c61c00, 915c5c7e, d31f883f, a59cfd69, a03f99d0, ab0672e5, ffebd90d,
83958470, d2ed4557, 2577192a, d236f929, eaa940ce, 9860d717, ff431472,
6cef535c, fb29175b, 02b5c3e1.

What changed (each site is marked `Rawtonic patch (RWH1…)`):

- Shared readers: `pumps.rs` bit pumps read zeros past the end and record it
  (`BitPump::overrun`, `BitPumpMSB::mark_damaged`); the decoders below turn
  that into an error, and the zero-run counter stops there. `ByteStream`
  reads past the end return zeros (`remaining_bytes`, `is_exhausted`). Shift
  and count arithmetic in the pumps wraps explicitly. `bits.rs`
  `LookupTable` uses its last entry beyond its end; `dither_seed` for rows
  shorter than 4 bytes. `alloc_image_ok!` returns an error beyond its size
  limits; `Pix2D::new_uninit` reserves nothing. `Rect` constructors
  saturate. `RawImage::new`/`new_with_data` return a `Result` (missing white
  level, bad samples per pixel) and drop camera areas that exceed a damaged
  image. `CFA::try_new`, `BlackLevel::try_new` for values read from files.
- Unpackers: `packed.rs` (now `Result`) and `decompressors/packed.rs` check
  the image size and that every row starts inside the data before decoding;
  a file whose last row is only partly present decodes as before.
- Decoders: ARW (ARW1/ARW2/LJPEG tiles/SR2 keys), ORF, PEF, NEF/NRW (lens
  data, decryption, white balance), SRW1/2/3, RW2 v4–v7 and the container,
  RAF (Fuji compressed strips, Q bases, CFA layout), IIQ (strips, maker
  note, Raw1/Raw2 unsupported), KDC, DCR, MRW, CRW/CIFF, X3F, CR2
  (COLORDATA, stripes), CR3/CRX (traks, IAD1 areas, sample tables, subbands,
  quantization, median bits), DNG/TIFF (strip and tile geometry, black
  levels, CFA, sub-IFDs, strings, offsets), LJPEG (Huffman tables, DHT,
  undefined tables, MOS), JPEG, JPEG XL, Deflate, ISO BMFF boxes (a box
  shorter than its header looped forever), JFIF (a broken APP1 or short
  segment looped forever). `todo!`/`unimplemented!`/`assert!` that file data
  can reach return errors.
- RW2 v8: the CF2 lists must hold their counts, the gamma and Huffman
  tables their sizes, and the strips must fit the image without
  overlapping; each strip now decodes into its own buffer and is copied into
  the image (the parallel workers used to share one `&mut` to the image).
  Deflate DNG tiles inflate with `miniz_oxide` (new dependency, MIT/Zlib/
  Apache-2.0, already used by `rawtonic-export`) under the tile's size as
  output limit; libflate expanded whole blocks first.
- Arithmetic that release builds wrapped and debug builds panicked on wraps
  explicitly (`wrapping_*`), so release output is unchanged; a few
  `debug_assert!`s on sample values are removed.

Valid files decode as before: every file of the raw.pixls.us mirror (2,016)
was decoded by the previous and this version (pixels, levels, areas,
metadata, embedded preview; also the first MiB alone, as the library's
capture-facts pass reads it): all equal except where the previous version
panicked (18 X3F files, 52 header prefixes), which now return errors. Tests:
`src/rawtonic_hardening_tests.rs` (per-decoder regressions, truncations and
mutations of DNGs written by rawler's DNG writer and of crafted container
headers, 20,000 iterations under a time bound; `RAWLER_STRESS_CORPUS` runs
the mutations on a directory of real RAW copies). Evidence: notes
benchmark-results/rwh1-2026-11-18/.

RWH2 follow-up (G66), tests only in `src/rawtonic_hardening_tests.rs`:
synthetic CF2 tags and four RW2 v8 strips verify pixel placement, errors
for short tables, undeclared Huffman codes (including unused slots) and a
non-zero shift. The mutation suites run in separate test processes so the
watchdog can kill and reap a stuck decoder. The synthetic suite allows
5 seconds without progress and 120 seconds total, and the optional corpus
suite allows 120 seconds without progress and 600 seconds total.

## Header-only file access (2026-11-18, RAWC2, G61)

- `src/rawsource.rs` (`RawSource::new_lazy`): maps a file without
  `populate` and without read-ahead advice. `rawtonic-rawdecode::raw_tiff`
  uses it to tell raw TIFFs (Phase One, Canon EOS-1D/1Ds, Kodak DCS) from
  RGB TIFFs while listing folders, where `RawSource::new` would read every
  TIFF in full on Linux. Evidence: notes benchmark-results/rawc2-2026-11-18/.

## Shared buffers (2026-11-20, CRD1, G55)

- `src/rawsource.rs` (`RawSource::new_from_shared`, `RawSourceImpl::Shared`):
  wraps a buffer the caller already holds (Rawtonic's own mapping of the
  file) without copying it. `new_from_slice` copies every byte, so reading a
  RAF's metadata from a mapping read all 33-56 MB of it from disk or a
  network share. `rawtonic-export::exif_processing::read_exif_data_from_shared`
  uses it for the Library's metadata pass. Evidence: notes
  benchmark-results/crd1-2026-11-20/.

## Dummy decodes without strip copies (2026-11-21, CRD2, G55)

- `src/rawsource.rs` (`subview_padded_for`, `subview_until_eof_padded_for`):
  a dummy `raw_image` (sizes and metadata, no samples) gets a zeroed buffer
  of the same length where `subview_padded` / `subview_until_eof_padded`
  copy the strip (it ends within 16 bytes of EOF, as the raw data of most
  RAWs does). Used in `decoders/{raf,nef,orf,rw2,srw}.rs`; other decoders
  (no sample files here) keep the copying calls. Test:
  `rawtonic_dummy_view_tests`.
- `src/decoders/arw.rs` (`decode_ljpeg`, `get_params`, the SR2 sub-IFD
  reader): borrow the file (`buf()`) instead of copying all of it
  (`as_vec()`); the SR2 decryption and the LJPEG tiles read the same bytes.
- The camera-crop step of the Library's never-edited thumbnail
  (`source_frame::frame` per frame version) read every byte of RAF, NEF,
  ORF, RW2, SRW and ARW files through these copies. Measured on the
  `raw_image(dummy = true)` call alone (after `get_decoder`; pages made
  resident, readahead off) for the 334 files of a 363-RAW corpus that rawler
  decodes (one file could not be opened, 28 Nikon HE NEFs are refused as
  before): 7.3 GB before, 6 MB after. Old and new builds gave identical dummy
  images, `raw_metadata`, frames and camera crops on all 363 files. Evidence:
  notes benchmark-results/crd2-2026-11-21/.

## Canon CR3 white level (2026-11-19, RAWL3, G01)

- `src/decoders/cr2/colordata.rs`: ColorData version 48 (R6 II, R7, R8,
  R10, R50) reads normal white at 0x280 and specular white at 0x281, as
  exiftool's ColorData11 and version 34 (R3) lay them out. The old offsets
  were one word late and returned LinearityUpperMargin (12735 on every
  sample) as the white. Test: `rawtonic_colordata_tests`.
- `data/cameras/canon/{r5,r5m2,r6,r7,r8,r10,r50,r50v,1dxm3}.toml`: the RAW
  and C-RAW modes carry `whitepoint` 16384 (1D X III: 16050), the white
  level observed in Adobe DNG Converter 18.7 output on raw.pixls.us samples
  at every ISO. Adobe keys it on the camera model ID alone (a model-ID swap
  probe moves it; no ColorData field predicts it), so it is a per-body
  camera fact like the colour matrices. `RawImage::new` already prefers a
  camera `whitepoint` over the decoder's, as for CR2. Every other CR3 body
  keeps its ColorData specular white; CRM movie frames were not measured
  and keep it too. Test: `rawtonic_white_tests`. Evidence: notes
  benchmark-results/rawl2-2026-11-19/ and rawl3-2026-11-19/.

## Dithered lookup clamps at the table ends (2026-11-20, LJD1)

`src/bits.rs` (`LookupTable`): the dither of an entry spans a quarter of
the distance to its neighbours on either side, computed in `u16` with
wrapping. At a table's last entry near 65535 (an 8-bit LinearizationTable
of a JPEG-to-DNG ending at 65535, the iPhone ProRAW table, the small-NEF
curve where it reaches 65535) the upper half of that span wrapped to near
zero, so about half of the samples at that code came out black; at a first
entry above zero with a steep next one the lower half wrapped to near
65535. The base is now signed and the result clamped to `0..=65535`;
values inside that range are unchanged. Tests:
`rawtonic_hardening_tests::lookup_table_dither_clamps_at_the_ends` and
`decoders::dng::rawtonic_lossy_jpeg_tests` (a 75x45 synthetic JPEG-to-DNG,
`src/decoders/dng_lossy_jpeg_test.dng`: progressive 4:2:0 JPEG tiles with
padded edge tiles and a LinearizationTable; generated from a flat
synthetic image, no photograph).

Measured 2026-11-20 on an M5 Pro with the release CLI (`rawtonic export
… --format tiff --tiff-bit-depth 16`, before and after this patch, byte
comparison):
- Identical: Adobe DNG Converter lossy-JPEG DNGs (2 of Canon EOS 5D Mark III
  from raw.pixls.us, 2 made with Converter 18.7 `-lossy -dng1.4` from
  raw.pixls.us CR2/RAF), one Converter JPEG XL lossy DNG, Leica M8 and M9,
  Sigma fp 8-bit, Autel XB015 DNG, Nikon D5100 lossy, D850 small NEF, Z 30,
  E5400, Sony SLT-A33, NEX-5N, ILCE-7RM5 lossy, Leaf Aptus 22.
- Changed: iPhone 12 Pro ProRAW (raw.pixls.us `IMG_1361.DNG`), 2 decoded
  samples 0 → 65535, 818 export pixels by at most 765/65535.
- A synthetic 1001x667 JPEG-to-DNG (progressive 4:2:0, strip and 256x256
  tiles, built as the test fixture is), exported as 8-bit JPEG (quality 95,
  default settings): of the 12,482 pixels that are pure white (255) in the
  source, 3,987 had a channel below 200 of 255 before (lowest 0), none after
  (lowest channel 242 of 255, at the white area's JPEG edges).
- The Converter lossy DNGs' decode was compared with an independent
  reference from the DNG specification (Pillow/libjpeg-turbo per tile,
  stitched and cropped, LinearizationTable, normalised, MapPolynomial per
  plane): 99.3-99.4 % of the samples identical, the rest within 3 codes
  (JPEG rounding), edge tiles and seams no worse than the interior.

## Lens candidates of a shared Canon lens ID (LNS1, 2026-11-23)

- `src/lens.rs`: `LensResolver` narrows several lenses sharing an ID by the
  lens's own focal range and widest aperture (`with_lens_info`, until now
  unused) — only when the ID fits more than one lens — and
  `resolve_with_candidates` returns, where it still cannot tell them apart,
  every lens it fits instead of none (the search split into `id_matches` and
  `narrowed`; `resolve` unchanged otherwise).
- `src/decoders/cr2.rs`, `src/decoders/cr3.rs`: Canon's CameraSettings lens
  range and widest aperture (indices 23–26, `canon_lens_info`, Canon EV
  decoding) go to the resolver; the candidates of an ambiguous LensType land
  in the new `RawMetadata::lens_candidates` (empty for every other decoder).
  Tests `shared_lens_id_gives_candidates`, `single_lens_id_resolves_without_lens_info`.

## dnglab sync a85f7a16..163c08f3 (2026-11-23, RWL1, G01/G55)

Taken over from [dnglab/dnglab](https://github.com/dnglab/dnglab) (same
authors, LGPL-2.1), review in the notes (`reference/dnglab-2026-11-23-review.md`):

- **CRX (Canon CR3) decoder:** `src/decompressors/crx/` is upstream's module
  at `163c08f3` (slice-based wavelet and inverse quantization, vectorized line
  transforms and CFA conversion via `multiversion`, subbands decoded ahead in
  parallel, row-parallel CFA image, inlined Golomb-Rice decoding, and
  `a780e888`: the first wavelet lines of a tile with a tile above are
  decoded). Upstream reads the bit streams through its `Result`-based
  `BitPumpMSB`; this copy's shared pumps are still the older infallible ones,
  so `crx/bitpump.rs` holds a copy of upstream's big-endian pump for the CRX
  decoder alone, and the `bitstream-io` dependency (only CRX used it) is gone.
  Our damaged-file guards (RWH1) are re-applied: subband header size,
  empty plane, band data outside the MDAT, quantization table too short,
  header sizes clamped, median bits 1-20 (now checked in `CodecParams::new`),
  and short band lines in the horizontal wavelet step read as zero-padded
  (`idwt_53_line`; valid files take upstream's direct path, unit test
  `short_band_lines_read_as_zero_padded`). Two inherited defects for
  images split into several tile rows are patched (`tile_offset` stepped
  rows by the tile width instead of the height; `WaveletTransform::getline`
  returned a stale ring line when none was ready, which the last lines of a
  tile with a tile below can reach: now an error). No CR3 sample has
  several tile rows, so neither this nor upstream's tile-above fix is
  tested on a real file (unit test `tile_rows_step_by_the_tile_height`).
  Upstream's `multiversion` 0.9
  bump is not taken: 0.8 builds the AVX-512 targets (checked for
  x86_64-apple-darwin).
  Measured: all 110 raw.pixls.us CR3 (26 bodies, RAW and C-RAW) decode
  bit-identically to the previous decoder and to upstream; 375 mutated CR3
  decodes (15 files × 25, `mutated_corpus_files_never_panic`) without a panic.
- **Cameras:** `canon/ra.toml` (EOS Ra), `nikon/d810a.toml` (D810A),
  `samsung/gx1s.toml` (GX-1S). No sample of these three exists on
  raw.pixls.us or in our fixtures: the entries are unverified on real files.
  Not taken because ours already cover the bodies with crops measured
  against Adobe DNG Converter: `pentax/k2000.toml` (our K-m alias),
  `nikon/1j4.toml`, `nikon/1s1.toml`, `minolta/5.toml`,
  `minolta/dynax_5d.toml` (incl. the Alpha Sweet Digital alias),
  `samsung/gx1l.toml` and the SAMSUNG TECHWIN routing (ours since
  2026-10-05; upstream's crops differ from Adobe's on 1 S1, DiMAGE 5 and
  Dynax 5D, and its Dynax 5D model names differ).
- **Pentax colour matrices:** updated K-S2, K-m, K10D, K-1 Mark II D65 and A
  matrices and added A matrices for 22 more bodies. They equal Adobe DNG
  Converter's ColorMatrix1/2 within 0.002, which
  `crates/rawdecode/src/camera_matrices.rs` already applied for these
  bodies, so renders do not change (fingerprint of all 1,993 decodable
  raw.pixls.us files: only the decoder's own matrix field of the Pentax
  files differs). Held back: the A matrix of the *ist DL
  (`pentax/istDL.toml`, kept as a comment), the one body our table lacks:
  with it the raw.pixls.us sample's never-edited render moves further
  from Camera Raw 18's default (Oklab dE 0.80 -> 1.08, lightness 0.57 ->
  0.97; chroma ratio 0.949 -> 0.970), and saved edits would change.

Not taken (review rows "Adopt"), because they build on upstream code this
copy does not have: fractional DefaultCrop and DefaultUserCrop rendering,
OpcodeList1 on long-integer/float data, black level from MaskedAreas when
BlackLevel is absent (ours: when it is zero, above), ShadowScale/DefaultUserCrop
on conversion, staggered-CFA demosaic and `--staggered keep`, DefaultScale
and DNGBackwardVersion of the DNG writer (upstream's render pipeline, DNG
converter and writer; Rawtonic develops through `rawtonic-rawdecode` and
writes DNG only for merges), and the RAF orientation turn for S2Pro/GX680
(`fuji_rotate_90cw`, an upstream camera hint our copy lacks).

- `src/decoders/mrw.rs` (XTSH2): borrow the source bytes for Minolta's
  header and white-balance metadata so a dummy sensor probe can use the
  lazy mapping without copying or reading the complete file.

- `src/decoders/mos.rs` (DECOV1): Leaf MOS orientation from the Leaf
  metadata packets `ImgProf_rotation_angle` less `CaptProf_raw_data_rotation`
  (the turn the data were stored with; 90 → 6, 180 → 3, 270 → 8, as LibRaw),
  used when the TIFF has no Orientation tag. An Aptus 22 shot turned a
  quarter developed on its side against its own preview. Decoder fix
  without a recipe version key (coordinator decision 2026-11-29, PV4 rule):
  existing MOS edits turn upright too.

- `src/decoders/srw.rs` (DECOV1): unpacked SRW (compression 32769) samples
  above the sensor's depth saturate instead of being masked. The depth is
  the one the white level needs (LibRaw's rule), at most the stored bits.
  The WB2000 stores 12-bit data in 14-bit words and sets upper bits on
  clipped photosites (0xFFFF, 0xBFFF, 0x7FFF, ...; 25,964 samples on the
  raw.pixls.us sample), which the 14-bit mask kept as values 4096-16383
  above the real clip at 4095. Of the 24 CC0 raw.pixls.us SRW files only
  the WB2000's raw data change (EX1: its 0xFFFF samples mapped to 16383
  before and after). Decoder fix without a recipe key (PV4 rule).

- `data/cameras/fuji/x-a20.toml` (DECX1; dnglab c731331, LGPL-2.1, "Add
  Fujifilm X-A20"): Fujifilm X-A20, a copy of the X-A10 entry as dnglab
  does (white level 4096, RGGB, `jpeg32`, A and D65 colour matrices; the
  values are the X-A10's, not measured on an X-A20).
  Upstream also writes `unsupported = "missing-samples"`; our camera loader
  has no such field, so it is left out. **Definition only, unverified**: no
  X-A20 file exists on raw.pixls.us (checked 2026-11-30) or in our
  fixtures. The shared definition was checked on a raw.pixls.us X-A10 RAF
  (decodes 4896 × 3264, exports a sensible picture). Test
  `fujifilm_x_a20_is_known` in `src/decoders/raf.rs`.
- Uncompressed strips (DECX1; compared with dnglab ad83f89 "read
  uncompressed strips with the size of their data"): not taken. Our
  `short_single_strip` (patch above, `src/decoders/mod.rs`) reads the same
  bytes as upstream's for the case that matters, one uncompressed 16-bit
  strip whose StripByteCounts is smaller than the data the file holds.
  Checked on the raw.pixls.us Hasselblad L2D-20c DNG (sha256 dbe98cb2…;
  5376-column strip, 5280 counted): decodes 5272 × 3948 and exports
  upright without a row skew. Upstream's version also covers several
  strips and the float packed decoder, for which no file is known; taking
  it would replace `decode_strips` (conflicts with RWH1) for no measured
  gain.

## Sony YCbCr raws keep the as-shot white balance (2026-12-11, SYCC1, G01)

- `src/decoders/arw.rs` (`ycbcr_camera_rgb_scale`, `unbalance_rgb`): Sony's
  three-colour YCbCr raws (compression 7 with SamplesPerPixel 3: the M and
  S raw sizes and some crop modes of ILCE-9M3, ILCE-7M4, ILCE-7RM5,
  ILCE-7CR, ...) hold RGB the camera already balanced with its as-shot
  multipliers. Upstream set the white balance to unity for them, so the
  colour matrices were blended for the wrong light and the As Shot readout
  was wrong (ILCE-9M3 photo-gate photo c203: 3304 K / tint -192, Camera
  Raw 5300 K / +17). The decoder now divides the SR2 multipliers out of
  the samples (above black) and keeps them as the as-shot white balance;
  the largest multiplier scales all channels and the white level, so no
  channel is scaled down while that multiplier stays below the 16-bit
  headroom (about 4.2; the as-shot multipliers of the Sony files
  checked were 1.2 to 3.2). Above it the white level is capped at 65535
  and the channels with the largest multipliers lose that part of their
  precision (unit test). Evidence: on a raw.pixls.us ILCE-7M4 and
  ILCE-7RM5 pair of the same scene, the YCbCr file's channel ratios are
  the Bayer file's times the multipliers (within 20 %, against a factor
  of 2.5 without them); LibRaw's unit-multiplier output of c203 equals
  our samples divided by them (channel means within 1 %). Unit tests
  `ycbcr_raw_becomes_camera_rgb_under_the_as_shot_multipliers`,
  `ycbcr_white_level_stays_in_sixteen_bits`,
  `ycbcr_without_usable_levels_or_multipliers_is_left_alone`. No recipe
  version key (decoder defect, user decision 2026-10-28, PV4): saved edits
  of these files change too; the app's `ENGINE_VERSION` 67 renews their
  cached previews and thumbnails.

## Sony YCbCr raws: gains in the samples from tag 0x7039 (2026-12-21, SONYMS1)

- `src/tags.rs` (`SonyBakedWhiteBalance`), `src/decoders/arw.rs`
  (`baked_white_balance`, `ycbcr_camera_rgb_scale`): the raw IFD of the YCbCr
  raws has tag 0x7039, three rationals of the as-shot multiplier over the gain
  the camera multiplied into the samples. The two differ in part of the files
  (raw.pixls.us ILCE-9M3, ILCE-7CR, ILME-FX2: up to 7 % per channel). The
  decoder divided the as-shot multipliers out of the samples, which left that
  difference as a colour cast. It now divides out the denominators, relative
  to green, and keeps the as-shot multipliers as the white balance. Against
  the full-size file of the same scene the grey a*/b* error went from
  -1.7 / -2.4 to +0.4 / +0.4 (ILCE-9M3 M) and from +0.7 / +2.2 to
  +0.2 / -0.7 (ILCE-7CR M).
- Files without a usable tag are decoded as before, and so are files whose
  gains equal the as-shot multipliers. Bayer files do not reach this code.
- RAWmakase pull request 1623 (MIT) described the meaning of the denominators;
  no code or constants were taken from it.
- Unit tests `ycbcr_baked_gains_are_the_denominators_relative_to_green`,
  `ycbcr_samples_lose_the_baked_gains_not_the_as_shot_multipliers`. No recipe
  version key (decoder defect); the app's `ENGINE_VERSION` 69 renews cached
  previews and thumbnails.

## Selected dnglab camera definitions (2026-12-14)

The following files under `data/cameras/` come from dnglab commit
[`eb029e52f24dad9d4f9c78583797a8ccf5c472fc`](https://github.com/dnglab/dnglab/tree/eb029e52f24dad9d4f9c78583797a8ccf5c472fc/rawler/data/cameras)
(GNU LGPL v2.1).

- DNG camera names: Ricoh GR, GR II, GR III, GR IIIx and GR IV Monochrome
  (`ricoh/{gr,grmk2,grmk3,grmk3x,grmk4_monochrome}.toml`), Sigma fp and fp L
  (`sigma/{fp,fpl}.toml`), Leica M11 and SL3
  (`leica/{m11,sl3}.toml`). These definitions supply canonical names;
  the DNG files supply their own sensor and colour data.
- Sony ILX-LR1 (`sony/ilx-lr1.toml`), Canon EOS R6 V (`canon/r6v.toml`)
  and Hasselblad X2D II 100C (`hasselblad/x2d2_100c.toml`).
  Upstream's `unsupported = "missing-samples"` is omitted for the Canon
  and Hasselblad because the vendored camera loader has no such field.
- **Definition only, unverified on real files:** Canon EOS R6 V,
  Hasselblad X2D II 100C, Leica M11 and SL3. No open sample was found in
  the raw.pixls.us or RawDB catalogues as of 2026-12-14.
- The upstream Leica M10 and SL2 definitions are byte-identical to ours.
  This upstream snapshot has a Ricoh GR IV Monochrome entry. The colour
  GR IV has no entry there.
- Local decode to full-resolution linear RGB passed on 20 CC0 samples.
  [raw.pixls.us](https://raw.pixls.us/) supplied 14 DNGs: Ricoh GR, GR II,
  GR III and GR IIIx, Sigma fp (seven modes) and fp L, Leica M10 and
  SL2. RawDB supplied the [Ricoh GR IV Monochrome](https://rawdb.dnglab.org/sets/Ricoh/GR%20IV%20Monochrome)
  DNG and five [Sony ILX-LR1](https://rawdb.dnglab.org/sets/Sony/ILX-LR1)
  ARWs (compressed, lossless L/M/S and uncompressed).
