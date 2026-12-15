//! Reading a RAW's embedded preview ahead of its mapping, in a few large
//! reads.
//!
//! A grid tile of a never-edited RAW is its embedded camera JPEG, read
//! through a mapping of the file (`file_io::read_file_mapped`). On a
//! network share the mapping's page faults wait for the network one
//! read-around window at a time. Reads through `pread` fill the same page
//! cache the mapping then reads from, so [`read_ahead`] finds where the
//! preview lies with the same container parsers the preview is then read
//! with (`image_loader::FileBytes`, over a probe that reads only the blocks
//! they ask for), reads those ranges in a few large reads, lets rawler's own structure
//! parsers read what its decoder reads for the camera crop through the
//! probe too, and leaves every decode to the mapping: the preview and its
//! pixels are the same as without it. On macOS smbfs over Wi-Fi the reads
//! of 500 never-edited RAWs' tiles went from 26.5–27.6 s to 19.0–19.4 s
//! (the link's throughput) and 1.19 to 1.02 GB (notes:
//! benchmark-results/grd3-2026-11-24). A file whose structure it cannot
//! read within a few reads, or a container it does not know, is read
//! through the mapping alone, as before.
use crate::image_loader::{self, FileBytes};
use image::{DynamicImage, ImageFormat, ImageReader};
use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::fs::File;
use std::io;

/// The probe reads the file in blocks of this size …
const BLOCK: usize = 64 << 10;
/// … the first read being the head of the file, where the structure of
/// TIFF-based RAWs, RAF and the CR3 `moov` box lie (0–96 KB of a CR3,
/// 0–240 KB of a NEF: grd2-2026-11-24) …
const HEAD_BLOCKS: usize = 4;
/// … and gives up locating the preview after this many further reads: a
/// structure spread over more of the file is read through the mapping as
/// before …
const MAX_PROBE_READS: usize = 12;
/// … and reading the rest of the structure rawler's decoder reads after
/// this many more.
const MAX_STRUCTURE_READS: usize = 16;
/// Larger reads are made in parts of this size.
const READ_PART: usize = 4 << 20;
/// The probe keeps at most this many bytes of structure (an ORF's maker
/// note is 1.5 MB); a structure claiming more is left to the mapping.
const MAX_STRUCTURE_BYTES: u64 = 16 << 20;
/// A located range longer than this is no camera preview (a damaged
/// length) and is left to the mapping.
const MAX_RANGE_BYTES: u64 = 64 << 20;

/// What [`read_ahead`] read: the located preview ranges (offset, length;
/// all within the file), and the reads and bytes it took in all.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ReadAhead {
    pub ranges: Vec<(u64, u64)>,
    pub reads: usize,
    pub bytes: u64,
}

/// Run a bounded positional parser on an open file without mapping it.
pub fn probe_file<T>(
    file: &File,
    len: u64,
    parse: impl FnOnce(&dyn FileBytes, ProbeReader<'_, '_>) -> Option<T>,
) -> Option<T> {
    let _guard = SequentialReadAheadOff::new(file);
    let probe = Probe::new(file, len);
    parse(
        &probe,
        ProbeReader {
            probe: &probe,
            at: 0,
        },
    )
    .filter(|_| !probe.failed.get())
}

/// Try the same TIFF JPEG the full-size view passes through for a NEF.
/// Leave a smaller preview and any alternative decoder image to the
/// existing full-source path.
pub fn nef_full_size_preview(
    file: &File,
    len: u64,
    is_full_size: impl FnOnce(u32, u32) -> bool,
) -> Option<Vec<u8>> {
    let size = usize::try_from(len).ok().filter(|&size| size <= 1 << 30)?;
    let _guard = SequentialReadAheadOff::new(file);
    let probe = Probe::new(file, len);
    let sensor_long = rawler::decoders::nef::NefDecoder::preview_sensor_long(
        &mut ProbeReader {
            probe: &probe,
            at: 0,
        },
        size,
    )
    .ok()?;
    let candidates = image_loader::tiff_jpeg_candidate_ranges(&probe)?;
    let jpeg = largest_tiff_preview(&probe, candidates)?;
    let (width, height) = ImageReader::with_format(io::Cursor::new(&jpeg), ImageFormat::Jpeg)
        .into_dimensions()
        .ok()?;
    let orientation = image_loader::tiff_orientation(&probe)?;
    if probe.failed.get() || !is_full_size(width.max(height), sensor_long) {
        return None;
    }
    image_loader::orient_preview_jpeg(jpeg, orientation.unwrap_or(1))
}

/// Reads the byte ranges `file`'s embedded preview and its camera crop are
/// read from (the JPEG, Canon's timed metadata, the structure rawler's
/// decoder parses) into the system's cache, in a few large reads, ahead of
/// the file's mapping reading them. Never fails the caller: an unknown or
/// unreadable structure reads only what the probe read. `len` is the
/// file's length.
pub fn read_ahead(file: &File, len: u64) -> ReadAhead {
    let _guard = SequentialReadAheadOff::new(file);
    let probe = Probe::new(file, len);
    // rawler's parsers panic on some damaged files (`camera_crop`).
    let located = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| located(&probe)))
        .ok()
        .flatten()
        .filter(|_| !probe.failed.get());
    let mut ranges = Vec::new();
    let mut part = Vec::new();
    for (offset, length) in located.unwrap_or_default() {
        // A range past the end of the file is one the parsers do not read
        // either (a truncated or damaged file): left to the mapping.
        let end = offset.saturating_add(length);
        if offset < end && end <= len && length <= MAX_RANGE_BYTES {
            ranges.push((offset, length));
            probe.read_through(offset, end, &mut part);
        }
    }
    if !probe.failed.get() {
        probe.limit.set(probe.reads.get() + MAX_STRUCTURE_READS);
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| read_structure(&probe)));
    }
    ReadAhead {
        ranges,
        reads: probe.reads.get(),
        bytes: probe.bytes.get(),
    }
}

/// A RAW's embedded camera preview for a tile, read without a mapping
/// ([`tile_preview`]).
#[derive(Debug)]
pub struct TilePreview {
    pub pixels: TilePixels,
    /// The orientation (1–8) to turn it by: the JPEG's own EXIF for a RAF,
    /// the file's first IFD for a TIFF-based RAW (`exif_orientation`).
    pub orientation: Option<u16>,
    /// Reads and bytes it took in all.
    pub reads: usize,
    pub bytes: u64,
}

#[derive(Debug)]
pub enum TilePixels {
    /// The JPEG's bytes as stored, for DCT-scaled decoding.
    Jpeg(Vec<u8>),
    /// The decoded first image of a DNG with no sufficiently large JPEG.
    Tiff(DynamicImage),
}

/// The embedded preview a tile of `min_side` pixels on its short side is made
/// from, chosen as the import dialog's preview of the mapped file chooses
/// it (`file_management::quick_source_preview`): of a TIFF-based RAW the
/// smallest JPEG (not lossless raw data) whose short side is at least half
/// of `min_side`, else a RAF's JPEG, a Panasonic RW2's JPEG (the one its
/// full read takes) or a CR3's PRVW preview when large enough, else its
/// preview track's JPEG (`cr3_tile_ranges`). When a DNG has no qualifying
/// JPEG, try its small TIFF first image. Reads only the file's head, the
/// structure the parsers ask for and the preview pixels, in a few reads through
/// `pread`, never a mapping: on a memory card a mapping read after the card
/// is pulled kills the app (SIGBUS), so there the whole file was read
/// before (33 MB of an X100V RAF for its 4.6 MB JPEG, notes:
/// benchmark-results/impv1-2026-12-05 and impv2-2026-12-06). `None` for
/// other containers (an ORF's maker-note JPEG: [`orf_head`]), a TIFF
/// without a usable preview, a structure needing more reads than the
/// probe allows, or a failed read: the caller reads the file as before.
pub fn tile_preview(file: &File, len: u64, min_side: u32) -> Option<TilePreview> {
    let _guard = SequentialReadAheadOff::new(file);
    let probe = Probe::new(file, len);
    let found = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if let Some(candidates) = image_loader::tiff_jpeg_candidate_ranges(&probe) {
            let within = |&(offset, length): &(u64, u64)| {
                offset.checked_add(length).is_some_and(|end| end <= len)
            };
            let large_enough = |jpeg: &[u8]| {
                image::ImageReader::with_format(
                    std::io::Cursor::new(jpeg),
                    image::ImageFormat::Jpeg,
                )
                .into_dimensions()
                .is_ok_and(|(w, h)| w.min(h) >= min_side / 2)
            };
            // Candidates come largest first: the smallest that suffices.
            for (offset, length) in candidates.into_iter().filter(within).rev() {
                if image_loader::lossless_jpeg_at(&probe, offset as usize, length as usize) {
                    continue;
                }
                let jpeg = probe.preview_jpeg((offset, length))?;
                if large_enough(&jpeg) {
                    let orientation = image_loader::tiff_orientation(&probe).flatten();
                    return Some((TilePixels::Jpeg(jpeg), orientation));
                }
            }
            let image = small_dng_thumbnail(&probe)?;
            let orientation = image_loader::tiff_orientation(&probe).flatten();
            return Some((TilePixels::Tiff(image), orientation));
        }
        if let Some((offset, length)) = image_loader::raf_jpeg_range(&probe) {
            let jpeg = probe.preview_jpeg((offset as u64, length as u64))?;
            let orientation = image_loader::exif_orientation(&jpeg);
            return Some((TilePixels::Jpeg(jpeg), orientation));
        }
        if let Some((range, orientation)) = rw2_jpeg(&probe) {
            return Some((TilePixels::Jpeg(probe.preview_jpeg(range)?), orientation));
        }
        let (ranges, orientation) = cr3_tile_ranges(&probe, min_side)?;
        // The first range that holds a JPEG (a preview track of an HDR
        // photograph holds HEIF: left to the full read).
        let jpeg = ranges.into_iter().find_map(|range| {
            probe
                .preview_jpeg(range)
                .filter(|jpeg| jpeg.starts_with(&[0xFF, 0xD8]))
        })?;
        Some((TilePixels::Jpeg(jpeg), orientation))
    }))
    .ok()
    .flatten()
    .filter(|_| !probe.failed.get())?;
    Some(TilePreview {
        pixels: found.0,
        orientation: found.1,
        reads: probe.reads.get(),
        bytes: probe.bytes.get(),
    })
}

/// The fitted import loupe's camera JPEG and the bytes read to obtain it.
pub struct LoupePreview {
    pub jpeg: Vec<u8>,
    pub bytes: u64,
}

/// Read a viewable embedded JPEG without reading the full sensor payload. TIFF
/// candidates use the same priority as the full read. For CR3 use the
/// full-size preview track, not the smaller PRVW tile. ORF passthrough
/// requires the complete maker note so the original framing can be checked.
pub fn loupe_preview(file: &File, len: u64, min_long_side: u32) -> Option<LoupePreview> {
    let _guard = SequentialReadAheadOff::new(file);
    let probe = Probe::new(file, len);
    let long_side = |jpeg: &[u8]| {
        ImageReader::with_format(io::Cursor::new(jpeg), ImageFormat::Jpeg)
            .into_dimensions()
            .ok()
            .map(|(w, h)| w.max(h))
    };
    let jpeg = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let (jpeg, orientation) =
            if let Some((offset, length)) = image_loader::raf_jpeg_range(&probe) {
                let jpeg = probe.preview_jpeg((offset as u64, length as u64))?;
                let orientation = image_loader::exif_orientation(&jpeg);
                (jpeg, orientation)
            } else if let Some(candidates) = image_loader::tiff_jpeg_candidate_ranges(&probe) {
                let jpeg = largest_tiff_preview(&probe, candidates)?;
                (jpeg, image_loader::tiff_orientation(&probe).flatten())
            } else if let Some((range, orientation)) = rw2_jpeg(&probe) {
                (probe.preview_jpeg(range)?, orientation)
            } else if image_loader::orf_preview_parts(&probe).is_some() {
                let head = orf_header(&probe)?;
                rawtonic_rawdecode::capture_info::maker_note_slice(&head)?;
                let (jpeg, orientation) = image_loader::orf_embedded_jpeg(&head)?;
                (jpeg.to_vec(), orientation)
            } else {
                let bmff = probe_cr3(&probe)?;
                (
                    probe.preview_jpeg(cr3_preview_track(&bmff)?)?,
                    cr3_orientation(&bmff),
                )
            };
        (long_side(&jpeg)? >= min_long_side).then_some(())?;
        image_loader::orient_preview_jpeg(
            jpeg,
            orientation.filter(|o| (1..=8).contains(o)).unwrap_or(1),
        )
    }))
    .ok()
    .flatten()
    .filter(|_| !probe.failed.get())?;
    Some(LoupePreview {
        jpeg,
        bytes: probe.bytes.get(),
    })
}

fn largest_tiff_preview(probe: &Probe, candidates: Vec<Range>) -> Option<Vec<u8>> {
    for (offset, length) in candidates {
        if length == 0 || offset.checked_add(length)? > probe.len {
            continue;
        }
        if image_loader::lossless_jpeg_at(
            probe,
            usize::try_from(offset).ok()?,
            usize::try_from(length).ok()?,
        ) {
            continue;
        }
        // An unreadable candidate could be the original's preferred preview.
        let jpeg = probe.preview_jpeg((offset, length))?;
        if ImageReader::with_format(io::Cursor::new(&jpeg), ImageFormat::Jpeg)
            .into_dimensions()
            .is_ok()
        {
            return Some(jpeg);
        }
    }
    None
}

/// Decode the same small TIFF first image as the full-read fallback.
fn small_dng_thumbnail(probe: &Probe) -> Option<DynamicImage> {
    let ifd = Ifd0::new(probe)?;
    // DNGVersion is four BYTE values in IFD0.
    matches!(ifd.entry(50706)?, (1, 4, _)).then_some(())?;
    let reader = || {
        ImageReader::with_format(
            io::BufReader::new(ProbeReader { probe, at: 0 }),
            ImageFormat::Tiff,
        )
    };
    let (width, height) = reader().into_dimensions().ok()?;
    (width.max(height) <= 1024).then_some(())?;
    reader().decode().ok()
}

/// Reads through the probe what rawler's decoder parses of the file's
/// structure, for the camera crop (`camera_crop::crops_in`) and the
/// preview of formats it gives: the whole TIFF tree with its values (an
/// ORF's 1.5 MB maker note, a Panasonic RW2's JPEG) or a RAF's tag block
/// and raw-data IFD (`decoders::raf::parse_raf`; its first TIFF lies in the
/// JPEG). A CR3's boxes were read in locating its preview.
fn read_structure(probe: &Probe) {
    let mut reader = ProbeReader { probe, at: 0 };
    if image_loader::raf_jpeg_range(probe).is_some() {
        let word = |at| bytes_at::<4>(probe, at).map(u32::from_be_bytes);
        if let (Some(tags), Some(length)) = (word(92), word(96))
            && u64::from(length) <= MAX_RANGE_BYTES
            && let Some(end) = u64::from(tags)
                .checked_add(u64::from(length))
                .filter(|&end| end <= probe.len)
        {
            probe.read_through(u64::from(tags), end, &mut Vec::new());
        }
        if let Some(raw) = word(100) {
            let _ = rawler::formats::tiff::IFD::new_root_with_correction(
                &mut reader,
                0,
                raw,
                0,
                10,
                &[rawler::decoders::raf::FujiIFD::FujiIFD as u16],
            );
        }
    } else if matches!(probe.at(0, 2).as_deref(), Some(b"II" | b"MM")) {
        let _ = rawler::formats::tiff::GenericTiffReader::new(&mut reader, 0, 0, None, &[]);
    }
}

/// `N` bytes at `at`.
fn bytes_at<const N: usize>(probe: &Probe, at: usize) -> Option<[u8; N]> {
    probe.at(at, N)?.as_ref().try_into().ok()
}

/// The ranges of the file the embedded preview is read from, found by the
/// parsers `image_loader::embedded_preview_with` reads it with, in its
/// order: a RAF's JPEG, the largest JPEG of a TIFF-based RAW that is not
/// its lossless raw data, an ORF's maker-note JPEG, a CR3's preview track
/// and timed metadata. `None` for other containers (read as before).
fn located(probe: &Probe) -> Option<Vec<(u64, u64)>> {
    let range = |(offset, length): (usize, usize)| (offset as u64, length as u64);
    if let Some(jpeg) = image_loader::raf_jpeg_range(probe) {
        return Some(vec![range(jpeg)]);
    }
    if let Some(candidates) = image_loader::tiff_jpeg_candidate_ranges(probe) {
        // `tiff_jpeg_previews`: candidates within the file, without lossless
        // raw data; the largest one that decodes is the preview.
        let within = |&(offset, length): &(u64, u64)| {
            offset
                .checked_add(length)
                .is_some_and(|end| end <= probe.len)
        };
        for (offset, length) in candidates.into_iter().filter(within) {
            let lossless = image_loader::lossless_jpeg_at(probe, offset as usize, length as usize);
            if probe.failed.get() {
                return None;
            }
            if !lossless {
                return Some(vec![(offset, length)]);
            }
        }
    }
    if let Some(parts) = image_loader::orf_preview_parts(probe) {
        return Some(vec![range(parts.jpeg)]);
    }
    cr3_ranges(probe)
}

/// A CR3's preview JPEG (its first track's first sample: rawler's
/// `Cr3Decoder::full_image`, which its preview falls back to) and the
/// timed metadata its orientation and camera crop are read from (the CTMD
/// track's first sample: `Cr3Decoder::read_ctmd`), found by rawler's own
/// box parser reading through the probe.
fn cr3_ranges(probe: &Probe) -> Option<Vec<(u64, u64)>> {
    let bmff = probe_cr3(probe)?;
    let traks = &bmff.filebox.moov.traks;
    let mut ranges = vec![cr3_preview_track(&bmff)?];
    if let Some((offset, length)) = traks
        .iter()
        .find(|trak| trak.mdia.minf.stbl.stsd.ctmd.is_some())
        .and_then(|trak| trak.mdia.minf.stbl.get_sample_offset(1))
    {
        ranges.push((offset as u64, length as u64));
    }
    Some(ranges)
}

fn probe_cr3(probe: &Probe) -> Option<rawler::formats::bmff::Bmff> {
    (probe.at(4, 8)?.as_ref() == b"ftypcrx ").then_some(())?;
    rawler::formats::bmff::Bmff::new(ProbeReader { probe, at: 0 }).ok()
}

/// Borrow the full-size CR3 camera JPEG from a mapping. This is the track
/// used by rawler's full_image, with the CMT1 orientation used for import.
/// Leave unusual files (including missing orientation) to the full decoder.
pub fn mapped_cr3_preview(bytes: &[u8]) -> Option<(&[u8], u16)> {
    if bytes.get(4..12)? != b"ftypcrx " || std::env::var_os("RAWLER_IGNORE_PREVIEWS").is_some() {
        return None;
    }
    let bmff = rawler::formats::bmff::Bmff::new_buf(bytes).ok()?;
    let (offset, len) = cr3_preview_track(&bmff)?;
    let jpeg = bytes
        .get(usize::try_from(offset).ok()?..usize::try_from(offset.checked_add(len)?).ok()?)?;
    Some((jpeg, cr3_orientation(&bmff)?))
}

fn cr3_preview_track(bmff: &rawler::formats::bmff::Bmff) -> Option<Range> {
    let stbl = &bmff.filebox.moov.traks.first()?.mdia.minf.stbl;
    Some((
        *stbl.co64.as_ref()?.entries.first()?,
        u64::from(*stbl.stsz.sample_sizes.first()?),
    ))
}

/// A byte range of a file: offset, length.
type Range = (u64, u64);

/// The uuid of a CR3's top-level box holding its PRVW preview (a JPEG of
/// 1620 × 1080 on the R-series bodies).
const CR3_PREVIEW_UUID: [u8; 16] = [
    0xea, 0xf4, 0x2b, 0x5e, 0x1c, 0x98, 0x4b, 0x88, 0xb9, 0xfb, 0xb7, 0xdc, 0x40, 0x6e, 0x4d, 0x16,
];

/// The ranges a CR3's tile JPEG is read from, in the order to try them, and
/// the photograph's orientation (its CMT1 box, IFD0: rawler's
/// `Cr3Decoder::raw_metadata`): the PRVW preview when its short side is at
/// least half of `min_side` (the smallest JPEG large enough, as of a
/// TIFF-based RAW), then the preview track's full-size JPEG the full read
/// takes (`cr3_ranges`). `None` for other files.
fn cr3_tile_ranges(probe: &Probe, min_side: u32) -> Option<(Vec<Range>, Option<u16>)> {
    let bmff = probe_cr3(probe)?;
    let track = cr3_preview_track(&bmff)?;
    let orientation = cr3_orientation(&bmff);
    let mut ranges = Vec::new();
    if let Some((range, (width, height))) = cr3_prvw(probe)
        && u32::from(width.min(height)) >= min_side / 2
    {
        ranges.push(range);
    }
    ranges.push(track);
    Some((ranges, orientation))
}

fn cr3_orientation(bmff: &rawler::formats::bmff::Bmff) -> Option<u16> {
    bmff.filebox.moov.cr3desc.as_ref().and_then(|desc| {
        use rawler::formats::tiff::reader::TiffReader;
        match &desc
            .cmt1
            .tiff
            .root_ifd()
            .get_entry(rawler::tags::TiffCommonTag::Orientation)?
            .value
        {
            rawler::formats::tiff::Value::Short(values) => values.first().copied(),
            _ => None,
        }
    })
}

/// A CR3's PRVW JPEG: where it lies and its size as the box states it,
/// from the file's top-level boxes (`uuid` [`CR3_PREVIEW_UUID`]: 8 bytes,
/// then the PRVW box: size, "PRVW", 4 bytes, 2, width, height, 2, the JPEG's
/// length, the JPEG).
fn cr3_prvw(probe: &Probe) -> Option<((u64, u64), (u16, u16))> {
    let u32_at = |at: u64| bytes_at::<4>(probe, at as usize).map(u32::from_be_bytes);
    let u16_at = |at: u64| bytes_at::<2>(probe, at as usize).map(u16::from_be_bytes);
    let mut at = 0u64;
    // The few boxes before the media data (ftyp, moov, uuids, free).
    for _ in 0..16 {
        let size = match u32_at(at)? {
            1 => u64::from_be_bytes(bytes_at::<8>(probe, at as usize + 8)?),
            0 => return None,
            size => u64::from(size),
        };
        let kind = probe.at(at as usize + 4, 4)?;
        if kind.as_ref() == b"mdat" || size < 8 {
            return None;
        }
        if kind.as_ref() == b"uuid" && probe.at(at as usize + 8, 16)?.as_ref() == CR3_PREVIEW_UUID {
            let prvw = at + 24 + 8;
            if probe.at(prvw as usize + 4, 4)?.as_ref() != b"PRVW" {
                return None;
            }
            let (width, height) = (u16_at(prvw + 14)?, u16_at(prvw + 16)?);
            let (jpeg, length) = (prvw + 24, u64::from(u32_at(prvw + 20)?));
            let box_end = at.checked_add(size)?;
            return (jpeg.checked_add(length)? <= box_end)
                .then_some(((jpeg, length), (width, height)));
        }
        at = at.checked_add(size)?;
    }
    None
}

/// A Panasonic RW2's (or Leica RWL's) embedded JPEG, which the full read
/// takes (rawler's `Rw2Decoder::full_image`: IFD0's JpegData, tag 0x2E), and
/// IFD0's orientation (`raw_metadata`). `None` for other files.
fn rw2_jpeg(probe: &Probe) -> Option<((u64, u64), Option<u16>)> {
    if probe.at(0, 4)?.as_ref() != b"IIU\0" {
        return None;
    }
    let ifd = Ifd0::new(probe)?;
    let (_, count, at) = ifd.entry(0x002E)?;
    let offset = ifd.u32(at)?;
    Some(((u64::from(offset), u64::from(count)), ifd.short(0x0112)))
}

/// The first IFD of a TIFF-like RAW: TIFF's own magic, an ORF's ("IIRO",
/// "IISR", "MMOR") or a Panasonic RW2's ("IIU\0").
struct Ifd0<'p, 'f> {
    probe: &'p Probe<'f>,
    little: bool,
    at: usize,
}

impl<'p, 'f> Ifd0<'p, 'f> {
    fn new(probe: &'p Probe<'f>) -> Option<Self> {
        let little = match &bytes_at::<4>(probe, 0)? {
            b"II\x2a\0" | b"IIRO" | b"IISR" | b"IIU\0" => true,
            b"MM\0\x2a" | b"MMOR" => false,
            _ => return None,
        };
        let mut ifd = Ifd0 {
            probe,
            little,
            at: 0,
        };
        ifd.at = ifd.u32(4)? as usize;
        Some(ifd)
    }

    fn u16(&self, at: usize) -> Option<u16> {
        let b = bytes_at::<2>(self.probe, at)?;
        Some(if self.little {
            u16::from_le_bytes(b)
        } else {
            u16::from_be_bytes(b)
        })
    }

    fn u32(&self, at: usize) -> Option<u32> {
        let b = bytes_at::<4>(self.probe, at)?;
        Some(if self.little {
            u32::from_le_bytes(b)
        } else {
            u32::from_be_bytes(b)
        })
    }

    /// `tag`'s type, count and where its value (or its value's offset) lies.
    fn entry(&self, tag: u16) -> Option<(u16, u32, usize)> {
        let count = usize::from(self.u16(self.at)?).min(512);
        (0..count).find_map(|i| {
            let at = self.at + 2 + i * 12;
            (self.u16(at)? == tag).then(|| Some((self.u16(at + 2)?, self.u32(at + 4)?, at + 8)))?
        })
    }

    /// `tag`'s SHORT value.
    fn short(&self, tag: u16) -> Option<u16> {
        match self.entry(tag)? {
            (3, 1.., at) => self.u16(at),
            _ => None,
        }
    }

    /// `tag`'s SHORT or LONG values (at most 4096).
    fn values(&self, tag: u16) -> Option<Vec<u32>> {
        let (kind, count, at) = self.entry(tag)?;
        let (count, size) = (count.min(4096) as usize, if kind == 3 { 2 } else { 4 });
        if !matches!(kind, 3 | 4) || count == 0 {
            return None;
        }
        let at = if count * size <= 4 {
            at
        } else {
            self.u32(at)? as usize
        };
        (0..count)
            .map(|i| match kind {
                3 => self.u16(at + i * 2).map(u32::from),
                _ => self.u32(at + i * 4),
            })
            .collect()
    }
}

/// An ORF's bytes before its sensor data (IFD0's first strip): its
/// structure, maker note and the maker note's preview JPEG, which the full
/// read's preview (`image_loader::orf_embedded_image`) reads from, in one
/// read after the head, never a mapping (the card-safe read of
/// [`tile_preview`]). `None` for other files, a head over
/// `MAX_STRUCTURE_BYTES` or a failed read.
pub fn orf_head(file: &File, len: u64) -> Option<FileHead> {
    let _guard = SequentialReadAheadOff::new(file);
    let probe = Probe::new(file, len);
    image_loader::orf_preview_parts(&probe)?;
    let bytes = orf_header(&probe)?;
    (!probe.failed.get()).then(|| FileHead {
        bytes,
        reads: probe.reads.get(),
        read: probe.bytes.get(),
    })
}

fn orf_header(probe: &Probe) -> Option<Vec<u8>> {
    let end = Ifd0::new(probe)?
        .values(0x0111)?
        .into_iter()
        .min()
        .map(u64::from)
        .filter(|&end| end > 8 && end <= probe.len && end <= MAX_STRUCTURE_BYTES)?;
    Some(probe.at(0, end as usize)?.into_owned())
}

/// The start of a file ([`orf_head`]) and the reads and bytes it took.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileHead {
    pub bytes: Vec<u8>,
    pub reads: usize,
    pub read: u64,
}

/// A file read in `BLOCK`s as the parsers ask for its bytes: the head at
/// once, any other block with one read for each run of missing blocks, up
/// to `limit` reads in all (`MAX_PROBE_READS` after the head at first) and
/// `MAX_STRUCTURE_BYTES` kept. A read it may not or cannot make marks it
/// `failed` (its answers are then incomplete, unlike a `None` for bytes
/// past the end of the file).
struct Probe<'f> {
    file: &'f File,
    len: u64,
    blocks: RefCell<BTreeMap<u64, Vec<u8>>>,
    reads: Cell<usize>,
    bytes: Cell<u64>,
    kept: Cell<u64>,
    limit: Cell<usize>,
    failed: Cell<bool>,
}

impl<'f> Probe<'f> {
    fn new(file: &'f File, len: u64) -> Self {
        let probe = Probe {
            file,
            len,
            blocks: RefCell::default(),
            reads: Cell::new(0),
            bytes: Cell::new(0),
            kept: Cell::new(0),
            limit: Cell::new(1 + MAX_PROBE_READS),
            failed: Cell::new(false),
        };
        probe.fetch(0, HEAD_BLOCKS as u64);
        probe
    }

    /// A bounded preview range within the file.
    fn preview_jpeg(&self, (offset, length): Range) -> Option<Vec<u8>> {
        let end = offset.checked_add(length)?;
        (length > 0 && end <= self.len && length <= MAX_RANGE_BYTES).then_some(())?;
        self.at(usize::try_from(offset).ok()?, length as usize)
            .map(Cow::into_owned)
    }

    /// Reads blocks `first..first + count` (clipped to the file) with one
    /// read per `READ_PART`.
    fn fetch(&self, first: u64, count: u64) {
        let part = (READ_PART / BLOCK) as u64;
        if count > part {
            self.fetch(first, part);
            return self.fetch(first + part, count - part);
        }
        let start = first * BLOCK as u64;
        let end = ((first + count) * BLOCK as u64).min(self.len);
        if start >= end {
            return;
        }
        if self.kept.get() + (end - start) > MAX_STRUCTURE_BYTES {
            self.failed.set(true);
            return;
        }
        let mut data = vec![0; (end - start) as usize];
        if read_exact_at(self.file, &mut data, start).is_err() {
            self.failed.set(true);
            return;
        }
        self.reads.set(self.reads.get() + 1);
        self.bytes.set(self.bytes.get() + data.len() as u64);
        self.kept.set(self.kept.get() + data.len() as u64);
        let mut blocks = self.blocks.borrow_mut();
        for (index, block) in data.chunks(BLOCK).enumerate() {
            blocks.insert(first + index as u64, block.to_vec());
        }
    }

    /// Whether the blocks of `start..end` are read, reading the missing
    /// ones while reads are left.
    fn ensure(&self, start: u64, end: u64) -> bool {
        let blocks = start / BLOCK as u64..end.div_ceil(BLOCK as u64);
        let mut first_missing = None;
        let mut runs = Vec::new();
        {
            let read = self.blocks.borrow();
            for block in blocks.clone() {
                match (read.contains_key(&block), first_missing) {
                    (false, None) => first_missing = Some(block),
                    (true, Some(first)) => {
                        runs.push((first, block - first));
                        first_missing = None;
                    }
                    _ => {}
                }
            }
        }
        if let Some(first) = first_missing {
            runs.push((first, blocks.end - first));
        }
        for (first, count) in runs {
            if self.failed.get() || self.reads.get() >= self.limit.get() {
                self.failed.set(true);
                return false;
            }
            self.fetch(first, count);
        }
        !self.failed.get()
    }

    /// Reads the parts of `start..end` outside its blocks into the system's
    /// cache through `part` (in `READ_PART`s, whatever its limit, keeping
    /// nothing): a located range, which the mapping reads next.
    fn read_through(&self, start: u64, end: u64, part: &mut Vec<u8>) {
        let kept = |at: u64| self.blocks.borrow().contains_key(&(at / BLOCK as u64));
        let block_end = |at: u64| ((at / BLOCK as u64 + 1) * BLOCK as u64).min(end);
        let mut at = start;
        while at < end {
            if kept(at) {
                at = block_end(at);
                continue;
            }
            // The run of blocks not kept from `at`, up to `READ_PART`.
            let mut stop = block_end(at);
            while stop < end && !kept(stop) && stop - at < READ_PART as u64 {
                stop = block_end(stop);
            }
            let stop = stop.min(at + READ_PART as u64);
            part.resize((stop - at) as usize, 0);
            if read_exact_at(self.file, part, at).is_err() {
                return;
            }
            self.reads.set(self.reads.get() + 1);
            self.bytes.set(self.bytes.get() + (stop - at));
            at = stop;
        }
    }
}

impl FileBytes for Probe<'_> {
    fn at(&self, offset: usize, len: usize) -> Option<Cow<'_, [u8]>> {
        let start = offset as u64;
        let end = start.checked_add(len as u64)?;
        if end > self.len || !self.ensure(start, end) {
            return None;
        }
        let read = self.blocks.borrow();
        let mut bytes = Vec::with_capacity(len);
        let mut at = start;
        while at < end {
            let block = at / BLOCK as u64;
            let data = read.get(&block)?;
            let from = (at - block * BLOCK as u64) as usize;
            let to = ((end - block * BLOCK as u64) as usize).min(data.len());
            bytes.extend_from_slice(data.get(from..to)?);
            at = block * BLOCK as u64 + to as u64;
        }
        Some(Cow::Owned(bytes))
    }
}

/// The probe as a reader, for rawler's box and TIFF parsers.
pub struct ProbeReader<'p, 'f> {
    probe: &'p Probe<'f>,
    at: u64,
}

impl io::Read for ProbeReader<'_, '_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        // All of a large value at once: one read of its missing blocks.
        let left = self.probe.len.saturating_sub(self.at);
        let size = (buf.len() as u64).min(left).min(READ_PART as u64) as usize;
        if size == 0 {
            return Ok(0);
        }
        let bytes = self
            .probe
            .at(self.at as usize, size)
            .ok_or_else(|| io::Error::other("not read ahead"))?;
        buf[..size].copy_from_slice(&bytes);
        self.at += size as u64;
        Ok(size)
    }
}

impl io::Seek for ProbeReader<'_, '_> {
    fn seek(&mut self, to: io::SeekFrom) -> io::Result<u64> {
        let at = match to {
            io::SeekFrom::Start(at) => Some(at),
            io::SeekFrom::End(by) => self.probe.len.checked_add_signed(by),
            io::SeekFrom::Current(by) => self.at.checked_add_signed(by),
        };
        self.at = at.ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        Ok(self.at)
    }
}

/// The system's own read-ahead of `file` off while the ranges are read,
/// back on when dropped (before the mapping reads). macOS's SMB client
/// takes a read right after the previous one (the head, then a preview
/// starting where it ends) as a sequential read and reads up to as much
/// again beyond it: 3.4 instead of 2.2 MB per file of a share's folder
/// (notes: benchmark-results/grd3-2026-11-24). Linux reads on the same way
/// (with `formats::raster_content_type`'s read): 11.0 instead of 4.2 MB per
/// X100V RAF for its tile JPEG (notes: benchmark-results/impv1-2026-12-05).
struct SequentialReadAheadOff<'f> {
    file: &'f File,
}

impl<'f> SequentialReadAheadOff<'f> {
    fn new(file: &'f File) -> Self {
        crate::file_io::set_read_ahead(file, false);
        SequentialReadAheadOff { file }
    }
}

impl Drop for SequentialReadAheadOff<'_> {
    fn drop(&mut self) {
        crate::file_io::set_read_ahead(self.file, true);
    }
}

/// Fills `buf` from `file` at `offset` without moving a cursor the mapping
/// would use (it uses none).
fn read_exact_at(file: &File, buf: &mut [u8], offset: u64) -> io::Result<()> {
    #[cfg(unix)]
    {
        std::os::unix::fs::FileExt::read_exact_at(file, buf, offset)
    }
    #[cfg(windows)]
    {
        let (mut done, mut at) = (0, offset);
        while done < buf.len() {
            match std::os::windows::fs::FileExt::seek_read(file, &mut buf[done..], at)? {
                0 => return Err(io::ErrorKind::UnexpectedEof.into()),
                n => {
                    done += n;
                    at += n as u64;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image_loader::private_preview_tests::{orf_with_jpeg, raf_with_jpeg};
    use std::io::Cursor;

    fn jpeg(width: u32, height: u32) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(width, height)
            .write_to(&mut out, image::ImageFormat::Jpeg)
            .unwrap();
        out.into_inner()
    }

    /// `bytes` written to a file, and what `read_ahead` read of it.
    fn read_ahead_of(bytes: &[u8]) -> ReadAhead {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("photo.raw");
        std::fs::write(&path, bytes).unwrap();
        let file = File::open(&path).unwrap();
        read_ahead(&file, bytes.len() as u64)
    }

    /// Where `part` (a slice of `whole`) lies in it.
    fn range_of(whole: &[u8], part: &[u8]) -> (u64, u64) {
        let offset = part.as_ptr() as usize - whole.as_ptr() as usize;
        (offset as u64, part.len() as u64)
    }

    /// The bytes read for a file of `len` bytes: the head's and the
    /// `structure`'s blocks (kept by the probe), and the parts of `ranges`
    /// outside them (read through).
    fn read_for(structure: &[(u64, u64)], ranges: &[(u64, u64)], len: u64) -> u64 {
        let block = BLOCK as u64;
        let mut blocks: std::collections::BTreeSet<u64> = (0..HEAD_BLOCKS as u64).collect();
        for &(offset, length) in structure {
            blocks.extend(offset / block..(offset + length).div_ceil(block));
        }
        let kept: u64 = blocks
            .iter()
            .map(|b| ((b + 1) * block).min(len).saturating_sub(b * block))
            .sum();
        let outside: u64 = ranges
            .iter()
            .flat_map(|&(offset, length)| offset..offset + length)
            .filter(|at| !blocks.contains(&(at / block)))
            .count() as u64;
        kept + outside
    }

    /// A file of `len` bytes (sparse beyond `bytes`).
    fn read_ahead_of_sparse(bytes: &[u8], len: u64) -> ReadAhead {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("photo.raw");
        std::fs::write(&path, bytes).unwrap();
        let file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        file.set_len(len).unwrap();
        let file = File::open(&path).unwrap();
        read_ahead(&file, len)
    }

    #[test]
    fn a_raf_preview_is_read_with_one_read_beyond_the_head() {
        let preview = jpeg(64, 48);
        let mut raf = raf_with_jpeg(&preview);
        // The JPEG 300 KB into the file, then 3 MB of raw data.
        let at = 300 << 10;
        let header_end = raf.len() - preview.len();
        raf.truncate(header_end);
        raf[84..88].copy_from_slice(&(at as u32).to_be_bytes());
        raf.resize(at, 0);
        raf.extend_from_slice(&preview);
        raf.resize(raf.len() + (3 << 20), 7);
        let expected = range_of(&raf, image_loader::raf_embedded_jpeg(&raf).unwrap());

        let done = read_ahead_of(&raf);
        assert_eq!(done.ranges, vec![expected]);
        // The head, then the JPEG past it: two reads, not the raw data.
        assert_eq!(done.reads, 2);
        assert_eq!(done.bytes, read_for(&[], &done.ranges, raf.len() as u64));
    }

    /// A little-endian TIFF RAW: IFD0 (orientation) with two SubIFDs, a
    /// lossless JPEG raw strip (larger) and a baseline JPEG preview, at
    /// `raw_at` and `preview_at`, padded to `len`.
    fn tiff_with(preview: &[u8], raw_at: usize, preview_at: usize, len: usize) -> (Vec<u8>, usize) {
        let entry = |tag: u16, kind: u16, count: u32, value: u32| {
            let mut out = tag.to_le_bytes().to_vec();
            out.extend(kind.to_le_bytes());
            out.extend(count.to_le_bytes());
            out.extend(value.to_le_bytes());
            out
        };
        let ifd = |entries: Vec<Vec<u8>>| {
            let mut out = (entries.len() as u16).to_le_bytes().to_vec();
            out.extend(entries.concat());
            out.extend(0u32.to_le_bytes());
            out
        };
        // A lossless JPEG (SOF3) of 2 MB.
        let mut raw = vec![
            0xFF, 0xD8, 0xFF, 0xC4, 0x00, 0x04, 0, 0, 0xFF, 0xC3, 0x00, 0x0B,
        ];
        raw.resize(2 << 20, 1);
        let (ifd0, sub_raw, sub_preview, pointers) = (8u32, 200u32, 300u32, 400u32);
        let mut tiff = b"II\x2a\x00".to_vec();
        tiff.extend(ifd0.to_le_bytes());
        tiff.extend(ifd(vec![
            entry(0x0112, 3, 1, 1),
            entry(330, 4, 2, pointers),
        ]));
        tiff.resize(sub_raw as usize, 0);
        tiff.extend(ifd(vec![
            entry(259, 3, 1, 7),
            entry(273, 4, 1, raw_at as u32),
            entry(279, 4, 1, raw.len() as u32),
        ]));
        tiff.resize(sub_preview as usize, 0);
        tiff.extend(ifd(vec![
            entry(259, 3, 1, 6),
            entry(513, 4, 1, preview_at as u32),
            entry(514, 4, 1, preview.len() as u32),
        ]));
        tiff.resize(pointers as usize, 0);
        tiff.extend(sub_raw.to_le_bytes());
        tiff.extend(sub_preview.to_le_bytes());
        tiff.resize(raw_at, 0);
        tiff.extend(&raw);
        tiff.resize(preview_at, 0);
        tiff.extend(preview);
        tiff.resize(len, 3);
        (tiff, raw.len())
    }

    #[test]
    fn a_tiff_preview_is_read_without_the_lossless_raw_data() {
        let preview = jpeg(64, 48);
        let (raw_at, preview_at) = (1 << 20, 4 << 20);
        let (tiff, raw_len) = tiff_with(&preview, raw_at, preview_at, 6 << 20);
        // The parsers take the preview, not the larger raw strip.
        let previews: Vec<_> = image_loader::tiff_jpeg_previews(&tiff).unwrap().collect();
        let expected = range_of(&tiff, previews[0]);
        assert_eq!(expected, (preview_at as u64, preview.len() as u64));
        assert!(image_loader::largest_tiff_jpeg_preview(&tiff).is_some());

        let done = read_ahead_of(&tiff);
        assert_eq!(done.ranges, vec![expected]);
        // The head, one block where the raw strip starts (its frame header
        // says lossless), one where the preview starts (holding all of this
        // small one): not the raw strip's 2 MB.
        assert_eq!(done.reads, 3);
        assert_eq!(done.bytes, ((HEAD_BLOCKS + 2) * BLOCK) as u64);
        assert!(done.bytes < raw_len as u64);
    }

    /// `tile_preview` of `bytes` written to a file.
    fn tile_of(bytes: &[u8], min_side: u32) -> Option<TilePreview> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("photo.raw");
        std::fs::write(&path, bytes).unwrap();
        let file = File::open(&path).unwrap();
        tile_preview(&file, bytes.len() as u64, min_side)
    }

    /// A JPEG of `width` × `height` carrying EXIF `orientation`.
    fn jpeg_with_orientation(width: u32, height: u32, orientation: u16) -> Vec<u8> {
        let plain = jpeg(width, height);
        let mut exif = b"Exif\0\0MM\0\x2a\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01".to_vec();
        exif.extend(orientation.to_be_bytes());
        exif.extend([0, 0, 0, 0, 0, 0]);
        let mut out = plain[..2].to_vec();
        out.extend([0xFF, 0xE1]);
        out.extend(((exif.len() + 2) as u16).to_be_bytes());
        out.extend(exif);
        out.extend(&plain[2..]);
        out
    }

    /// The import grid's tile of a RAF: its JPEG and the JPEG's orientation,
    /// as the slice parsers read them, from the head and the JPEG alone, not
    /// the raw data after it (a card's file was read whole for it).
    #[test]
    fn a_raf_tile_jpeg_is_read_without_the_raw_data() {
        let preview = jpeg_with_orientation(64, 48, 6);
        let mut raf = raf_with_jpeg(&preview);
        let at = 300 << 10;
        raf.truncate(raf.len() - preview.len());
        raf[84..88].copy_from_slice(&(at as u32).to_be_bytes());
        raf.resize(at, 0);
        raf.extend_from_slice(&preview);
        raf.resize(raf.len() + (20 << 20), 7);
        let embedded = image_loader::raf_embedded_jpeg(&raf).unwrap();
        assert_eq!(image_loader::exif_orientation(embedded), Some(6));

        let tile = tile_of(&raf, 320).unwrap();
        assert!(matches!(tile.pixels, TilePixels::Jpeg(jpeg) if jpeg == embedded));
        assert_eq!(tile.orientation, Some(6));
        // The head, then the JPEG past it: two reads, not the 20 MB.
        assert_eq!(tile.reads, 2);
        assert!(tile.bytes < 1 << 20, "{} bytes read", tile.bytes);
    }

    /// Of a TIFF-based RAW the smallest JPEG large enough for the tile (as
    /// `quick_source_preview` takes it) with IFD0's orientation, never the
    /// larger lossless raw strip; none when no JPEG is large enough.
    #[test]
    fn a_tiff_tile_jpeg_is_the_preview_large_enough_with_the_files_orientation() {
        let preview = jpeg(64, 48);
        let (mut tiff, raw_len) = tiff_with(&preview, 1 << 20, 4 << 20, 6 << 20);
        // IFD0's first entry is the orientation: 8 turned.
        tiff[18..20].copy_from_slice(&8u16.to_le_bytes());
        assert_eq!(image_loader::exif_orientation(&tiff), Some(8));

        let tile = tile_of(&tiff, 96).unwrap();
        assert!(matches!(tile.pixels, TilePixels::Jpeg(jpeg) if jpeg == preview));
        assert_eq!(tile.orientation, Some(8));
        assert!(tile.bytes < raw_len as u64, "{} bytes read", tile.bytes);
        // 48 pixels are less than half of a 320 tile: left to the full read.
        assert!(tile_of(&tiff, 320).is_none());
    }

    #[test]
    fn a_dng_tile_reads_its_small_tiff_thumbnail_without_the_raw_data() {
        let strip_at = 1u32 << 20;
        let entries = [
            (254u16, 4u16, 1u32, 1u32), // NewSubfileType, reduced resolution.
            (256, 4, 1, 2),             // ImageWidth.
            (257, 4, 1, 2),             // ImageLength.
            (258, 3, 3, 200),           // BitsPerSample array.
            (259, 3, 1, 1),             // Uncompressed.
            (262, 3, 1, 2),             // RGB.
            (273, 4, 1, strip_at),
            (274, 3, 1, 6),        // Orientation.
            (277, 3, 1, 3),        // SamplesPerPixel.
            (278, 4, 1, 2),        // RowsPerStrip.
            (279, 4, 1, 12),       // StripByteCounts.
            (50706, 1, 4, 0x0401), // DNGVersion.
        ];
        let mut dng = b"II*\0\x08\0\0\0".to_vec();
        dng.extend((entries.len() as u16).to_le_bytes());
        for (tag, kind, count, value) in entries {
            dng.extend(tag.to_le_bytes());
            dng.extend(kind.to_le_bytes());
            dng.extend(count.to_le_bytes());
            dng.extend(value.to_le_bytes());
        }
        dng.extend(0u32.to_le_bytes());
        dng.resize(200, 0);
        dng.extend([8, 0, 8, 0, 8, 0]);
        dng.resize(strip_at as usize, 0);
        dng.extend(0..12);
        dng.resize(8 << 20, 5);

        let expected = image::load_from_memory_with_format(&dng, ImageFormat::Tiff).unwrap();
        let tile = tile_of(&dng, 320).unwrap();
        assert!(matches!(tile.pixels, TilePixels::Tiff(image) if image == expected));
        assert_eq!(tile.orientation, Some(6));
        assert_eq!(tile.reads, 2);
        assert_eq!(tile.bytes, ((HEAD_BLOCKS + 1) * BLOCK) as u64);
    }

    #[test]
    fn other_containers_give_no_tile_jpeg() {
        let mut cr3 = vec![0, 0, 0, 24];
        cr3.extend(b"ftypcrx ");
        cr3.resize(1 << 20, 0);
        assert!(tile_of(&cr3, 320).is_none());
        assert!(tile_of(b"not a raw file", 320).is_none());
    }

    #[test]
    fn an_orf_preview_is_located_by_its_maker_note() {
        let preview = jpeg(64, 48);
        let mut orf = orf_with_jpeg(&preview, b"OLYMPUS\0", 13, 1, None);
        orf.resize(orf.len() + (2 << 20), 5);
        let (jpeg, _) = image_loader::orf_embedded_jpeg(&orf).unwrap();
        let expected = range_of(&orf, jpeg);

        let done = read_ahead_of(&orf);
        assert_eq!(done.ranges, vec![expected]);
        // All within the head: one read, not the 2 MB after it.
        assert_eq!((done.reads, done.bytes), (1, (HEAD_BLOCKS * BLOCK) as u64));
    }

    #[test]
    fn an_orf_maker_note_rawler_reads_is_read_with_one_read() {
        // rawler reads the maker note's whole value for the camera crop: an
        // E-M10's 1.45 MB, up to the raw data. Here 1 MB past the head.
        let preview = jpeg(64, 48);
        let mut orf = orf_with_jpeg(&preview, b"OLYMPUS\0", 13, 1, None);
        let entry = orf
            .windows(4)
            .position(|w| w == [0x7C, 0x92, 7, 0])
            .unwrap();
        let note = u32::from_le_bytes(orf[entry + 8..entry + 12].try_into().unwrap()) as u64;
        let note_len = (1u64 << 20) + 1000;
        orf[entry + 4..entry + 8].copy_from_slice(&(note_len as u32).to_le_bytes());
        orf.resize(4 << 20, 5);
        let done = read_ahead_of(&orf);
        assert_eq!(done.ranges.len(), 1);
        // The head, then the rest of the note: not the raw data after it.
        assert_eq!(done.reads, 2);
        assert_eq!(
            done.bytes,
            read_for(&[(note, note_len)], &[], orf.len() as u64)
        );
    }

    #[test]
    fn a_raf_tag_block_and_raw_ifd_are_read_with_one_read_each() {
        let preview = jpeg(64, 48);
        let mut raf = raf_with_jpeg(&preview);
        let (tags, tags_len, raw) = (400u32 << 10, 20u32 << 10, 1u32 << 20);
        raf[92..96].copy_from_slice(&tags.to_be_bytes());
        raf[96..100].copy_from_slice(&tags_len.to_be_bytes());
        raf[100..104].copy_from_slice(&raw.to_be_bytes());
        raf.resize(tags as usize, 0);
        raf.extend(1u32.to_be_bytes());
        raf.resize(raw as usize, 0);
        // The raw data's TIFF: one IFD with the raw image's width.
        raf.extend(b"MM\0\x2a\0\0\0\x08\0\x01\xf0\x01\0\x04\0\0\0\x01\0\0\x10\0\0\0\0\0");
        raf.resize(8 << 20, 6);
        let done = read_ahead_of(&raf);
        assert_eq!(done.ranges, vec![(148, preview.len() as u64)]);
        // The head (with the JPEG), the tag block, the raw data's IFD.
        assert_eq!(done.reads, 3);
        // The tag block read through, the IFD's block kept.
        let read = read_for(
            &[(raw as u64, 26)],
            &[(tags as u64, tags_len as u64)],
            raf.len() as u64,
        );
        assert_eq!(done.bytes, read);
    }

    #[test]
    fn a_jpeg_in_a_tiff_tag_value_is_read_with_the_structure() {
        // A Panasonic RW2's preview is its IFD0's JpgFromRaw (0x2E) value,
        // which rawler reads with the TIFF tree.
        let preview = jpeg(64, 48);
        let at = 1u32 << 20;
        let mut rw2 = b"IIU\0\x08\0\0\0\x01\0\x2e\0\x07\0".to_vec();
        rw2.extend((preview.len() as u32).to_le_bytes());
        rw2.extend(at.to_le_bytes());
        rw2.extend(0u32.to_le_bytes());
        rw2.resize(at as usize, 0);
        rw2.extend(&preview);
        rw2.resize(3 << 20, 4);
        let done = read_ahead_of(&rw2);
        assert_eq!(done.ranges, Vec::new());
        assert_eq!(done.reads, 2);
        assert_eq!(
            done.bytes,
            read_for(&[(at as u64, preview.len() as u64)], &[], rw2.len() as u64)
        );
    }

    #[test]
    fn a_damaged_length_reads_no_more_than_the_caps() {
        // A RAF whose JPEG claims 100 MB: no camera preview, left to the
        // mapping.
        let mut raf = raf_with_jpeg(&jpeg(8, 8));
        raf[88..92].copy_from_slice(&(100u32 << 20).to_be_bytes());
        let done = read_ahead_of_sparse(&raf, 101 << 20);
        assert_eq!(done.ranges, Vec::new());
        assert_eq!((done.reads, done.bytes), (1, (HEAD_BLOCKS * BLOCK) as u64));
        // A TIFF tag value claiming 40 MB: the probe keeps at most
        // `MAX_STRUCTURE_BYTES` and then stops.
        let mut tiff = b"II\x2a\0\x08\0\0\0\x01\0\x2e\0\x07\0".to_vec();
        tiff.extend((40u32 << 20).to_le_bytes());
        tiff.extend((1u32 << 20).to_le_bytes());
        tiff.extend(0u32.to_le_bytes());
        let done = read_ahead_of_sparse(&tiff, 48 << 20);
        assert!(done.bytes <= (HEAD_BLOCKS * BLOCK) as u64 + MAX_STRUCTURE_BYTES);
    }

    #[test]
    fn a_range_past_the_end_of_the_file_is_not_read() {
        // A truncated RAF: its JPEG (3 MB from 148) and its tag block
        // (1 MB from 1.5 MB) end past the 2 MB file. The parsers read
        // neither; clipped, both would be under the caps.
        let mut raf = raf_with_jpeg(&jpeg(8, 8));
        raf[88..92].copy_from_slice(&(3u32 << 20).to_be_bytes());
        raf[92..96].copy_from_slice(&(3u32 << 19).to_be_bytes());
        raf[96..100].copy_from_slice(&(1u32 << 20).to_be_bytes());
        raf.resize(2 << 20, 3);
        assert!(image_loader::raf_embedded_jpeg(&raf).is_none());
        let done = read_ahead_of(&raf);
        assert_eq!(done.ranges, Vec::new());
        assert_eq!((done.reads, done.bytes), (1, (HEAD_BLOCKS * BLOCK) as u64));
    }

    /// An ISO BMFF box.
    fn boxed(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut out = ((payload.len() + 8) as u32).to_be_bytes().to_vec();
        out.extend(kind);
        out.extend(payload);
        out
    }

    /// A full box (version 0, no flags).
    fn full(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        boxed(kind, &[&[0u8; 4][..], payload].concat())
    }

    /// A track whose one sample of `size` bytes lies at `offset`; `ctmd`
    /// marks it as Canon's timed metadata track.
    fn trak(offset: u64, size: u32, ctmd: bool) -> Vec<u8> {
        let mut stsd = 1u32.to_be_bytes().to_vec();
        if ctmd {
            // Reserved, data reference index, no records.
            stsd.extend(boxed(b"CTMD", &[0u8; 12]));
        }
        let stbl = [
            full(b"stsd", &stsd),
            full(b"stts", &0u32.to_be_bytes()),
            full(b"stsc", &[1u32, 1, 1, 1].map(u32::to_be_bytes).concat()),
            full(b"stsz", &[0u32, 1, size].map(u32::to_be_bytes).concat()),
            full(
                b"co64",
                &[&1u32.to_be_bytes()[..], &offset.to_be_bytes()].concat(),
            ),
        ]
        .concat();
        let minf = [boxed(b"dinf", &[]), boxed(b"stbl", &stbl)].concat();
        let mdia = [
            full(b"mdhd", &[0u8; 20]),
            full(b"hdlr", &[]),
            boxed(b"minf", &minf),
        ]
        .concat();
        boxed(
            b"trak",
            &[full(b"tkhd", &[]), boxed(b"mdia", &mdia)].concat(),
        )
    }

    /// A CR3: ftyp, moov with the preview track and the CTMD track, an mdat
    /// holding the preview JPEG at `preview_at` and 100 KB of metadata at
    /// its end, `len` bytes in all.
    fn cr3_with(preview: &[u8], preview_at: usize, len: usize) -> (Vec<u8>, (u64, u64)) {
        cr3_with_prvw(preview, preview_at, None, len)
    }

    /// `cr3_with` and, with `prvw` (a JPEG and the size its box states), a
    /// PRVW preview box after the moov box.
    fn cr3_with_prvw(
        preview: &[u8],
        preview_at: usize,
        prvw: Option<(&[u8], (u16, u16))>,
        len: usize,
    ) -> (Vec<u8>, (u64, u64)) {
        let ftyp = boxed(b"ftyp", b"crx \0\0\0\x01crx isom");
        let ctmd = ((len - (100 << 10)) as u64, 100 << 10);
        let moov = boxed(
            b"moov",
            &[
                full(b"mvhd", &[0u8; 16]),
                trak(preview_at as u64, preview.len() as u32, false),
                trak(ctmd.0, ctmd.1 as u32, true),
            ]
            .concat(),
        );
        let mut cr3 = [ftyp, moov].concat();
        if let Some((jpeg, (width, height))) = prvw {
            let mut inner = (24 + jpeg.len() as u32).to_be_bytes().to_vec();
            inner.extend(b"PRVW\0\0\0\0\0\x01");
            inner.extend(width.to_be_bytes());
            inner.extend(height.to_be_bytes());
            inner.extend(1u16.to_be_bytes());
            inner.extend((jpeg.len() as u32).to_be_bytes());
            inner.extend(jpeg);
            let mut uuid = (24 + 8 + inner.len() as u32).to_be_bytes().to_vec();
            uuid.extend(b"uuid");
            uuid.extend(CR3_PREVIEW_UUID);
            uuid.extend([0, 0, 0, 0, 0, 0, 0, 1]);
            uuid.extend(inner);
            cr3.extend(uuid);
        }
        let mdat_len = len - cr3.len();
        cr3.extend((mdat_len as u32).to_be_bytes());
        cr3.extend(b"mdat");
        cr3.resize(preview_at, 9);
        cr3.extend(preview);
        cr3.resize(len, 8);
        (cr3, ctmd)
    }

    #[test]
    fn a_cr3_preview_and_its_timed_metadata_are_located_by_its_boxes() {
        let preview = jpeg(64, 48);
        let (preview_at, len) = (300 << 10, 8 << 20);
        let (cr3, ctmd) = cr3_with(&preview, preview_at, len);
        // rawler reads the same boxes from the whole file.
        let bmff = rawler::formats::bmff::Bmff::new_buf(&cr3).unwrap();
        assert_eq!(bmff.filebox.moov.traks.len(), 2);
        // A track alone gives no orientation. Let rawler check metadata.
        assert!(mapped_cr3_preview(&cr3).is_none());

        let done = read_ahead_of(&cr3);
        assert_eq!(
            done.ranges,
            vec![(preview_at as u64, preview.len() as u64), ctmd]
        );
        // The head (ftyp, moov, mdat's header), the preview, the metadata.
        assert_eq!(done.reads, 3);
        assert_eq!(done.bytes, read_for(&[], &done.ranges, len as u64));
    }

    /// The import grid's tile of a CR3: its PRVW preview (1620 × 1080 on
    /// the R bodies, the smallest JPEG large enough) from the head alone, not
    /// the preview track's full-size JPEG the full read decoded, which it
    /// still takes where the PRVW is too small.
    #[test]
    fn a_cr3_tile_jpeg_is_its_prvw_preview_when_large_enough() {
        let (track, prvw) = (jpeg(640, 480), jpeg(320, 240));
        let (cr3, _) = cr3_with_prvw(&track, 3 << 20, Some((&prvw, (320, 240))), 30 << 20);
        let tile = tile_of(&cr3, 320).unwrap();
        assert!(matches!(tile.pixels, TilePixels::Jpeg(jpeg) if jpeg == prvw));
        // Everything within the head: one read of the 30 MB.
        assert_eq!((tile.reads, tile.bytes), (1, (HEAD_BLOCKS * BLOCK) as u64));
        // A PRVW of less than half the tile: the track's JPEG, read alone.
        let tile = tile_of(&cr3, 640).unwrap();
        assert!(matches!(tile.pixels, TilePixels::Jpeg(jpeg) if jpeg == track));
        assert!(tile.bytes < 1 << 20, "{} bytes read", tile.bytes);
        // No PRVW at all: the track's JPEG.
        let (cr3, _) = cr3_with(&track, 3 << 20, 30 << 20);
        assert!(
            matches!(tile_of(&cr3, 320).unwrap().pixels, TilePixels::Jpeg(jpeg) if jpeg == track)
        );
        // A PRVW box whose JPEG would run past it: the track's JPEG.
        let (mut cr3, _) = cr3_with_prvw(&track, 3 << 20, Some((&prvw, (320, 240))), 30 << 20);
        let at = cr3.windows(4).position(|w| w == b"PRVW").unwrap();
        cr3[at + 16..at + 20].copy_from_slice(&(1u32 << 20).to_be_bytes());
        assert!(
            matches!(tile_of(&cr3, 320).unwrap().pixels, TilePixels::Jpeg(jpeg) if jpeg == track)
        );
    }

    /// A Panasonic RW2: "IIU\0", IFD0 with the orientation and the JPEG
    /// (JpegData, 0x2E) at `jpeg_at`, padded to `len` with raw data.
    fn rw2_with(jpeg: &[u8], jpeg_at: usize, orientation: u16, len: usize) -> Vec<u8> {
        let mut rw2 = b"IIU\0\x08\0\0\0".to_vec();
        rw2.extend(2u16.to_le_bytes());
        for (tag, kind, count, value) in [
            (0x002Eu16, 7u16, jpeg.len() as u32, jpeg_at as u32),
            (0x0112, 3, 1, u32::from(orientation)),
        ] {
            rw2.extend(tag.to_le_bytes());
            rw2.extend(kind.to_le_bytes());
            rw2.extend(count.to_le_bytes());
            rw2.extend(value.to_le_bytes());
        }
        rw2.extend(0u32.to_le_bytes());
        rw2.resize(jpeg_at, 0);
        rw2.extend(jpeg);
        rw2.resize(len, 4);
        rw2
    }

    /// The import grid's tile of a RW2: its embedded JPEG (the one rawler's
    /// decoder gives the full read) and IFD0's orientation, read without the
    /// raw data after it.
    #[test]
    fn a_rw2_tile_jpeg_is_read_without_the_raw_data() {
        let preview = jpeg(320, 240);
        let rw2 = rw2_with(&preview, 400 << 10, 6, 20 << 20);
        let tile = tile_of(&rw2, 320).unwrap();
        assert!(matches!(tile.pixels, TilePixels::Jpeg(jpeg) if jpeg == preview));
        assert_eq!(tile.orientation, Some(6));
        // The head, then the JPEG past it: two reads, not the 20 MB.
        assert_eq!(tile.reads, 2);
        assert!(tile.bytes < 1 << 20, "{} bytes read", tile.bytes);
        // A JPEG past the end of the file: left to the full read.
        let mut short = rw2_with(&preview, 400 << 10, 1, 20 << 20);
        short.truncate((400 << 10) + 100);
        assert!(tile_of(&short, 320).is_none());
    }

    /// `orf_head` of `bytes` written to a file.
    fn orf_head_of(bytes: &[u8]) -> Option<FileHead> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("photo.orf");
        std::fs::write(&path, bytes).unwrap();
        let file = File::open(&path).unwrap();
        orf_head(&file, bytes.len() as u64)
    }

    /// An ORF's tile is decoded from its bytes before the sensor data (IFD0's
    /// first strip), the same preview as of the whole file, without the raw
    /// data; a file without strips or with them beyond the cap is left to the
    /// full read.
    #[test]
    fn an_orf_head_ends_where_its_sensor_data_begins() {
        let preview = jpeg(320, 240);
        let mut orf = orf_with_jpeg(&preview, b"OLYMPUS\0", 13, 1, None);
        // IFD0's first entry (the orientation) becomes StripOffsets.
        let strip = orf.len() + 1000;
        orf[10..22].copy_from_slice(
            &[
                &0x0111u16.to_le_bytes()[..],
                &4u16.to_le_bytes(),
                &1u32.to_le_bytes(),
                &(strip as u32).to_le_bytes(),
            ]
            .concat(),
        );
        orf.resize(16 << 20, 5);
        let head = orf_head_of(&orf).unwrap();
        assert_eq!(head.bytes, orf[..strip]);
        assert_eq!(head.reads, 1);
        assert!(head.read < 1 << 20, "{} bytes read", head.read);
        let (from_head, _) = image_loader::orf_embedded_image(&head.bytes).unwrap();
        let (from_file, _) = image_loader::orf_embedded_image(&orf).unwrap();
        assert_eq!(from_head.as_bytes(), from_file.as_bytes());
        // Strips past the cap, or none: no head.
        let mut far = orf.clone();
        far[18..22].copy_from_slice(&((MAX_STRUCTURE_BYTES + 1) as u32).to_le_bytes());
        far.resize(MAX_STRUCTURE_BYTES as usize + (1 << 20), 5);
        assert_eq!(orf_head_of(&far), None);
        let plain = orf_with_jpeg(&preview, b"OLYMPUS\0", 13, 1, None);
        assert_eq!(orf_head_of(&plain), None);
        // Not an ORF.
        assert_eq!(
            orf_head_of(&rw2_with(&preview, 400 << 10, 1, 2 << 20)),
            None
        );
    }

    #[test]
    fn loupe_reads_the_camera_jpeg_without_sensor_data() {
        let jpeg = jpeg_with_orientation(1600, 1200, 6);
        let mut raf = raf_with_jpeg(&jpeg);
        raf.resize(20 << 20, 7);
        let (tiff, _) = tiff_with(&jpeg, 1 << 20, 4 << 20, 6 << 20);
        let prvw = self::jpeg(320, 240);
        let (cr3, _) = cr3_with_prvw(&jpeg, 3 << 20, Some((&prvw, (320, 240))), 30 << 20);
        let rw2 = rw2_with(&jpeg, 400 << 10, 6, 20 << 20);
        let mut orf = orf_with_jpeg(&jpeg, b"OLYMPUS\0", 13, 1, None);
        let strip = orf.len() as u32 + 1000;
        orf[10..22].copy_from_slice(
            &[
                0x0111u16.to_le_bytes().as_slice(),
                &4u16.to_le_bytes(),
                &1u32.to_le_bytes(),
                &strip.to_le_bytes(),
            ]
            .concat(),
        );
        orf.resize(16 << 20, 7);

        let dir = tempfile::tempdir().unwrap();
        for (extension, raw, orientation, same_as_full_read) in [
            ("RAF", raf, 6, true),
            ("DNG", tiff, 1, true),
            ("CR3", cr3, 1, false),
            ("RW2", rw2, 6, false),
            ("ORF", orf, 1, true),
        ] {
            let path = dir.path().join(extension);
            std::fs::write(&path, &raw).unwrap();
            let file = File::open(&path).unwrap();
            let len = file.metadata().unwrap().len();
            let preview = loupe_preview(&file, len, 1280).unwrap();
            println!("{extension}: {len} → {} bytes", preview.bytes);
            assert!(preview.bytes < 1 << 20, "{extension}");
            let expected = image_loader::orient_preview_jpeg(jpeg.clone(), orientation).unwrap();
            assert_eq!(preview.jpeg, expected, "{extension}");
            if same_as_full_read {
                assert_eq!(
                    preview.jpeg,
                    image_loader::priority_embedded_jpeg(&raw).unwrap(),
                    "{extension}"
                );
            }
            assert!(loupe_preview(&file, len, 2000).is_none(), "{extension}");
        }
    }

    #[test]
    fn an_unknown_container_reads_only_the_head() {
        // A Panasonic RW2 starts "IIU\0": read through its mapping as before.
        let mut rw2 = b"IIU\0\x08\0\0\0".to_vec();
        rw2.resize(1 << 20, 2);
        let done = read_ahead_of(&rw2);
        assert_eq!(done.ranges, Vec::new());
        assert_eq!((done.reads, done.bytes), (1, (HEAD_BLOCKS * BLOCK) as u64));
    }

    #[test]
    fn a_structure_spread_over_the_file_is_left_to_the_mapping() {
        // An IFD chain hopping 1 MB further each IFD: the probe stops after
        // its reads and nothing more is read ahead.
        let hops = MAX_PROBE_READS + 4;
        let mut tiff = b"II\x2a\x00".to_vec();
        tiff.extend((1u32 << 20).to_le_bytes());
        for hop in 1..=hops {
            tiff.resize(hop << 20, 0);
            tiff.extend(0u16.to_le_bytes());
            let next = if hop == hops { 0 } else { (hop + 1) << 20 };
            tiff.extend((next as u32).to_le_bytes());
        }
        tiff.resize((hops + 1) << 20, 0);
        let done = read_ahead_of(&tiff);
        assert_eq!(done.ranges, Vec::new());
        assert_eq!(done.reads, 1 + MAX_PROBE_READS);
        assert_eq!(
            done.bytes,
            (HEAD_BLOCKS * BLOCK + MAX_PROBE_READS * BLOCK) as u64
        );
    }

    #[test]
    fn a_preview_read_ahead_leaves_the_mapping_and_its_preview_unchanged() {
        let preview = jpeg(64, 48);
        let (tiff, _) = tiff_with(&preview, 1 << 20, 4 << 20, 6 << 20);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("photo.nef");
        std::fs::write(&path, &tiff).unwrap();
        let (ahead, _) = crate::file_io::read_preview_mapped_with_metadata(&path).unwrap();
        let (plain, _) = crate::file_io::read_file_mapped_with_metadata(&path).unwrap();
        assert_eq!(&ahead[..], &plain[..]);
        let path = path.to_string_lossy();
        let a = image_loader::safe_embedded_preview_fallback(&ahead, &path).unwrap();
        let b = image_loader::safe_embedded_preview_fallback(&plain, &path).unwrap();
        assert_eq!(a.as_bytes(), b.as_bytes());
    }
}
