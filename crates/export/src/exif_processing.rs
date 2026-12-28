use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use crate::formats::is_raw_file;
use crate::output_color_space::OutputColorSpace;
use exif::Exif;
use jiff::Timestamp;
use jiff::civil::DateTime;
use jiff::tz::{AmbiguousOffset, Offset, TimeZone};
use little_exif::endian::Endian;
use little_exif::exif_tag::ExifTag;
use little_exif::filetype::FileExtension;
use little_exif::ifd::ExifTagGroup;
use little_exif::metadata::Metadata;
use little_exif::rational::{iR64, uR64};
use rawler::decoders::RawMetadata;
use rawtonic_engine::lens_detect;
use rawtonic_fs::source_reads;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Serialize, Deserialize, Clone)]
struct CachedExifEntry {
    mtime_ns: u128,
    size: u64,
    data: HashMap<String, String>,
}

struct ExifCacheState {
    cache: HashMap<PathBuf, HashMap<String, CachedExifEntry>>,
    dirty: HashSet<PathBuf>,
    cache_dir: Option<PathBuf>,
}

impl ExifCacheState {
    fn get_cache_file_path(&self, folder: &Path) -> Option<PathBuf> {
        let base_dir = self.cache_dir.as_ref()?;
        let hash = blake3::hash(folder.to_string_lossy().as_bytes())
            .to_hex()
            .to_string();
        Some(base_dir.join(format!("{}.json", hash)))
    }
}

fn get_exif_cache() -> &'static Mutex<ExifCacheState> {
    static EXIF_CACHE: OnceLock<Mutex<ExifCacheState>> = OnceLock::new();
    EXIF_CACHE.get_or_init(|| {
        std::thread::spawn(|| {
            loop {
                std::thread::sleep(Duration::from_secs(3));
                flush_all_dirty_caches();
            }
        });

        Mutex::new(ExifCacheState {
            cache: HashMap::new(),
            dirty: HashSet::new(),
            cache_dir: None,
        })
    })
}

pub fn initialize_cache_dir(cache_dir: PathBuf) {
    let dir = cache_dir.join("exif");
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(mut state) = get_exif_cache().lock() {
        state.cache_dir = Some(dir);
    }
}

pub fn flush_all_dirty_caches() {
    let mut state = match get_exif_cache().lock() {
        Ok(s) => s,
        Err(_) => return,
    };

    let dirty_folders: Vec<PathBuf> = state.dirty.drain().collect();
    let mut to_write = Vec::new();

    for folder in &dirty_folders {
        if let Some(folder_map) = state.cache.get(folder)
            && !folder_map.is_empty()
            && let Some(cache_path) = state.get_cache_file_path(folder)
        {
            to_write.push((cache_path, folder_map.clone()));
        }
    }

    drop(state);

    for (path, map) in to_write {
        if let Ok(json) = serde_json::to_string(&map)
            && let Err(e) = rawtonic_fs::atomic_write(&path, json)
        {
            log::debug!("EXIF cache {} not written: {e}", path.display());
        }
    }
}

pub fn load_rrcache_for_folder(folder: &Path) {
    let mut cache_path = None;

    if let Ok(state) = get_exif_cache().lock() {
        if state.cache.contains_key(folder) {
            return;
        }
        cache_path = state.get_cache_file_path(folder);
    }

    let Some(path) = cache_path else {
        return;
    };

    let loaded_map = if let Ok(content) = std::fs::read_to_string(&path) {
        serde_json::from_str::<HashMap<String, CachedExifEntry>>(&content).unwrap_or_default()
    } else {
        HashMap::new()
    };

    if let Ok(mut state) = get_exif_cache().lock() {
        state
            .cache
            .entry(folder.to_path_buf())
            .or_insert(loaded_map);
    }
}

pub fn get_file_stamp(path: &Path) -> Option<(u128, u64)> {
    let meta = fs::metadata(path).ok()?;
    let mtime_ns = meta
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_nanos();
    Some((mtime_ns, meta.len()))
}

pub fn get_exif_from_rrcache(image_path: &Path) -> Option<HashMap<String, String>> {
    let folder = image_path.parent()?;
    let filename = image_path.file_name()?.to_string_lossy().to_string();

    let (current_mtime, current_size) = get_file_stamp(image_path)?;

    load_rrcache_for_folder(folder);

    let mut state = get_exif_cache().lock().ok()?;
    let folder_map = state.cache.get_mut(folder)?;

    if let Some(entry) = folder_map.get(&filename) {
        if entry.mtime_ns == current_mtime && entry.size == current_size {
            return Some(entry.data.clone());
        }

        folder_map.remove(&filename);
        state.dirty.insert(folder.to_path_buf());
    }

    None
}

pub fn save_exif_to_rrcache(image_path: &Path, exif: HashMap<String, String>) {
    let Some(folder) = image_path.parent() else {
        return;
    };
    let Some(filename) = image_path.file_name() else {
        return;
    };

    let Some((mtime_ns, size)) = get_file_stamp(image_path) else {
        return;
    };

    load_rrcache_for_folder(folder);

    let mut state = match get_exif_cache().lock() {
        Ok(s) => s,
        Err(_) => return,
    };
    let folder_map = state.cache.entry(folder.to_path_buf()).or_default();
    folder_map.insert(
        filename.to_string_lossy().to_string(),
        CachedExifEntry {
            mtime_ns,
            size,
            data: exif,
        },
    );
    state.dirty.insert(folder.to_path_buf());
}

pub fn truncate_large_exif(value: &str) -> String {
    if value.len() <= 500 {
        return value.to_string();
    }

    let mut start_idx = 200;
    while !value.is_char_boundary(start_idx) {
        start_idx -= 1;
    }

    let mut end_idx = value.len() - 200;
    while !value.is_char_boundary(end_idx) {
        end_idx += 1;
    }

    if start_idx < end_idx {
        let start_str = &value[..start_idx];
        let end_str = &value[end_idx..];
        return format!("{}...{}", start_str, end_str);
    }

    value.to_string()
}

pub fn to_ur64(val: &exif::Rational) -> uR64 {
    uR64 {
        nominator: val.num,
        denominator: val.denom,
    }
}

pub fn to_ir64(val: &exif::SRational) -> iR64 {
    iR64 {
        nominator: val.num,
        denominator: val.denom,
    }
}

pub fn clean_creation_datetime_str(s: &str) -> &str {
    s.trim().trim_matches('"').trim_matches('\'').trim()
}

pub fn fmt_date_str(s: String) -> String {
    if let Some(dt) = parse_creation_datetime(&s) {
        return dt.strftime("%Y-%m-%d %H:%M:%S").to_string();
    }
    clean_creation_datetime_str(&s).to_string()
}

/// EXIF date fields need "YYYY:MM:DD HH:MM:SS"; sidecar values use dashes for
/// display, and readers such as ImageIO drop dates in that form.
pub fn exif_datetime(s: &str) -> String {
    match parse_creation_datetime(s) {
        Some(dt) => {
            let mut text = dt.strftime("%Y:%m:%d %H:%M:%S").to_string();
            // A leap second stays one: jiff reads `:60` as `:59`, chrono
            // kept it (DEPC1).
            if dt.second() == 59 && leap_second(clean_creation_datetime_str(s)) {
                text.replace_range(text.len() - 2.., "60");
            }
            text
        }
        None => clean_creation_datetime_str(s).to_string(),
    }
}

/// `text` (a date and time) says second 60.
fn leap_second(text: &str) -> bool {
    text.split([' ', 'T'])
        .nth(1)
        .and_then(|time| time.split(':').nth(2))
        .is_some_and(|seconds| seconds.get(..2) == Some("60"))
}

pub fn normalize_creation_datetime(s: &str) -> Option<String> {
    let normalized = s.replace('T', " ");
    let (date, time) = normalized.split_once(' ')?;
    Some(format!("{} {}", date.replace(':', "-"), time))
}

pub fn parse_creation_datetime(s: &str) -> Option<DateTime> {
    let clean = clean_creation_datetime_str(s);
    if clean.is_empty() {
        return None;
    }

    let normalized = normalize_creation_datetime(clean);
    for candidate in std::iter::once(clean).chain(normalized.as_deref()) {
        let candidate = &*nanosecond_fraction(candidate);
        for format in [
            "%Y:%m:%d %H:%M:%S",
            "%Y:%m:%d %H:%M:%S%.f",
            "%Y-%m-%d %H:%M:%S",
            "%Y-%m-%d %H:%M:%S%.f",
        ] {
            if let Ok(dt) = DateTime::strptime(format, candidate) {
                return Some(dt);
            }
        }
    }

    None
}

/// `text` with a fraction of a second after its last `.` cut to nine
/// digits (nanoseconds; further digits are dropped, as they always were).
fn nanosecond_fraction(text: &str) -> std::borrow::Cow<'_, str> {
    match text.rsplit_once('.') {
        Some((_, digits)) if digits.len() > 9 && digits.bytes().all(|b| b.is_ascii_digit()) => {
            text[..text.len() - (digits.len() - 9)].into()
        }
        _ => text.into(),
    }
}

/// The instant of a capture time without a UTC offset: the camera's wall
/// time in the computer's time zone, by the rules of this platform
/// (`LocalRules`).
pub fn creation_datetime_to_utc(dt: DateTime) -> Timestamp {
    let rules = if cfg!(windows) {
        LocalRules::Windows
    } else {
        LocalRules::Unix
    };
    creation_datetime_in(&rawtonic_runtime::local_time::zone(), dt, rules)
}

/// How a wall time at a daylight-saving change becomes an instant: as
/// chrono 0.4 read it until 2026-11 (DEPC1), whose two backends differed.
/// Pinned by `tests/local_capture_time.rs` (Unix, the computer's zone) and
/// the tests below (both rules, an explicit zone).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalRules {
    /// chrono's tz database lookup on whole seconds: a wall time the clocks
    /// passed twice, its end included, takes the offset after the change
    /// (the later instant); the first second of a skipped hour the offset
    /// before it; a later skipped second is read as UTC.
    Unix,
    /// chrono's Windows lookup at full precision: a wall time the clocks
    /// passed twice, both ends included, takes the offset before the change
    /// (the earlier instant); a skipped hour's exact start the offset before
    /// it, its exact end the offset after it, anything between is read as
    /// UTC.
    Windows,
}

/// The instant of wall time `dt` in `zone` by `rules`. Outside the instants
/// jiff holds, the nearest one.
pub fn creation_datetime_in(zone: &TimeZone, dt: DateTime, rules: LocalRules) -> Timestamp {
    let probe = match rules {
        LocalRules::Unix => dt.with().subsec_nanosecond(0).build().unwrap_or(dt),
        LocalRules::Windows => dt,
    };
    let nanosecond = jiff::SignedDuration::from_nanos(1);
    let offset = match (zone.to_ambiguous_timestamp(probe).offset(), rules) {
        (AmbiguousOffset::Fold { after, .. }, LocalRules::Unix) => after,
        (AmbiguousOffset::Fold { before, .. }, LocalRules::Windows) => before,
        (AmbiguousOffset::Unambiguous { offset }, LocalRules::Windows) => {
            // The end of a fold still counts as the fold.
            let previous = probe
                .checked_sub(nanosecond)
                .map(|p| zone.to_ambiguous_timestamp(p).offset());
            match previous {
                Ok(AmbiguousOffset::Fold { before, after }) if after == offset => before,
                _ => offset,
            }
        }
        (AmbiguousOffset::Unambiguous { offset }, LocalRules::Unix) => offset,
        (AmbiguousOffset::Gap { before, .. }, _) => {
            let gap_start = before.to_timestamp(probe).ok().filter(|instant| {
                instant
                    .checked_sub(nanosecond)
                    .is_ok_and(|just_before| zone.to_offset(just_before) == before)
            });
            if gap_start.is_some() {
                before
            } else {
                Offset::UTC
            }
        }
    };
    offset.to_timestamp(dt).unwrap_or(if dt.year() < 0 {
        Timestamp::MIN
    } else {
        Timestamp::MAX
    })
}

pub fn parse_creation_field(field: &exif::Field) -> Option<Timestamp> {
    parse_creation_datetime(&field.display_value().to_string()).map(creation_datetime_to_utc)
}

pub fn parse_raw_creation_date(date_str: Option<&str>) -> Option<Timestamp> {
    parse_creation_datetime(date_str?).map(creation_datetime_to_utc)
}

/// The text of an EXIF UserComment (`Undefined`: an 8-byte character code,
/// then the text), or `None` when it holds no text — cameras often fill it
/// with zeros or spaces, which would otherwise show as a hex string.
pub fn user_comment_text(value: &exif::Value, little_endian: bool) -> Option<String> {
    let exif::Value::Undefined(bytes, _) = value else {
        return clean_ascii_value(value);
    };
    let (code, text) = bytes.split_at(bytes.len().min(8));
    let text = if code.starts_with(b"UNICODE") {
        let units: Vec<u16> = text
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&pair| {
                if little_endian {
                    u16::from_le_bytes(pair)
                } else {
                    u16::from_be_bytes(pair)
                }
            })
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(text).into_owned()
    };
    let text = text.trim_matches(|c: char| c == '\0' || c.is_whitespace());
    (!text.is_empty()).then(|| text.to_string())
}

pub fn clean_ascii_value(value: &exif::Value) -> Option<String> {
    let exif::Value::Ascii(ref components) = *value else {
        return None;
    };

    let cleaned: Vec<String> = components
        .iter()
        .map(|c| {
            String::from_utf8_lossy(c)
                .trim_matches(char::from(0))
                .trim()
                .to_string()
        })
        .filter(|s| !s.is_empty())
        .collect();

    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned.join(" "))
    }
}

pub fn rational_to_f32_checked(r: &exif::Rational) -> Option<f32> {
    if r.denom == 0 {
        None
    } else {
        Some(r.num as f32 / r.denom as f32)
    }
}

pub fn rawler_rational_to_f32_checked(r: &rawler::formats::tiff::Rational) -> Option<f32> {
    if r.d == 0 {
        None
    } else {
        Some(r.n as f32 / r.d as f32)
    }
}

pub fn format_min_max(min: f32, max: f32, tolerance: f32) -> String {
    if (min - max).abs() < tolerance {
        format!("{min}")
    } else {
        format!("{min}-{max}")
    }
}

pub fn format_lens_specification(components: &[exif::Rational]) -> Option<String> {
    if components.len() < 4 {
        return None;
    }

    let focal_min = rational_to_f32_checked(&components[0]);
    let focal_max = rational_to_f32_checked(&components[1]);
    let (focal_min, focal_max) = match (focal_min, focal_max) {
        (Some(min), Some(max)) => (min, max),
        _ => return None,
    };

    let mut spec = format!("{} mm", format_min_max(focal_min, focal_max, 0.01));

    let aperture_min = rational_to_f32_checked(&components[2]);
    let aperture_max = rational_to_f32_checked(&components[3]);
    if let (Some(amin), Some(amax)) = (aperture_min, aperture_max) {
        spec.push_str(&format!(", f/{}", format_min_max(amin, amax, 0.01)));
    }

    Some(spec)
}

/// The EXIF attributes of a JPEG, PNG, HEIF, WebP or TIFF-based file. A
/// TIFF container (most RAWs) is parsed from a copy holding only its IFD
/// structure and field values (`tiff_structure`), the rest left zero:
/// `read_from_container` copies the whole file, which reads every byte of
/// a RAW from disk or a network share for a few kilobytes of tags. The
/// fields are the same; `Exif::buf` is not the file.
pub fn read_exif(file_bytes: &[u8]) -> Option<Exif> {
    let exifreader = exif::Reader::new();
    if let Some(structure) = tiff_structure(file_bytes) {
        return exifreader.read_raw(structure).ok();
    }
    exifreader
        .read_from_container(&mut Cursor::new(file_bytes))
        .ok()
}

/// A zeroed buffer as long as the TIFF `data` with the bytes kamadak-exif's
/// TIFF parser reads copied in: the header, each IFD of the main chain (at
/// most 8, as it parses) and of its Exif, GPS and Interop IFDs, and every
/// field value stored outside its entry, read as that parser reads them
/// (a child IFD pointer is the first BYTE, SHORT or LONG of its value).
/// A field value the parser would reject as truncated is not copied (it
/// fails on its length alone); an IFD is copied up to the end of the file,
/// so a truncated one fails as on the whole file. Each page is copied at
/// most once and each IFD walked once, within a budget of page visits and
/// entries proportional to the file's size: a malformed file that exceeds
/// it gives None, and `read_exif` reads the whole file as before. The
/// zeroed allocation is not touched, so only those pages of a mapped file
/// are read. None when `data` is no TIFF.
fn tiff_structure(data: &[u8]) -> Option<Vec<u8>> {
    tiff_structure_from(data, data.len())
}

fn tiff_structure_from<B: rawtonic_engine::image_loader::FileBytes + ?Sized>(
    data: &B,
    size: usize,
) -> Option<Vec<u8>> {
    const PAGE: usize = 4096;
    let le = match data.at(0, 4)?.as_ref() {
        [0x49, 0x49, 0x2A, 0x00] => true,
        [0x4D, 0x4D, 0x00, 0x2A] => false,
        _ => return None,
    };
    let u16_at = |o: usize| -> Option<usize> {
        let b: [u8; 2] = data.at(o, 2)?.as_ref().try_into().ok()?;
        Some(if le {
            u16::from_le_bytes(b)
        } else {
            u16::from_be_bytes(b)
        } as usize)
    };
    let u32_at = |o: usize| -> Option<usize> {
        let b: [u8; 4] = data.at(o, 4)?.as_ref().try_into().ok()?;
        Some(if le {
            u32::from_le_bytes(b)
        } else {
            u32::from_be_bytes(b)
        } as usize)
    };
    let mut out = vec![0u8; size];
    let mut copied = vec![false; size.div_ceil(PAGE)];
    // Page visits and IFD entries left before giving up on the prepass.
    let budget = std::cell::Cell::new(4 * copied.len() + (1 << 20));
    let spend = |units: usize| -> Option<()> {
        budget.set(budget.get().checked_sub(units)?);
        Some(())
    };
    // Copies `data[start..start + len]` (by whole pages): Some(false), copying
    // nothing, when it does not lie in the file, unless `clamp` (then up to
    // the end of the file); None when the budget is spent.
    let mut copy = |start: usize, len: usize, clamp: bool| -> Option<bool> {
        let end = match start.checked_add(len) {
            Some(end) if end <= size => end,
            _ if clamp && start < size => size,
            _ => return Some(false),
        };
        let first = start / PAGE;
        let pages = &mut copied[first..end.div_ceil(PAGE)];
        spend(pages.len())?;
        for (page, done) in pages.iter_mut().enumerate() {
            if !*done {
                *done = true;
                let page = first + page;
                let range = page * PAGE..((page + 1) * PAGE).min(size);
                out[range.clone()].copy_from_slice(&data.at(range.start, range.len())?);
            }
        }
        Some(true)
    };
    let unit = |typ: usize| -> usize {
        match typ {
            1 | 2 | 6 | 7 => 1,
            3 | 8 => 2,
            4 | 9 | 11 => 4,
            5 | 10 | 12 => 8,
            _ => 0,
        }
    };
    copy(0, 8, false)?;
    #[derive(Clone, Copy, PartialEq, Eq, Hash)]
    enum Ctx {
        Tiff,
        Exif,
        Other,
    }
    let mut visited = HashSet::new();
    let mut queue = vec![(u32_at(4)?, Ctx::Tiff, true)];
    let mut main_ifds = 0;
    while let Some((offset, ctx, main)) = queue.pop() {
        if main {
            if offset == 0 || main_ifds >= 8 {
                continue;
            }
            main_ifds += 1;
        }
        if !visited.insert((offset, ctx, main)) {
            continue;
        }
        let Some(count) = u16_at(offset) else {
            continue;
        };
        if !copy(offset, 2 + 12 * count + 4, true)? {
            continue;
        }
        spend(count)?;
        for i in 0..count {
            let entry = offset + 2 + 12 * i;
            let (Some(tag), Some(typ), Some(cnt)) =
                (u16_at(entry), u16_at(entry + 2), u32_at(entry + 4))
            else {
                break;
            };
            let Some(len) = unit(typ).checked_mul(cnt) else {
                break;
            };
            let at = if len <= 4 {
                entry + 8
            } else {
                match u32_at(entry + 8) {
                    Some(at) if copy(at, len, false)? => at,
                    _ => break,
                }
            };
            let child = match (ctx, tag) {
                (Ctx::Tiff, 0x8769) => Some(Ctx::Exif),
                (Ctx::Tiff, 0x8825) | (Ctx::Exif, 0xA005) => Some(Ctx::Other),
                _ => None,
            };
            let pointer = match typ {
                1 if cnt > 0 => data.at(at, 1).map(|b| usize::from(b[0])),
                3 if cnt > 0 => u16_at(at),
                4 if cnt > 0 => u32_at(at),
                _ => None,
            };
            if let (Some(child), Some(pointer)) = (child, pointer) {
                queue.push((pointer, child, false));
            }
        }
        if main && let Some(next) = u32_at(offset + 2 + 12 * count) {
            queue.push((next, Ctx::Tiff, true));
        }
    }
    Some(out)
}

pub fn read_raw_metadata(file_bytes: &[u8]) -> Option<RawMetadata> {
    raw_metadata_of(&rawler::rawsource::RawSource::new_from_slice(file_bytes))
}

fn raw_metadata_of(raw_source: &rawler::rawsource::RawSource) -> Option<RawMetadata> {
    let loader = rawler::RawLoader::new();
    let decoder = loader.get_decoder(raw_source).ok()?;
    decoder.raw_metadata(raw_source, &Default::default()).ok()
}

pub fn extract_metadata(file_bytes: &[u8]) -> Option<HashMap<String, String>> {
    extract_metadata_with(file_bytes, &|| read_raw_metadata(file_bytes))
}

/// Whether an EXIF map of a RAW file (`path`) was read before the maker
/// note's lens was looked for (`add_maker_note_lens`) where its EXIF lens
/// name does not identify the lens: read again for lens detection.
pub fn needs_maker_note_lens(path: &str, map: &HashMap<String, String>) -> bool {
    is_raw_file(path)
        && !map.contains_key(lens_detect::MAKER_NOTE_LENS_READ)
        && !map
            .get("LensModel")
            .is_some_and(|name| lens_detect::identifies_lens(name))
}

/// `add_maker_note_lens` for an EXIF map cached before it existed
/// (`needs_maker_note_lens`), from the file the caller holds as a shared
/// buffer: only its maker note is read.
pub fn add_maker_note_lens_from_shared(
    map: &mut HashMap<String, String>,
    file: std::sync::Arc<dyn AsRef<[u8]> + Send + Sync + std::panic::RefUnwindSafe>,
) {
    let raw_metadata =
        || raw_metadata_of(&rawler::rawsource::RawSource::new_from_shared(file.clone()));
    add_maker_note_lens(map, &raw_metadata);
}

/// The lens the maker note names (rawler's lens ID tables) where the EXIF
/// tags do not identify it (`lens_detect::identifies_lens`): no LensModel
/// (older bodies name the lens only in the maker note: Nikon's lens data,
/// Canon's LensType) or a generic one ("24-70mm", third-party lenses on
/// Canon). It goes to `LensCandidates` — the one lens, or the lenses an ID
/// shared by several fits — a key for lens detection only: LensModel and
/// LensMake stay the file's, so exported metadata does not change. A name
/// that identifies the lens reads no maker note.
fn add_maker_note_lens(
    map: &mut HashMap<String, String>,
    raw_metadata: &dyn Fn() -> Option<RawMetadata>,
) {
    if map
        .get("LensModel")
        .is_some_and(|name| lens_detect::identifies_lens(name))
    {
        return;
    }
    let Some(metadata) = raw_metadata() else {
        return;
    };
    map.insert(
        lens_detect::MAKER_NOTE_LENS_READ.to_string(),
        "1".to_string(),
    );
    let names = match &metadata.lens {
        Some(lens) => vec![lens.lens_name.trim().to_string()],
        None => metadata
            .lens_candidates
            .iter()
            .map(|lens| lens.lens_name.trim().to_string())
            .collect(),
    };
    let names: Vec<String> = names.into_iter().filter(|n| !n.is_empty()).collect();
    if !names.is_empty() {
        map.insert(
            lens_detect::LENS_CANDIDATES.to_string(),
            names.join(lens_detect::LENS_CANDIDATES_SEPARATOR),
        );
    }
}

/// `extract_metadata` with the decoder's metadata from `raw_metadata`
/// (read only when the EXIF tags do not suffice).
fn extract_metadata_with(
    file_bytes: &[u8],
    raw_metadata: &dyn Fn() -> Option<RawMetadata>,
) -> Option<HashMap<String, String>> {
    extract_metadata_from_exif(read_exif(file_bytes), raw_metadata)
}

fn extract_metadata_from_exif(
    exif: Option<Exif>,
    raw_metadata: &dyn Fn() -> Option<RawMetadata>,
) -> Option<HashMap<String, String>> {
    let mut map = HashMap::new();

    if let Some(exif_obj) = exif {
        for field in exif_obj.fields() {
            match field.tag {
                exif::Tag::ExposureTime => {
                    if let exif::Value::Rational(ref v) = field.value
                        && !v.is_empty()
                    {
                        let r = &v[0];
                        if r.num == 1 && r.denom > 1 {
                            map.insert("ExposureTime".to_string(), format!("1/{} s", r.denom));
                        } else {
                            let val = r.num as f32 / r.denom as f32;
                            if val < 1.0 && val > 0.0 {
                                map.insert(
                                    "ExposureTime".to_string(),
                                    format!("1/{} s", (1.0 / val).round()),
                                );
                            } else {
                                map.insert("ExposureTime".to_string(), format!("{} s", val));
                            }
                        }
                    }
                }
                exif::Tag::ShutterSpeedValue => {
                    if let exif::Value::SRational(ref v) = field.value
                        && !v.is_empty()
                    {
                        let val = v[0].num as f32 / v[0].denom as f32;
                        map.insert("ShutterSpeedValue".to_string(), val.to_string());
                    }
                }
                exif::Tag::FNumber => {
                    if let exif::Value::Rational(ref v) = field.value
                        && !v.is_empty()
                    {
                        let val = v[0].num as f32 / v[0].denom as f32;
                        map.insert("FNumber".to_string(), format!("f/{}", val));
                    }
                }
                exif::Tag::ApertureValue => {
                    if let exif::Value::Rational(ref v) = field.value
                        && !v.is_empty()
                    {
                        let val = v[0].num as f32 / v[0].denom as f32;
                        map.insert("ApertureValue".to_string(), format!("f/{}", val));
                    }
                }
                exif::Tag::FocalLength => {
                    if let exif::Value::Rational(ref v) = field.value
                        && !v.is_empty()
                    {
                        let val = v[0].num as f32 / v[0].denom as f32;
                        map.insert("FocalLength".to_string(), val.to_string());
                    }
                }
                exif::Tag::PhotographicSensitivity | exif::Tag::ISOSpeed => {
                    map.insert(
                        "PhotographicSensitivity".to_string(),
                        field.display_value().to_string(),
                    );
                    map.insert("ISOSpeed".to_string(), field.display_value().to_string());
                }
                exif::Tag::DateTimeOriginal => {
                    map.insert(
                        "DateTimeOriginal".to_string(),
                        fmt_date_str(field.display_value().to_string()),
                    );
                }
                exif::Tag::DateTime => {
                    map.insert(
                        "CreateDate".to_string(),
                        fmt_date_str(field.display_value().to_string()),
                    );
                }
                exif::Tag::DateTimeDigitized => {
                    map.insert(
                        "ModifyDate".to_string(),
                        fmt_date_str(field.display_value().to_string()),
                    );
                }
                exif::Tag::LensSpecification => {
                    if let exif::Value::Rational(ref v) = field.value
                        && v.len() >= 4
                        && let (Some(focal_min), Some(focal_max)) = (
                            rational_to_f32_checked(&v[0]),
                            rational_to_f32_checked(&v[1]),
                        )
                    {
                        let mut spec = format!("{} mm", format_min_max(focal_min, focal_max, 0.01));

                        let aperture = match (
                            rational_to_f32_checked(&v[2]),
                            rational_to_f32_checked(&v[3]),
                        ) {
                            (Some(amin), Some(amax)) => Some((amin, amax)),
                            _ => raw_metadata().and_then(|meta| {
                                let lens_desc = meta.lens?;
                                let amin =
                                    rawler_rational_to_f32_checked(&lens_desc.aperture_range[0])?;
                                let amax =
                                    rawler_rational_to_f32_checked(&lens_desc.aperture_range[1])?;
                                Some((amin, amax))
                            }),
                        };

                        if let Some((amin, amax)) = aperture
                            && (amin > 0.0 || amax > 0.0)
                        {
                            spec.push_str(&format!(", f/{}", format_min_max(amin, amax, 0.01)));
                        }

                        map.insert("LensSpecification".to_string(), spec);
                    }
                }
                exif::Tag::UserComment => {
                    if let Some(val) = user_comment_text(&field.value, exif_obj.little_endian()) {
                        map.insert(field.tag.to_string(), truncate_large_exif(&val));
                    }
                }
                _ => match &field.value {
                    exif::Value::Ascii(_) => {
                        if let Some(val) = clean_ascii_value(&field.value) {
                            map.insert(field.tag.to_string(), truncate_large_exif(&val));
                        }
                    }
                    _ => {
                        let val = field.display_value().with_unit(&exif_obj).to_string();
                        if !val.trim().is_empty() {
                            map.insert(field.tag.to_string(), truncate_large_exif(&val));
                        }
                    }
                },
            }
        }

        if let Some(iso) = SourceSensitivity::read(&exif_obj).above_65535() {
            map.insert("PhotographicSensitivity".to_string(), iso.to_string());
        }
    }

    if !map.is_empty() {
        add_maker_note_lens(&mut map, raw_metadata);
        return Some(map);
    }

    let metadata = raw_metadata()?;

    let exif = metadata.exif;

    let fmt_rat = |r: &rawler::formats::tiff::Rational| -> f32 {
        if r.d == 0 {
            0.0
        } else {
            r.n as f32 / r.d as f32
        }
    };

    let fmt_srat = |r: &rawler::formats::tiff::SRational| -> f32 {
        if r.d == 0 {
            0.0
        } else {
            r.n as f32 / r.d as f32
        }
    };

    let mut insert_if_present = |key: &str, val: String| {
        let trimmed = val.trim();
        if !trimmed.is_empty() {
            map.insert(key.to_string(), truncate_large_exif(trimmed));
        }
    };

    insert_if_present("Make", metadata.make);
    insert_if_present("Model", metadata.model);

    if let Some(v) = exif.artist {
        insert_if_present("Artist", v);
    }
    if let Some(v) = exif.copyright {
        insert_if_present("Copyright", v);
    }
    if let Some(v) = exif.owner_name {
        insert_if_present("OwnerName", v);
    }
    if let Some(v) = exif.serial_number {
        insert_if_present("SerialNumber", v);
    }
    if let Some(v) = exif.image_number {
        insert_if_present("ImageNumber", v.to_string());
    }
    if let Some(v) = exif.user_comment {
        insert_if_present("UserComment", v.trim_matches('\0').to_string());
    }

    if let Some(v) = exif.date_time_original {
        insert_if_present("DateTimeOriginal", fmt_date_str(v));
    }
    if let Some(v) = exif.create_date {
        insert_if_present("CreateDate", fmt_date_str(v));
    }
    if let Some(v) = exif.modify_date {
        insert_if_present("ModifyDate", fmt_date_str(v));
    }

    if let Some(v) = exif.offset_time {
        insert_if_present("OffsetTime", v);
    }
    if let Some(v) = exif.offset_time_original {
        insert_if_present("OffsetTimeOriginal", v);
    }
    if let Some(v) = exif.offset_time_digitized {
        insert_if_present("OffsetTimeDigitized", v);
    }
    if let Some(v) = exif.sub_sec_time {
        insert_if_present("SubSecTime", v);
    }
    if let Some(v) = exif.sub_sec_time_original {
        insert_if_present("SubSecTimeOriginal", v);
    }
    if let Some(v) = exif.sub_sec_time_digitized {
        insert_if_present("SubSecTimeDigitized", v);
    }

    if let Some(v) = exif.lens_model {
        insert_if_present("LensModel", v);
    } else if let Some(lens_desc) = &metadata.lens {
        insert_if_present("LensModel", lens_desc.lens_model.clone());
    }

    if let Some(v) = exif.lens_make {
        insert_if_present("LensMake", v);
    } else if let Some(lens_desc) = &metadata.lens {
        insert_if_present("LensMake", lens_desc.lens_make.clone());
    }

    if let Some(v) = exif.lens_serial_number {
        insert_if_present("LensSerialNumber", v);
    }

    // The lenses an ambiguous maker-note lens ID fits (`add_maker_note_lens`).
    let candidates: Vec<String> = metadata
        .lens_candidates
        .iter()
        .map(|lens| lens.lens_name.trim().to_string())
        .filter(|name| !name.is_empty())
        .collect();
    if metadata.lens.is_none() && !candidates.is_empty() {
        insert_if_present(
            lens_detect::LENS_CANDIDATES,
            candidates.join(lens_detect::LENS_CANDIDATES_SEPARATOR),
        );
    }
    insert_if_present(lens_detect::MAKER_NOTE_LENS_READ, "1".to_string());

    if let Some(lens_desc) = &metadata.lens {
        let focal_min = fmt_rat(&lens_desc.focal_range[0]);
        let focal_max = fmt_rat(&lens_desc.focal_range[1]);
        let mut spec = format!("{} mm", format_min_max(focal_min, focal_max, 0.01));

        let aperture_min = fmt_rat(&lens_desc.aperture_range[0]);
        let aperture_max = fmt_rat(&lens_desc.aperture_range[1]);
        if aperture_min > 0.0 || aperture_max > 0.0 {
            spec.push_str(&format!(
                ", f/{}",
                format_min_max(aperture_min, aperture_max, 0.01)
            ));
        }

        insert_if_present("LensSpecification", spec);
    }

    if let Some(v) = exif.orientation {
        insert_if_present("Orientation", v.to_string());
    }

    if let Some(r) = exif.fnumber {
        let val = fmt_rat(&r);
        insert_if_present("FNumber", format!("f/{}", val));
    }

    if let Some(r) = exif.aperture_value {
        let val = fmt_rat(&r);
        insert_if_present("ApertureValue", format!("f/{}", val));
    }

    if let Some(r) = exif.max_aperture_value {
        insert_if_present("MaxApertureValue", fmt_rat(&r).to_string());
    }

    if let Some(r) = exif.exposure_time {
        if r.n == 1 && r.d > 1 {
            insert_if_present("ExposureTime", format!("1/{} s", r.d));
        } else {
            let val = fmt_rat(&r);
            if val < 1.0 && val > 0.0 {
                insert_if_present("ExposureTime", format!("1/{} s", (1.0 / val).round()));
            } else {
                insert_if_present("ExposureTime", format!("{} s", val));
            }
        }
    }

    if let Some(r) = exif.shutter_speed_value {
        insert_if_present("ShutterSpeedValue", fmt_srat(&r).to_string());
    }

    if let Some(v) = exif.iso_speed {
        insert_if_present("PhotographicSensitivity", v.to_string());
        insert_if_present("ISOSpeed", v.to_string());
    } else if let Some(v) = exif.iso_speed_ratings {
        insert_if_present("PhotographicSensitivity", v.to_string());
        insert_if_present("ISOSpeedRatings", v.to_string());
    }
    if let Some(iso) = rawtonic_metadata::iso_above_65535(
        exif.iso_speed_ratings.map(u32::from),
        exif.sensitivity_type.map(u32::from),
        None,
        exif.recommended_exposure_index,
        exif.iso_speed,
    ) {
        insert_if_present("PhotographicSensitivity", iso.to_string());
    }

    if let Some(v) = exif.recommended_exposure_index {
        insert_if_present("RecommendedExposureIndex", v.to_string());
    }
    if let Some(v) = exif.sensitivity_type {
        insert_if_present("SensitivityType", v.to_string());
    }

    if let Some(r) = exif.focal_length {
        let val = fmt_rat(&r);
        insert_if_present("FocalLength", val.to_string());
    }

    if let Some(r) = exif.exposure_bias {
        insert_if_present("ExposureBiasValue", fmt_srat(&r).to_string());
    }

    if let Some(v) = exif.metering_mode {
        insert_if_present("MeteringMode", v.to_string());
    }
    if let Some(v) = exif.light_source {
        insert_if_present("LightSource", v.to_string());
    }
    if let Some(v) = exif.flash {
        insert_if_present("Flash", v.to_string());
    }
    if let Some(v) = exif.white_balance {
        insert_if_present("WhiteBalance", v.to_string());
    }
    if let Some(v) = exif.exposure_program {
        insert_if_present("ExposureProgram", v.to_string());
    }
    if let Some(v) = exif.exposure_mode {
        insert_if_present("ExposureMode", v.to_string());
    }
    if let Some(v) = exif.scene_capture_type {
        insert_if_present("SceneCaptureType", v.to_string());
    }
    if let Some(v) = exif.color_space {
        insert_if_present("ColorSpace", v.to_string());
    }
    if let Some(r) = exif.flash_energy {
        insert_if_present("FlashEnergy", fmt_rat(&r).to_string());
    }
    if let Some(r) = exif.brightness_value {
        insert_if_present("BrightnessValue", fmt_srat(&r).to_string());
    }

    if let Some(r) = exif.subject_distance {
        insert_if_present("SubjectDistance", fmt_rat(&r).to_string());
    }
    if let Some(v) = exif.subject_distance_range {
        insert_if_present("SubjectDistanceRange", v.to_string());
    }

    if let Some(gps) = exif.gps {
        let fmt_gps_coord = |coords: &[rawler::formats::tiff::Rational; 3]| -> String {
            format!(
                "{} deg {} min {} sec",
                fmt_rat(&coords[0]),
                fmt_rat(&coords[1]),
                fmt_rat(&coords[2])
            )
        };

        if let Some(lat) = gps.gps_latitude {
            insert_if_present("GPSLatitude", fmt_gps_coord(&lat));
        }
        if let Some(lat_ref) = gps.gps_latitude_ref {
            insert_if_present("GPSLatitudeRef", lat_ref);
        }
        if let Some(lon) = gps.gps_longitude {
            insert_if_present("GPSLongitude", fmt_gps_coord(&lon));
        }
        if let Some(lon_ref) = gps.gps_longitude_ref {
            insert_if_present("GPSLongitudeRef", lon_ref);
        }
        if let Some(alt) = gps.gps_altitude {
            insert_if_present("GPSAltitude", fmt_rat(&alt).to_string());
        }
        if let Some(alt_ref) = gps.gps_altitude_ref {
            insert_if_present("GPSAltitudeRef", alt_ref.to_string());
        }
        if let Some(v) = gps.gps_img_direction {
            insert_if_present("GPSImgDirection", fmt_rat(&v).to_string());
        }
        if let Some(v) = gps.gps_img_direction_ref {
            insert_if_present("GPSImgDirectionRef", v);
        }
        if let Some(v) = gps.gps_speed {
            insert_if_present("GPSSpeed", fmt_rat(&v).to_string());
        }
        if let Some(v) = gps.gps_speed_ref {
            insert_if_present("GPSSpeedRef", v);
        }
        if let Some(v) = gps.gps_status {
            insert_if_present("GPSStatus", v);
        }
        if let Some(v) = gps.gps_measure_mode {
            insert_if_present("GPSMeasureMode", v);
        }
        if let Some(v) = gps.gps_dop {
            insert_if_present("GPSDOP", fmt_rat(&v).to_string());
        }
        if let Some(v) = gps.gps_map_datum {
            insert_if_present("GPSMapDatum", v);
        }
    }

    Some(map)
}

/// The EXIF of the file at `path` (`read_exif`): mapped, so a TIFF-based
/// RAW is read only where its EXIF lies, not into memory whole; read
/// buffered when it cannot be mapped.
pub fn read_exif_of_file(path: &Path) -> Option<Exif> {
    match rawtonic_engine::file_io::read_file_mapped(path) {
        Ok(file) => read_exif(&file),
        Err(_) => read_exif(&source_reads::read(path).ok()?),
    }
}

/// The capture date from the cached EXIF map, else the file's EXIF, else a
/// RAW decoder's metadata.
pub fn try_capture_date_with(
    path: &Path,
    exif_sidecar: &dyn Fn() -> Option<HashMap<String, String>>,
) -> Option<Timestamp> {
    if let Some(map) = exif_sidecar()
        && let Some(dt_str) = map.get("DateTimeOriginal").or(map.get("CreateDate"))
        && let Some(dt) = parse_creation_datetime(dt_str)
    {
        return Some(creation_datetime_to_utc(dt));
    }

    if let Some(exif_obj) = read_exif_of_file(path) {
        for tag in [exif::Tag::DateTimeOriginal, exif::Tag::DateTime] {
            if let Some(field) = exif_obj.get_field(tag, exif::In::PRIMARY)
                && let Some(dt) = parse_creation_field(field)
            {
                return Some(dt);
            }
        }
    }

    if is_raw_file(path) {
        let loader = rawler::RawLoader::new();
        if let Ok(raw_source) = source_reads::mapped(path, rawler::rawsource::RawSource::new(path))
            && let Ok(decoder) = loader.get_decoder(&raw_source)
            && let Ok(metadata) = decoder.raw_metadata(&raw_source, &Default::default())
        {
            if let Some(dt) = parse_raw_creation_date(metadata.exif.date_time_original.as_deref()) {
                return Some(dt);
            }
            if let Some(dt) = parse_raw_creation_date(metadata.exif.create_date.as_deref()) {
                return Some(dt);
            }
        }
    }

    None
}

/// The capture date, else the file's creation time, else now.
pub fn capture_date_with(
    path: &Path,
    exif_sidecar: &dyn Fn() -> Option<HashMap<String, String>>,
) -> Timestamp {
    if let Some(dt) = try_capture_date_with(path, exif_sidecar) {
        return dt;
    }

    source_reads::metadata(path)
        .ok()
        .and_then(|m| m.created().ok())
        .and_then(|time| Timestamp::try_from(time).ok())
        .unwrap_or_else(Timestamp::now)
}

pub fn copy_full_exif_from_source(
    metadata: &mut Metadata,
    original_path: &Path,
    strip_gps: bool,
) -> bool {
    let source_metadata = match Metadata::new_from_path(original_path) {
        Ok(metadata) => metadata,
        // The system's own errors: the file could not be read. Any other is
        // a format or content it cannot parse.
        Err(e) => {
            if e.kind() == std::io::ErrorKind::NotFound || e.raw_os_error().is_some() {
                let _ = source_reads::note::<()>(original_path, Err(e));
            }
            return false;
        }
    };

    let mut copied_any = false;
    for ifd in source_metadata.get_ifds() {
        if ifd.get_generic_ifd_nr() != 0 {
            continue;
        }
        if strip_gps && ifd.get_ifd_type() == ExifTagGroup::GPS {
            continue;
        }
        for tag in ifd.get_tags() {
            // Undefined bytes are copied as they are: a UTF-16 comment of
            // a big-endian file is turned to the export's byte order.
            if tag.as_u16() == 0x9286 && source_metadata.get_endian() == Endian::Big {
                let bytes = tag.value_as_u8_vec(&Endian::Big);
                metadata.set_tag(ExifTag::UserComment(user_comment_little_endian(
                    &bytes, false,
                )));
            } else {
                metadata.set_tag(tag.clone());
            }
            copied_any = true;
        }
    }
    copied_any
}

/// Marks an EXIF map whose capture time the library corrected (Shift
/// Capture Time): its `DateTimeOriginal`, `SubSecTimeOriginal` and
/// `OffsetTimeOriginal` are the corrected ones, an absent fraction or offset
/// meaning none. Set only on the map an export reads, never stored.
pub const CAPTURE_CORRECTED: &str = "RawtonicCaptureCorrected";

/// The fields of a corrected capture time, as the library gives them
/// (`DateTimeOriginal`, `SubSecTimeOriginal`, `OffsetTimeOriginal`; `None`
/// removes one).
pub type CaptureFields = [(&'static str, Option<String>); 3];

/// Sets `fields` in a source's EXIF map and marks it corrected
/// (`CAPTURE_CORRECTED`), for an export to write.
pub fn mark_corrected_capture(map: &mut HashMap<String, String>, fields: &CaptureFields) {
    for (key, value) in fields {
        match value {
            Some(value) => map.insert(key.to_string(), value.clone()),
            None => map.remove(*key),
        };
    }
    map.insert(CAPTURE_CORRECTED.into(), "1".into());
}

/// Writes a corrected capture time (`CAPTURE_CORRECTED`) over whatever date
/// fields the export copied, whichever way it read them; other dates
/// (digitized, modified) stay as the file has them.
pub fn apply_corrected_capture_time(metadata: &mut Metadata, map: &HashMap<String, String>) {
    if !map.contains_key(CAPTURE_CORRECTED) {
        return;
    }
    let Some(original) = map.get("DateTimeOriginal") else {
        return;
    };
    metadata.set_tag(ExifTag::DateTimeOriginal(exif_datetime(original)));
    match map.get("SubSecTimeOriginal") {
        Some(digits) => metadata.set_tag(ExifTag::SubSecTimeOriginal(digits.clone())),
        None => {
            metadata.remove_tag(ExifTag::SubSecTimeOriginal(String::new()));
        }
    }
    match map.get("OffsetTimeOriginal") {
        Some(offset) => metadata.set_tag(ExifTag::OffsetTimeOriginal(offset.clone())),
        None => {
            metadata.remove_tag(ExifTag::OffsetTimeOriginal(String::new()));
        }
    }
}

/// The EXIF text fields a user edits in the Metadata tool
/// (`update_exif_fields`), kept in the photo's editor state.
pub const EDITABLE_EXIF_TEXT: [&str; 4] =
    ["Artist", "Copyright", "ImageDescription", "UserComment"];

/// The capture-time fields a correction (Shift Capture Time) sets.
pub const CAPTURE_TIME_FIELDS: [&str; 3] = [
    "DateTimeOriginal",
    "SubSecTimeOriginal",
    "OffsetTimeOriginal",
];

/// The EXIF a photo shows: `base` (read from its original, or an older
/// copy its editor state holds) with the user's `overrides` (an editor
/// state's `exifOverrides`): a field with text replaces the base's, an
/// empty one removes it, one absent stays as the base has it; a corrected
/// capture time (`DateTimeOriginal`) sets all three `CAPTURE_TIME_FIELDS`,
/// one it has not removed (SCW1).
pub fn with_exif_overrides(
    overrides: &HashMap<String, String>,
    base: &HashMap<String, String>,
) -> HashMap<String, String> {
    let mut shown = base.clone();
    let set = |shown: &mut HashMap<String, String>, key: &str| {
        match overrides.get(key).filter(|value| !value.trim().is_empty()) {
            Some(value) => shown.insert(key.to_string(), value.clone()),
            None => shown.remove(key),
        };
    };
    for key in overrides.keys() {
        if !CAPTURE_TIME_FIELDS.contains(&key.as_str()) {
            set(&mut shown, key);
        }
    }
    if overrides.contains_key("DateTimeOriginal") {
        for key in CAPTURE_TIME_FIELDS {
            set(&mut shown, key);
        }
    }
    shown
}

/// The overrides (`with_exif_overrides`) an older copy of the read EXIF
/// map (`copy`, an editor state's `exif`) holds against `own` (read from
/// the original now): the text fields the user changed (`exif_edits`' text
/// part, an empty value for one removed), a corrected capture time
/// (`capture_edit`, an empty value for a field it has not), and fields the
/// original has not at all (EXIF carried over to an image the app made,
/// such as a converted negative's). Other fields the original has are its
/// own, read again (a different value is an older reader's).
pub fn overrides_of_copy(
    copy: &HashMap<String, String>,
    own: &HashMap<String, String>,
) -> HashMap<String, String> {
    // The text edits an export of the copy embeds (`text_edits`), so a
    // write that reduces it changes no export.
    let mut overrides = text_edits(copy, own);
    if let Some(fields) = capture_edit(copy, own) {
        for (key, value) in fields {
            overrides.insert(key.to_string(), value.unwrap_or_default());
        }
    }
    for (key, value) in copy {
        let ours = EDITABLE_EXIF_TEXT.contains(&key.as_str())
            || CAPTURE_TIME_FIELDS.contains(&key.as_str());
        let in_file = own.get(key).is_some_and(|v| !v.trim().is_empty());
        if !ours && !in_file && !value.trim().is_empty() {
            overrides.insert(key.clone(), value.clone());
        }
    }
    overrides
}

/// What the user changed of a photo's EXIF, from its editor state: the
/// edits of its older copy of the read map (`copy`, compared with `own` as
/// `exif_edits` compares them), then its own text overrides as saved (an
/// empty one removing the field) and a corrected capture time of what it
/// shows (`with_exif_overrides`, `capture_edit`, marked
/// `CAPTURE_CORRECTED`). What the app's export and the CLI embed over the
/// original's EXIF (SCW1).
pub fn exif_edits_of(
    copy: Option<&HashMap<String, String>>,
    overrides: Option<&HashMap<String, String>>,
    own: &HashMap<String, String>,
) -> HashMap<String, String> {
    let base = copy.unwrap_or(own);
    let mut edits = text_edits(base, own);
    if let Some(overrides) = overrides {
        for key in EDITABLE_EXIF_TEXT {
            if let Some(value) = overrides.get(key) {
                edits.insert(key.to_string(), value.trim().to_string());
            }
        }
    }
    let shown = match overrides {
        Some(overrides) => with_exif_overrides(overrides, base),
        None => base.clone(),
    };
    if let Some(fields) = capture_edit(&shown, own) {
        mark_corrected_capture(&mut edits, &fields);
    }
    edits
}

/// What the user changed of a photo's EXIF: the text fields
/// (`EDITABLE_EXIF_TEXT`) of `shown` (what its editor state shows,
/// `with_exif_overrides`) whose text differs from `own` (the map read from
/// the original now), an empty value for one removed, and a corrected
/// capture time (`capture_edit`, marked `CAPTURE_CORRECTED`). Every other
/// field, and a text field as the camera wrote it, an export takes from the
/// original itself, so an editor state holding a copy of the read map
/// (older builds) changes nothing (EXF1).
pub fn exif_edits(
    shown: &HashMap<String, String>,
    own: &HashMap<String, String>,
) -> HashMap<String, String> {
    let mut edits = text_edits(shown, own);
    if let Some(fields) = capture_edit(shown, own) {
        mark_corrected_capture(&mut edits, &fields);
    }
    edits
}

/// The text fields (`EDITABLE_EXIF_TEXT`) of `shown` whose text differs
/// from `own`'s, an empty value for one removed.
fn text_edits(
    shown: &HashMap<String, String>,
    own: &HashMap<String, String>,
) -> HashMap<String, String> {
    // The quotes some older readers wrapped a value in; quotes inside the
    // text are the text's.
    let clean = |s: &String| {
        let s = s.trim();
        s.strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .unwrap_or(s)
            .trim()
            .to_string()
    };
    EDITABLE_EXIF_TEXT
        .iter()
        .filter_map(|key| {
            let shown = shown.get(*key).map(clean).filter(|s| !s.is_empty());
            let own = own.get(*key).map(clean).filter(|s| !s.is_empty());
            // Placeholders older readers showed for a value they could not
            // read: "...", and a UserComment's whole bytes as hex (its 8-byte
            // character code alone is 16 digits), never shorter text a user
            // typed; only where the file has that field.
            let placeholder = |s: &str| {
                s == "..."
                    || (*key == "UserComment"
                        && s.strip_prefix("0x").is_some_and(|hex| {
                            hex.len() >= 16 && hex.chars().all(|c| c.is_ascii_hexdigit())
                        }))
            };
            if own.is_some() && shown.as_deref().is_some_and(placeholder) {
                return None;
            }
            (shown != own).then(|| (key.to_string(), shown.unwrap_or_default()))
        })
        .collect()
}

/// The capture time `shown` (an editor state's EXIF map, which Shift
/// Capture Time rewrites) holds when it differs from `own` (the file's):
/// a correction, as the exports of the app and the CLI embed it.
pub fn capture_edit(
    shown: &HashMap<String, String>,
    own: &HashMap<String, String>,
) -> Option<CaptureFields> {
    let field = |map: &HashMap<String, String>, key: &str| {
        map.get(key)
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    };
    let date = |map: &HashMap<String, String>| {
        field(map, "DateTimeOriginal").and_then(|v| parse_creation_datetime(&v))
    };
    let corrected = date(shown)?;
    let same = date(own) == Some(corrected)
        && ["SubSecTimeOriginal", "OffsetTimeOriginal"]
            .iter()
            .all(|key| field(shown, key) == field(own, key));
    (!same).then(|| {
        [
            (
                "DateTimeOriginal",
                Some(corrected.strftime("%Y-%m-%d %H:%M:%S").to_string()),
            ),
            ("SubSecTimeOriginal", field(shown, "SubSecTimeOriginal")),
            ("OffsetTimeOriginal", field(shown, "OffsetTimeOriginal")),
        ]
    })
}

/// Writes the user's EXIF text edits (`exif_edits`) over the original's:
/// a field with text replaces it, an empty one removes it, a field not
/// in `edits` stays as the original has it.
pub fn apply_exif_edits(metadata: &mut Metadata, edits: &HashMap<String, String>) {
    for key in EDITABLE_EXIF_TEXT {
        let Some(value) = edits.get(key).map(|s| s.trim().to_string()) else {
            continue;
        };
        let (set, empty) = match key {
            "Artist" => (
                ExifTag::Artist(value.clone()),
                ExifTag::Artist(String::new()),
            ),
            "Copyright" => (
                ExifTag::Copyright(value.clone()),
                ExifTag::Copyright(String::new()),
            ),
            "ImageDescription" => (
                ExifTag::ImageDescription(value.clone()),
                ExifTag::ImageDescription(String::new()),
            ),
            _ => (
                ExifTag::UserComment(user_comment_bytes(&value)),
                ExifTag::UserComment(Vec::new()),
            ),
        };
        if value.is_empty() {
            metadata.remove_tag(empty);
        } else {
            metadata.set_tag(set);
        }
    }
}

/// An EXIF UserComment of `text` with its character code: ASCII, else
/// UTF-16 (`UNICODE`) in the export's little-endian byte order.
pub fn user_comment_bytes(text: &str) -> Vec<u8> {
    if text.is_ascii() {
        let mut bytes = b"ASCII\0\0\0".to_vec();
        bytes.extend_from_slice(text.as_bytes());
        bytes
    } else {
        let mut bytes = b"UNICODE\0".to_vec();
        bytes.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
        bytes
    }
}

/// A UserComment read from a file of the given byte order as the export's
/// little-endian EXIF holds it: a UTF-16 (`UNICODE`) text's code units
/// swapped from big-endian, anything else as it is.
pub fn user_comment_little_endian(bytes: &[u8], little_endian: bool) -> Vec<u8> {
    if little_endian || !bytes.starts_with(b"UNICODE") || bytes.len() < 8 {
        return bytes.to_vec();
    }
    let (code, text) = bytes.split_at(8);
    let mut out = code.to_vec();
    let (pairs, rest) = text.as_chunks::<2>();
    out.extend(pairs.iter().flat_map(|&[a, b]| [b, a]));
    out.extend_from_slice(rest);
    out
}

pub fn apply_gps_from_kamadak(metadata: &mut Metadata, original_path: &Path) {
    let Some(exif_obj) = read_exif_of_file(original_path) else {
        return;
    };

    let get_string_val = |field: &exif::Field| -> String {
        match &field.value {
            exif::Value::Ascii(vec) => vec
                .iter()
                .map(|v| {
                    String::from_utf8_lossy(v)
                        .trim_matches(char::from(0))
                        .to_string()
                })
                .collect::<Vec<String>>()
                .join(" "),
            _ => field
                .display_value()
                .to_string()
                .replace("\"", "")
                .trim()
                .to_string(),
        }
    };

    if let Some(f) = exif_obj.get_field(exif::Tag::GPSLatitude, exif::In::PRIMARY)
        && let exif::Value::Rational(v) = &f.value
        && v.len() >= 3
    {
        metadata.set_tag(ExifTag::GPSLatitude(vec![
            to_ur64(&v[0]),
            to_ur64(&v[1]),
            to_ur64(&v[2]),
        ]));
    }
    if let Some(f) = exif_obj.get_field(exif::Tag::GPSLatitudeRef, exif::In::PRIMARY) {
        metadata.set_tag(ExifTag::GPSLatitudeRef(get_string_val(f)));
    }
    if let Some(f) = exif_obj.get_field(exif::Tag::GPSLongitude, exif::In::PRIMARY)
        && let exif::Value::Rational(v) = &f.value
        && v.len() >= 3
    {
        metadata.set_tag(ExifTag::GPSLongitude(vec![
            to_ur64(&v[0]),
            to_ur64(&v[1]),
            to_ur64(&v[2]),
        ]));
    }
    if let Some(f) = exif_obj.get_field(exif::Tag::GPSLongitudeRef, exif::In::PRIMARY) {
        metadata.set_tag(ExifTag::GPSLongitudeRef(get_string_val(f)));
    }
    if let Some(f) = exif_obj.get_field(exif::Tag::GPSAltitude, exif::In::PRIMARY)
        && let exif::Value::Rational(v) = &f.value
        && !v.is_empty()
    {
        metadata.set_tag(ExifTag::GPSAltitude(vec![to_ur64(&v[0])]));
    }
    if let Some(f) = exif_obj.get_field(exif::Tag::GPSAltitudeRef, exif::In::PRIMARY)
        && let Some(val) = f.value.get_uint(0)
    {
        metadata.set_tag(ExifTag::GPSAltitudeRef(vec![val as u8]));
    }
}

pub fn apply_gps_from_rawler(metadata: &mut Metadata, original_path_str: &str) {
    let original = Path::new(original_path_str);
    let Ok(raw_source) =
        source_reads::mapped(original, rawler::rawsource::RawSource::new_lazy(original))
    else {
        return;
    };
    let Ok(decoder) = rawler::get_decoder(&raw_source) else {
        return;
    };
    let Ok(meta) = decoder.raw_metadata(&raw_source, &Default::default()) else {
        return;
    };
    let Some(gps) = meta.exif.gps else {
        return;
    };
    if let Some(lat) = gps.gps_latitude {
        metadata.set_tag(ExifTag::GPSLatitude(vec![
            uR64 {
                nominator: lat[0].n,
                denominator: lat[0].d,
            },
            uR64 {
                nominator: lat[1].n,
                denominator: lat[1].d,
            },
            uR64 {
                nominator: lat[2].n,
                denominator: lat[2].d,
            },
        ]));
    }
    if let Some(lat_ref) = gps.gps_latitude_ref {
        metadata.set_tag(ExifTag::GPSLatitudeRef(lat_ref));
    }
    if let Some(lon) = gps.gps_longitude {
        metadata.set_tag(ExifTag::GPSLongitude(vec![
            uR64 {
                nominator: lon[0].n,
                denominator: lon[0].d,
            },
            uR64 {
                nominator: lon[1].n,
                denominator: lon[1].d,
            },
            uR64 {
                nominator: lon[2].n,
                denominator: lon[2].d,
            },
        ]));
    }
    if let Some(lon_ref) = gps.gps_longitude_ref {
        metadata.set_tag(ExifTag::GPSLongitudeRef(lon_ref));
    }
    if let Some(alt) = gps.gps_altitude {
        metadata.set_tag(ExifTag::GPSAltitude(vec![uR64 {
            nominator: alt.n,
            denominator: alt.d,
        }]));
    }
    if let Some(alt_ref) = gps.gps_altitude_ref {
        metadata.set_tag(ExifTag::GPSAltitudeRef(vec![alt_ref]));
    }
}

/// Name and version written as EXIF Software and XMP CreatorTool.
pub const SOFTWARE: &str = concat!("Rawtonic ", env!("CARGO_PKG_VERSION"));

/// The processing note of an export enlarged by Super Resolution, after the
/// software's name in EXIF Software and XMP CreatorTool (not an AI marking:
/// `export_processing::SUPER_RESOLUTION_IS_GENERATED`).
pub const SUPER_RESOLUTION_NOTE: &str = "Super Resolution 2x";

/// Whether exports in `output_format` carry EXIF and XMP.
pub fn embeds_metadata(output_format: &str) -> bool {
    matches!(
        output_format.to_lowercase().as_str(),
        "jpg" | "jpeg" | "png" | "tif" | "tiff" | "webp" | "avif" | "jxl"
    )
}

/// Metadata embedded in one export: EXIF (with GPS unless stripped) and the
/// XMP packet with the session's descriptive metadata.
pub struct ExportMetadata {
    pub exif: Metadata,
    pub xmp: Option<String>,
    /// The XMP carries the AI marking (IPTC Digital Source Type): an export
    /// must not be written without it.
    pub generated: bool,
}

impl ExportMetadata {
    /// Adds `note` after the software's name in EXIF Software and XMP
    /// CreatorTool (`Rawtonic 0.1.0 (Super Resolution 2x)`).
    pub fn with_software_note(mut self, note: &str) -> Self {
        let tool = format!("{SOFTWARE} ({note})");
        self.exif.set_tag(ExifTag::Software(tool.clone()));
        if let Some(xmp) = &mut self.xmp {
            *xmp = xmp.replacen(
                &format!("xmp:CreatorTool=\"{SOFTWARE}\""),
                &format!("xmp:CreatorTool=\"{tool}\""),
                1,
            );
        }
        self
    }

    /// Only the creating tool with `note`, for an export whose other
    /// metadata is stripped.
    pub fn software_note_only(note: &str) -> Result<Self, String> {
        let tool = format!("{SOFTWARE} ({note})");
        let mut exif = Metadata::new();
        exif.set_tag(ExifTag::Software(tool.clone()));
        let xmp = rawtonic_metadata::export_xmp(&rawtonic_metadata::Metadata::default(), &tool)
            .map_err(|e| format!("The software note could not be made: {e}"))?;
        Ok(Self {
            exif,
            xmp: Some(xmp),
            generated: false,
        })
    }

    /// Only the AI marking and the creating tool (EXIF Software and the XMP
    /// marking), for a photo with generated areas.
    pub fn marking_only() -> Result<Self, String> {
        let mut exif = Metadata::new();
        exif.set_tag(ExifTag::Software(SOFTWARE.to_string()));
        let xmp = rawtonic_metadata::export_xmp_with_source(
            &rawtonic_metadata::Metadata::default(),
            SOFTWARE,
            Some(rawtonic_metadata::DIGITAL_SOURCE_COMPOSITE_AI),
        )
        .map_err(|e| format!("The AI marking could not be made: {e}"))?;
        Ok(Self {
            exif,
            xmp: Some(xmp),
            generated: true,
        })
    }
}

/// The photo's metadata with the creator and copyright its exports write
/// when metadata is stripped (and its provenance manifest's author): the
/// catalog's, else the source's EXIF Artist and Copyright as the user
/// edited them (`exif_edits`), else as the file holds them; except a field
/// the user cleared in the library (`RightsCleared`), which stays empty.
pub fn export_rights(
    source: &str,
    exif_sidecar: &dyn Fn() -> Option<HashMap<String, String>>,
    catalog: &dyn Fn() -> Option<rawtonic_metadata::Metadata>,
) -> rawtonic_metadata::Metadata {
    let mut kept = catalog().unwrap_or_default();
    if kept.creator.trim().is_empty() || kept.copyright.trim().is_empty() {
        let edits = exif_sidecar().unwrap_or_default();
        let edited = |key| edits.get(key).map(|s: &String| s.trim().to_string());
        let (artist, copyright) = if let (Some(artist), Some(copyright)) =
            (edited("Artist"), edited("Copyright"))
        {
            (artist, copyright)
        } else {
            let mut rights = (String::new(), String::new());
            if let Some(exif) = read_exif_of_file(Path::new(source)) {
                let text = |tag| {
                    exif.get_field(tag, exif::In::PRIMARY)
                        .and_then(|f| match &f.value {
                            exif::Value::Ascii(values) => Some(
                                values
                                    .iter()
                                    .map(|v| {
                                        String::from_utf8_lossy(v).trim_matches('\0').to_string()
                                    })
                                    .collect::<Vec<_>>()
                                    .join(" "),
                            ),
                            _ => None,
                        })
                        .unwrap_or_default()
                };
                rights = (text(exif::Tag::Artist), text(exif::Tag::Copyright));
            } else if is_raw_file(source) {
                let loader = rawler::RawLoader::new();
                if let Ok(raw_source) = source_reads::mapped(
                    Path::new(source),
                    rawler::rawsource::RawSource::new(Path::new(source)),
                ) && let Ok(decoder) = loader.get_decoder(&raw_source)
                    && let Ok(meta) = decoder.raw_metadata(&raw_source, &Default::default())
                {
                    rights = (
                        meta.exif.artist.unwrap_or_default(),
                        meta.exif.copyright.unwrap_or_default(),
                    );
                }
            }
            (
                edited("Artist").unwrap_or(rights.0),
                edited("Copyright").unwrap_or(rights.1),
            )
        };
        // A camera pads an unset field with spaces: none is kept. A field
        // the user cleared in the library stays empty, whatever the camera
        // or an older EXIF edit says: the clear is the later decision (an
        // EXIF edit of a photo in a library is written to the library,
        // `session_bridge::write_exif_rights`) (G42).
        let cleared = kept.rights_cleared;
        if kept.creator.trim().is_empty() && !cleared.creator {
            kept.creator = artist.trim().to_string();
        }
        if kept.copyright.trim().is_empty() && !cleared.copyright {
            kept.copyright = copyright.trim().to_string();
        }
    }
    kept
}

/// What a stripped export keeps of the library metadata `metadata`:
/// creator, copyright and usage terms, and the creator contact details only
/// with `keep_creator_contact`; nothing else (no rating, keywords, captions
/// or location fields).
pub fn stripped_metadata(
    metadata: rawtonic_metadata::Metadata,
    keep_creator_contact: bool,
) -> rawtonic_metadata::Metadata {
    rawtonic_metadata::Metadata {
        creator: metadata.creator,
        copyright: metadata.copyright,
        iptc: metadata
            .iptc
            .into_iter()
            .filter(|(key, _)| {
                key == "usageTerms"
                    || (keep_creator_contact
                        && matches!(
                            rawtonic_metadata::iptc_field(key),
                            Some((_, _, rawtonic_metadata::IptcKind::Contact))
                        ))
            })
            .collect(),
        ..Default::default()
    }
}

/// The library metadata (`metadata`) an export with these settings writes
/// into its file without generated areas (an Edit With render), so a
/// library that registers the file holds no more than the file does: with
/// `keep_metadata` all of it but the culling flag, which the export's XMP
/// leaves out (`export_xmp_with_source`; GPS is EXIF, never part of it),
/// else [`stripped_metadata`]; nothing for a format that embeds none.
pub fn embedded_library_metadata(
    output_format: &str,
    keep_metadata: bool,
    keep_creator_contact: bool,
    mut metadata: rawtonic_metadata::Metadata,
) -> Option<rawtonic_metadata::Metadata> {
    if !embeds_metadata(output_format) {
        None
    } else if keep_metadata {
        metadata.flag = 0;
        Some(metadata)
    } else {
        Some(stripped_metadata(metadata, keep_creator_contact))
    }
}

/// A fresh rights-only packet. Do not copy source EXIF or source XMP: these
/// may carry camera identifiers and locations. Catalog rights avoid any source
/// read; otherwise inspect just Artist/Copyright in the cached map or source.
fn stripped_export_metadata(
    source: &str,
    generated: bool,
    keep_creator_contact: bool,
    exif_sidecar: &dyn Fn() -> Option<HashMap<String, String>>,
    catalog: &dyn Fn() -> Option<rawtonic_metadata::Metadata>,
) -> Option<ExportMetadata> {
    let kept = stripped_metadata(
        export_rights(source, exif_sidecar, catalog),
        keep_creator_contact,
    );
    if kept.creator.trim().is_empty()
        && kept.copyright.trim().is_empty()
        && kept.iptc.values().all(|v| v.trim().is_empty())
    {
        return generated
            .then(ExportMetadata::marking_only)
            .and_then(|r| r.ok());
    }
    let mut exif = Metadata::new();
    if !kept.creator.trim().is_empty() {
        exif.set_tag(ExifTag::Artist(kept.creator.trim().to_string()));
    }
    if !kept.copyright.trim().is_empty() {
        exif.set_tag(ExifTag::Copyright(kept.copyright.trim().to_string()));
    }
    exif.set_tag(ExifTag::Software(SOFTWARE.to_string()));
    let xmp = rawtonic_metadata::export_xmp_with_source(
        &kept,
        SOFTWARE,
        generated.then_some(rawtonic_metadata::DIGITAL_SOURCE_COMPOSITE_AI),
    )
    .map_err(|e| log::warn!("Export rights XMP not written: {e}"))
    .ok();
    if generated && xmp.is_none() {
        return ExportMetadata::marking_only().ok();
    }
    Some(ExportMetadata {
        exif,
        xmp,
        generated,
    })
}

/// The sensitivity fields a source states.
#[derive(Clone, Copy)]
struct SourceSensitivity {
    /// PhotographicSensitivity, 16 bits in EXIF.
    sensitivity: Option<u32>,
    /// SensitivityType.
    kind: Option<u32>,
    /// StandardOutputSensitivity, which the RAW decoder does not read.
    standard: Option<u32>,
    /// RecommendedExposureIndex.
    index: Option<u32>,
    /// ISOSpeed.
    speed: Option<u32>,
}

impl SourceSensitivity {
    fn read(exif: &Exif) -> Self {
        let get = |tag| {
            exif.get_field(tag, exif::In::PRIMARY)
                .and_then(|f| f.value.get_uint(0))
        };
        Self {
            sensitivity: get(exif::Tag::PhotographicSensitivity),
            kind: get(exif::Tag::SensitivityType),
            standard: get(exif::Tag::StandardOutputSensitivity),
            index: get(exif::Tag::RecommendedExposureIndex),
            speed: get(exif::Tag::ISOSpeed),
        }
    }

    fn above_65535(self) -> Option<u32> {
        rawtonic_metadata::iso_above_65535(
            self.sensitivity,
            self.kind,
            self.standard,
            self.index,
            self.speed,
        )
    }
}

/// Writes PhotographicSensitivity from `iso`, the source's value. Where a value
/// is above 65,535, which its 16 bits cannot hold, it keeps a lower one the
/// source states there, else it is 65,535, and the source's SensitivityType,
/// StandardOutputSensitivity, RecommendedExposureIndex and ISOSpeed go with
/// it, as far as it has them. A SensitivityType the source lacks follows from
/// the fields above 65,535 where 65,535 is written, as it stands for each of
/// them; beside a lower value nothing says which field it records.
fn set_sensitivity(metadata: &mut Metadata, iso: Option<u32>, source: SourceSensitivity) {
    if source.above_65535().is_none() && iso.is_none_or(|v| v <= u32::from(u16::MAX)) {
        if let Some(iso) = iso {
            metadata.set_tag(ExifTag::ISO(vec![iso as u16]));
        }
        return;
    }
    let short = source
        .sensitivity
        .and_then(|v| u16::try_from(v).ok())
        .filter(|&v| v > 0);
    let written = short.unwrap_or(u16::MAX);
    metadata.set_tag(ExifTag::ISO(vec![written]));
    let above = |field: Option<u32>| field.is_some_and(|v| v > u32::from(u16::MAX));
    let kind = source.kind.and_then(|v| u16::try_from(v).ok()).or_else(|| {
        if written != u16::MAX {
            return None;
        }
        // (StandardOutputSensitivity, RecommendedExposureIndex, ISOSpeed)
        match (
            above(source.standard),
            above(source.index),
            above(source.speed),
        ) {
            (true, false, false) => Some(1),
            (false, true, false) => Some(2),
            (false, false, true) => Some(3),
            (true, true, false) => Some(4),
            (true, false, true) => Some(5),
            (false, true, true) => Some(6),
            (true, true, true) => Some(7),
            (false, false, false) => None,
        }
    });
    if let Some(kind) = kind {
        metadata.set_tag(ExifTag::SensitivityType(vec![kind]));
    }
    if let Some(standard) = source.standard {
        metadata.set_tag(ExifTag::StandardOutputSensitivity(vec![standard]));
    }
    if let Some(index) = source.index {
        metadata.set_tag(ExifTag::RecommendedExposureIndex(vec![index]));
    }
    if let Some(speed) = source.speed {
        metadata.set_tag(ExifTag::ISOSpeed(vec![speed]));
    }
}

/// What the decoder's EXIF gives where the generic reader reads none (`export_metadata_with`).
/// A lens name only the catalog infers (`stated_lens_name`) is never written.
fn apply_decoder_exif(metadata: &mut Metadata, meta: RawMetadata) {
    if !meta.make.is_empty() {
        metadata.set_tag(ExifTag::Make(meta.make.clone()));
    }
    if !meta.model.is_empty() {
        metadata.set_tag(ExifTag::Model(meta.model.clone()));
    }
    let exif = meta.exif;
    if let Some(artist) = exif.artist.filter(|s| !s.trim().is_empty()) {
        metadata.set_tag(ExifTag::Artist(artist));
    }
    if let Some(copyright) = exif.copyright.filter(|s| !s.trim().is_empty()) {
        metadata.set_tag(ExifTag::Copyright(copyright));
    }
    // The decoder gives only an ASCII-typed comment (a non-TIFF RAW's
    // UNDEFINED one is not read, as for the shown map); it is written
    // with the ASCII code that type implies.
    if let Some(comment) = exif.user_comment
        && !comment
            .trim_matches(|c: char| c == '\0' || c.is_whitespace())
            .is_empty()
    {
        metadata.set_tag(ExifTag::UserComment(user_comment_bytes(
            comment.trim_matches('\0'),
        )));
    }
    if let Some(dt) = exif.date_time_original {
        metadata.set_tag(ExifTag::DateTimeOriginal(exif_datetime(&dt)));
    }
    if let Some(dt) = exif.create_date {
        metadata.set_tag(ExifTag::CreateDate(exif_datetime(&dt)));
    }
    if let Some(lens_make) = exif.lens_make.filter(|s| !s.trim().is_empty()) {
        metadata.set_tag(ExifTag::LensMake(lens_make));
    }
    if let Some(lens_model) = exif.lens_model.filter(|s| !s.trim().is_empty()) {
        metadata.set_tag(ExifTag::LensModel(lens_model));
    }
    if let Some(f) = exif.fnumber {
        metadata.set_tag(ExifTag::FNumber(vec![uR64 {
            nominator: f.n,
            denominator: f.d,
        }]));
    }
    if let Some(t) = exif.exposure_time {
        metadata.set_tag(ExifTag::ExposureTime(vec![uR64 {
            nominator: t.n,
            denominator: t.d,
        }]));
    }
    if let Some(fl) = exif.focal_length {
        metadata.set_tag(ExifTag::FocalLength(vec![uR64 {
            nominator: fl.n,
            denominator: fl.d,
        }]));
    }
    let sensitivity = SourceSensitivity {
        sensitivity: exif.iso_speed_ratings.map(u32::from),
        kind: exif.sensitivity_type.map(u32::from),
        standard: None,
        index: exif.recommended_exposure_index,
        speed: exif.iso_speed,
    };
    set_sensitivity(
        metadata,
        sensitivity.speed.or(sensitivity.sensitivity),
        sensitivity,
    );
    if let Some(ev) = exif.exposure_bias {
        metadata.set_tag(ExifTag::ExposureCompensation(vec![iR64 {
            nominator: ev.n,
            denominator: ev.d,
        }]));
    }
    if let Some(flash) = exif.flash {
        metadata.set_tag(ExifTag::Flash(vec![flash]));
    }
    if let Some(metering) = exif.metering_mode {
        metadata.set_tag(ExifTag::MeteringMode(vec![metering]));
    }
    if let Some(wb) = exif.white_balance {
        metadata.set_tag(ExifTag::WhiteBalance(vec![wb]));
    }
    if let Some(prog) = exif.exposure_program {
        metadata.set_tag(ExifTag::ExposureProgram(vec![prog]));
    }
}

/// The EXIF and XMP an export carries. Its EXIF is read from the original
/// itself (native values: rationals, the whole UserComment); `exif_sidecar`
/// returns only what the user changed of it: the EXIF text edits
/// (`exif_edits`) and a corrected capture time (`CAPTURE_CORRECTED`), never
/// the map shown, which rounds and shortens values. `catalog` is the
/// session's metadata for the source. Stripped packets allow only creator, copyright,
/// usage terms and creator contacts only when `keep_creator_contact` is true.
/// `color_space` describes the output pixels and replaces source EXIF colour tags.
/// `generated` marks a photo with areas made by a generative model in its
/// XMP (IPTC Digital Source Type), also when other metadata is stripped.
#[allow(clippy::too_many_arguments)]
pub fn export_metadata_with(
    original_path_str: &str,
    output_format: &str,
    color_space: OutputColorSpace,
    keep_metadata: bool,
    strip_gps: bool,
    keep_creator_contact: bool,
    width: u32,
    height: u32,
    generated: bool,
    exif_sidecar: &dyn Fn() -> Option<HashMap<String, String>>,
    catalog: &dyn Fn() -> Option<rawtonic_metadata::Metadata>,
) -> Option<ExportMetadata> {
    if !embeds_metadata(output_format) {
        return None;
    }
    let digital_source_type = generated.then_some(rawtonic_metadata::DIGITAL_SOURCE_COMPOSITE_AI);
    // Without the source's metadata (not kept, or the original is gone) a
    // photo with generated areas still carries the marking.
    let marking_only = || {
        generated
            .then(ExportMetadata::marking_only)
            .and_then(|made| made.map_err(|e| log::warn!("{e}")).ok())
    };
    if !keep_metadata {
        return stripped_export_metadata(
            original_path_str,
            generated,
            keep_creator_contact,
            exif_sidecar,
            catalog,
        );
    }
    let original_path = Path::new(original_path_str);
    // Rightly gone (an estimate or a rendered image whose photo is
    // offline); an export fails here (`original::Original::read`).
    if source_reads::metadata(original_path).is_err() {
        return marking_only();
    }

    // A TIFF source's IFD0 describes its own strips and sample layout, which
    // must not be copied into the export; its named fields are read below.
    let original_ext = original_path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_lowercase();
    let tiff_source = original_ext == "tiff" || original_ext == "tif";

    let mut metadata = Metadata::new();

    let full_exif_copied = !is_raw_file(original_path_str)
        && !tiff_source
        && copy_full_exif_from_source(&mut metadata, original_path, strip_gps);
    let mut source_read_success = full_exif_copied;

    if !source_read_success && let Some(exif_obj) = read_exif_of_file(original_path) {
        source_read_success = true;

        let get_string_val = |field: &exif::Field| -> String {
            match &field.value {
                exif::Value::Ascii(vec) => vec
                    .iter()
                    .map(|v| {
                        String::from_utf8_lossy(v)
                            .trim_matches(char::from(0))
                            .to_string()
                    })
                    .collect::<Vec<String>>()
                    .join(" "),
                _ => field
                    .display_value()
                    .to_string()
                    .replace("\"", "")
                    .trim()
                    .to_string(),
            }
        };

        // A blank text field (spaces or zeros, as cameras leave an
        // unset one) is not written.
        let text = |tag| {
            exif_obj
                .get_field(tag, exif::In::PRIMARY)
                .map(get_string_val)
                .filter(|s| !s.trim().is_empty())
        };
        if let Some(text) = text(exif::Tag::Make) {
            metadata.set_tag(ExifTag::Make(text));
        }
        if let Some(text) = text(exif::Tag::Model) {
            metadata.set_tag(ExifTag::Model(text));
        }
        if let Some(text) = text(exif::Tag::LensMake) {
            metadata.set_tag(ExifTag::LensMake(text));
        }
        if let Some(text) = text(exif::Tag::LensModel) {
            metadata.set_tag(ExifTag::LensModel(text));
        }
        if let Some(text) = text(exif::Tag::Artist) {
            metadata.set_tag(ExifTag::Artist(text));
        }
        if let Some(text) = text(exif::Tag::Copyright) {
            metadata.set_tag(ExifTag::Copyright(text));
        }
        if let Some(f) = exif_obj.get_field(exif::Tag::ImageDescription, exif::In::PRIMARY)
            && let Some(text) = clean_ascii_value(&f.value)
        {
            metadata.set_tag(ExifTag::ImageDescription(text));
        }
        // The whole comment with its character code, as the camera
        // wrote it (UTF-16 turned to the export's byte order).
        if let Some(f) = exif_obj.get_field(exif::Tag::UserComment, exif::In::PRIMARY)
            && let exif::Value::Undefined(bytes, _) = &f.value
            && user_comment_text(&f.value, exif_obj.little_endian()).is_some()
        {
            metadata.set_tag(ExifTag::UserComment(user_comment_little_endian(
                bytes,
                exif_obj.little_endian(),
            )));
        }
        if let Some(f) = exif_obj.get_field(exif::Tag::DateTimeOriginal, exif::In::PRIMARY) {
            metadata.set_tag(ExifTag::DateTimeOriginal(exif_datetime(&get_string_val(f))));
        }
        // Each time with its fraction and offset as the file holds it
        // (frames of one second stay apart).
        if let Some(f) = exif_obj.get_field(exif::Tag::DateTimeDigitized, exif::In::PRIMARY) {
            metadata.set_tag(ExifTag::CreateDate(exif_datetime(&get_string_val(f))));
        }
        if let Some(f) = exif_obj.get_field(exif::Tag::DateTime, exif::In::PRIMARY) {
            metadata.set_tag(ExifTag::ModifyDate(exif_datetime(&get_string_val(f))));
        }
        for (tag, set) in [
            (
                exif::Tag::SubSecTime,
                ExifTag::SubSecTime as fn(String) -> ExifTag,
            ),
            (exif::Tag::SubSecTimeOriginal, ExifTag::SubSecTimeOriginal),
            (exif::Tag::SubSecTimeDigitized, ExifTag::SubSecTimeDigitized),
            (exif::Tag::OffsetTime, ExifTag::OffsetTime),
            (exif::Tag::OffsetTimeOriginal, ExifTag::OffsetTimeOriginal),
            (exif::Tag::OffsetTimeDigitized, ExifTag::OffsetTimeDigitized),
        ] {
            if let Some(value) = text(tag) {
                metadata.set_tag(set(value.trim().to_string()));
            }
        }
        if let Some(f) = exif_obj.get_field(exif::Tag::FNumber, exif::In::PRIMARY)
            && let exif::Value::Rational(v) = &f.value
            && !v.is_empty()
        {
            metadata.set_tag(ExifTag::FNumber(vec![to_ur64(&v[0])]));
        }
        if let Some(f) = exif_obj.get_field(exif::Tag::ExposureTime, exif::In::PRIMARY)
            && let exif::Value::Rational(v) = &f.value
            && !v.is_empty()
        {
            metadata.set_tag(ExifTag::ExposureTime(vec![to_ur64(&v[0])]));
        }
        if let Some(f) = exif_obj.get_field(exif::Tag::FocalLength, exif::In::PRIMARY)
            && let exif::Value::Rational(v) = &f.value
            && !v.is_empty()
        {
            metadata.set_tag(ExifTag::FocalLength(vec![to_ur64(&v[0])]));
        }
        if let Some(f) = exif_obj.get_field(exif::Tag::ExposureBiasValue, exif::In::PRIMARY) {
            match &f.value {
                exif::Value::SRational(v) if !v.is_empty() => {
                    metadata.set_tag(ExifTag::ExposureCompensation(vec![to_ir64(&v[0])]));
                }
                exif::Value::Rational(v) if !v.is_empty() => {
                    metadata.set_tag(ExifTag::ExposureCompensation(vec![iR64 {
                        nominator: v[0].num as i32,
                        denominator: v[0].denom as i32,
                    }]));
                }
                _ => {}
            }
        }
        let sensitivity = SourceSensitivity::read(&exif_obj);
        let iso = match exif_obj.get_field(exif::Tag::PhotographicSensitivity, exif::In::PRIMARY) {
            Some(_) => sensitivity.sensitivity,
            None => sensitivity.speed,
        };
        set_sensitivity(&mut metadata, iso, sensitivity);
        if let Some(f) = exif_obj.get_field(exif::Tag::FocalLengthIn35mmFilm, exif::In::PRIMARY)
            && let Some(val) = f.value.get_uint(0)
        {
            metadata.set_tag(ExifTag::FocalLengthIn35mmFormat(vec![val as u16]));
        }
    }

    if !source_read_success && is_raw_file(original_path_str) {
        let loader = rawler::RawLoader::new();
        if let Ok(raw_source) = source_reads::mapped(
            original_path,
            rawler::rawsource::RawSource::new(original_path),
        ) && let Ok(decoder) = loader.get_decoder(&raw_source)
            && let Ok(meta) = decoder.raw_metadata(&raw_source, &Default::default())
        {
            apply_decoder_exif(&mut metadata, meta);
        }
    }

    if !strip_gps {
        if is_raw_file(original_path_str) {
            apply_gps_from_rawler(&mut metadata, original_path_str);
        } else {
            apply_gps_from_kamadak(&mut metadata, original_path);
        }
    }

    let edits = exif_sidecar();
    if let Some(edits) = &edits {
        apply_exif_edits(&mut metadata, edits);
        apply_corrected_capture_time(&mut metadata, edits);
    }
    // Session metadata (the Metadata tool) wins over the camera's and the
    // inherited sidecar's values, as in Lightroom: Creator → Artist,
    // Copyright → Copyright, Description → ImageDescription. Empty fields keep
    // what the file already carries, except a creator or copyright the user
    // cleared in the library: neither the camera's nor an older EXIF edit's
    // is written then (G42).
    let catalog = catalog().unwrap_or_default();
    for (value, tag) in [
        (&catalog.creator, ExifTag::Artist as fn(String) -> ExifTag),
        (&catalog.copyright, ExifTag::Copyright),
        (&catalog.description, ExifTag::ImageDescription),
    ] {
        if !value.trim().is_empty() {
            metadata.set_tag(tag(value.trim().to_string()));
        }
    }
    if catalog.creator.trim().is_empty() && catalog.rights_cleared.creator {
        metadata.remove_tag(ExifTag::Artist(String::new()));
    }
    if catalog.copyright.trim().is_empty() && catalog.rights_cleared.copyright {
        metadata.remove_tag(ExifTag::Copyright(String::new()));
    }

    metadata.set_tag(ExifTag::Software(SOFTWARE.to_string()));
    metadata.set_tag(ExifTag::Orientation(vec![1u16]));
    metadata.set_tag(ExifTag::ColorSpace(vec![
        if color_space == OutputColorSpace::Srgb {
            1
        } else {
            0xffff
        },
    ]));
    // A copied DCF index describes the source encoding, not the export.
    // Only sRGB and Adobe RGB have a DCF interoperability designation.
    if metadata
        .get_ifds()
        .iter()
        .any(|ifd| ifd.get_ifd_type() == ExifTagGroup::INTEROP)
    {
        metadata.remove_tag(ExifTag::InteroperabilityIndex(String::new()));
        let index = match color_space {
            OutputColorSpace::Srgb => Some("R98"),
            OutputColorSpace::AdobeRgb => Some("R03"),
            OutputColorSpace::DisplayP3 | OutputColorSpace::ProPhoto => None,
        };
        if let Some(index) = index {
            metadata.set_tag(ExifTag::InteroperabilityIndex(index.to_string()));
        }
    }
    if width > 0 && height > 0 {
        metadata.set_tag(ExifTag::ExifImageWidth(vec![width]));
        metadata.set_tag(ExifTag::ExifImageHeight(vec![height]));
    }

    let xmp = rawtonic_metadata::export_xmp_with_source(&catalog, SOFTWARE, digital_source_type)
        .map_err(|e| log::warn!("Export XMP not written: {e}"))
        .ok();
    if generated && xmp.is_none() {
        return marking_only();
    }
    Some(ExportMetadata {
        exif: metadata,
        xmp,
        generated,
    })
}

/// Most bytes of TIFF-structured EXIF one JPEG APP1 segment holds: the 16-bit
/// segment length (65,535) less its own two bytes and the `Exif\0\0` header.
const JPEG_EXIF_MAX: usize = 65_535 - 2 - 6;

/// EXIF tags that are never dropped to make EXIF fit one JPEG segment:
/// authorship and rights, camera and lens identity, capture time and
/// exposure, the output's colour description and size, and the structure
/// tags. GPS (own IFD) is kept as well. Everything else is capture-only
/// detail (MakerNote, UserComment, print and tone data, ...) that goes
/// largest first.
fn jpeg_exif_is_essential(tag: u16, group: ExifTagGroup) -> bool {
    group == ExifTagGroup::GPS
        || matches!(
            tag,
            // IFD0: description, make, model, orientation, resolution, software,
            // date, artist, copyright, and the sub-IFD pointers.
            0x010e | 0x010f | 0x0110 | 0x0112 | 0x011a | 0x011b | 0x0128 | 0x0131
                | 0x0132 | 0x013b | 0x8298 | 0x8769 | 0x8825 | 0xa005
                // Exposure, ISO, date/time original/digitised with sub-seconds and
                // offsets, focal length, flash, colour space, size, lens.
                | 0x829a | 0x829d | 0x8822 | 0x8827 | 0x8830 | 0x8831 | 0x8832 | 0x8833 | 0x9003 | 0x9004 | 0x9010
                | 0x9011 | 0x9012 | 0x9201 | 0x9202 | 0x9203 | 0x9204 | 0x9207
                | 0x9208 | 0x9209 | 0x920a | 0x9290 | 0x9291 | 0x9292 | 0xa001
                | 0xa002 | 0xa003 | 0xa402 | 0xa403 | 0xa404 | 0xa405 | 0xa406
                | 0xa431 | 0xa432 | 0xa433 | 0xa434 | 0xa435
        )
}

/// `exif` as it fits one JPEG APP1 segment. An EXIF block over 65,527 bytes
/// would overflow the segment's 16-bit length and corrupt the file, so the
/// largest capture-only values go first until it fits; essential fields
/// (`jpeg_exif_is_essential`) stay. Unchanged when it already fits.
fn fit_exif_to_jpeg_segment(exif: &Metadata) -> Result<Metadata, String> {
    let size = |m: &Metadata| m.encode().map(|b| b.len()).map_err(|e| e.to_string());
    let mut current = size(exif)?;
    if current <= JPEG_EXIF_MAX {
        return Ok(Metadata::clone(exif));
    }
    let endian = exif.get_endian();
    let mut candidates: Vec<(usize, u16, ExifTagGroup)> = exif
        .get_ifds()
        .iter()
        .filter(|ifd| ifd.get_generic_ifd_nr() == 0)
        .flat_map(|ifd| ifd.get_tags())
        .filter(|tag| !jpeg_exif_is_essential(tag.as_u16(), tag.get_group()))
        .map(|tag| {
            (
                tag.value_as_u8_vec(&endian).len(),
                tag.as_u16(),
                tag.get_group(),
            )
        })
        .collect();
    candidates.sort_by_key(|c| std::cmp::Reverse(c.0));
    let mut fitted = Metadata::clone(exif);
    for (bytes, tag, group) in candidates {
        if current <= JPEG_EXIF_MAX {
            break;
        }
        log::warn!(
            "JPEG export: EXIF tag {tag:#06x} ({bytes} bytes) dropped, EXIF exceeds one segment"
        );
        fitted.remove_tag_by_hex_group(tag, group);
        current = size(&fitted)?;
    }
    if current > JPEG_EXIF_MAX {
        return Err(format!(
            "the essential EXIF fields need {current} bytes, one JPEG segment holds {JPEG_EXIF_MAX}"
        ));
    }
    Ok(fitted)
}

/// Embeds `metadata` in encoded export bytes. AVIF takes its EXIF at encoding
/// time; its XMP (with the AI marking) is added here as a `mime` item.
pub fn embed_export_metadata(
    image_bytes: &mut Vec<u8>,
    output_format: &str,
    metadata: &ExportMetadata,
) -> Result<(), String> {
    let xmp = metadata.xmp.as_deref().map(str::as_bytes);
    let tiff_exif = || metadata.exif.encode().map_err(|e| e.to_string());
    match output_format.to_lowercase().as_str() {
        "jpg" | "jpeg" => {
            fit_exif_to_jpeg_segment(&metadata.exif)?
                .write_to_vec(image_bytes, FileExtension::JPEG)
                .map_err(|e| e.to_string())?;
            if let Some(xmp) = xmp {
                crate::xmp_embed::jpeg_insert_xmp(image_bytes, xmp)?;
            }
        }
        "png" => {
            crate::xmp_embed::png_insert_exif(image_bytes, &tiff_exif()?)?;
            if let Some(xmp) = xmp {
                crate::xmp_embed::png_insert_xmp(image_bytes, xmp)?;
            }
        }
        // TIFFs come from the image encoder without EXIF; little_exif would
        // re-encode the whole file, so the directories are appended instead.
        "tif" | "tiff" => crate::tiff_exif::append_exif(image_bytes, &metadata.exif, xmp)?,
        "webp" => {
            *image_bytes =
                crate::webp_container::set_chunks(image_bytes, None, Some(&tiff_exif()?), xmp)?;
        }
        // EXIF is written by the AVIF encoder; XMP becomes a mime item.
        "avif" => {
            if let Some(xmp) = xmp {
                *image_bytes = crate::avif_container::set_metadata(image_bytes, None, Some(xmp))?;
            }
        }
        "jxl" => {
            if !image_bytes.starts_with(&[0xff, 0x0a]) {
                return Err("JPEG XL export is not a bare codestream".to_string());
            }
            *image_bytes = crate::xmp_embed::jxl_container(image_bytes, Some(&tiff_exif()?), xmp);
        }
        _ => {}
    }
    Ok(())
}

/// `image_path`'s editor sidecar (the primary photo's). Built from the path
/// itself, so a non-UTF-8 file name is kept as it is.
pub fn get_primary_sidecar_path(image_path: &Path) -> PathBuf {
    image_path.with_file_name(rawtonic_metadata::photo_ref::sidecar_name(image_path, None))
}

pub fn get_rrexif_path(image_path: &Path) -> PathBuf {
    let mut filename = image_path.file_name().unwrap_or_default().to_os_string();
    filename.push(".rrexif");
    image_path.with_file_name(filename)
}

/// The EXIF map for the import loupe, read from the TIFF directories or
/// the RAW decoder's proprietary headers. Lens enrichment of standard
/// TIFF/EXIF does not affect the exposure fields this caller shows.
pub fn import_header_exif(file: &std::fs::File, len: u64) -> Option<HashMap<String, String>> {
    // The reader reserves an address space as large as the TIFF.
    let size = usize::try_from(len).ok().filter(|&size| size <= 1 << 30)?;
    rawtonic_engine::preview_ranges::probe_file(file, len, |probe, reader| {
        if let Some(structure) = tiff_structure_from(probe, size) {
            let exif = exif::Reader::new().read_raw(structure).ok()?;
            return extract_metadata_from_exif(Some(exif), &|| None);
        }
        let metadata = rawler::global_loader().read_header_metadata(reader).ok()?;
        extract_metadata_from_exif(None, &|| Some(metadata.clone()))
    })
}

pub fn read_exif_data_from_bytes(path: &str, file_bytes: &[u8]) -> HashMap<String, String> {
    exif_data_with(path, file_bytes, &|| read_raw_metadata(file_bytes))
}

/// `read_exif_data_from_bytes` of a file the caller holds as a shared
/// buffer (e.g. its mapping): the decoder reads it in place instead of
/// from a copy of every byte (`RawSource::new_from_shared`), so a cold file
/// on a disk or share is read only where its metadata lies.
pub fn read_exif_data_from_shared(
    path: &str,
    file: std::sync::Arc<dyn AsRef<[u8]> + Send + Sync + std::panic::RefUnwindSafe>,
) -> HashMap<String, String> {
    let raw_metadata =
        || raw_metadata_of(&rawler::rawsource::RawSource::new_from_shared(file.clone()));
    exif_data_with(path, (*file).as_ref(), &raw_metadata)
}

fn exif_data_with(
    path: &str,
    file_bytes: &[u8],
    raw_metadata: &dyn Fn() -> Option<RawMetadata>,
) -> HashMap<String, String> {
    if is_raw_file(path)
        && let Some(map) = extract_metadata_with(file_bytes, raw_metadata)
    {
        return map;
    }

    let mut exif_data = HashMap::new();
    if let Some(exif) = read_exif(file_bytes) {
        for field in exif.fields() {
            let raw_val = match &field.value {
                _ if field.tag == exif::Tag::UserComment => {
                    match user_comment_text(&field.value, exif.little_endian()) {
                        Some(v) => v,
                        None => continue,
                    }
                }
                exif::Value::Ascii(_) => match clean_ascii_value(&field.value) {
                    Some(v) => v,
                    None => continue,
                },
                exif::Value::Rational(v) if field.tag == exif::Tag::LensSpecification => {
                    match format_lens_specification(v) {
                        Some(s) => s,
                        None => continue,
                    }
                }
                _ => field.display_value().with_unit(&exif).to_string(),
            };
            exif_data.insert(field.tag.to_string(), truncate_large_exif(&raw_val));
        }
        if let Some(iso) = SourceSensitivity::read(&exif).above_65535() {
            exif_data.insert("PhotographicSensitivity".to_string(), iso.to_string());
        }
    }
    exif_data
}

/// A recipe saved while its photo could not be read gets its lens
/// parameters resolved from the photo before it renders
/// (`rawtonic_engine::lens_recipe::resolve_unresolved`).
pub fn resolve_unresolved_lens(recipe: &mut Value, source: &Path) -> Result<(), String> {
    if !rawtonic_engine::lens_recipe::is_unresolved(recipe) {
        return Ok(());
    }
    // Readable again: facts registered while it was offline are stale (as
    // image loading drops them, `preview_proxy::prepare_offline`). A cloud
    // file is neither read (that downloads it) nor counted as back.
    let available = rawtonic_engine::lens_recipe::readable(source);
    if available {
        rawtonic_engine::source_facts::forget(&source.to_string_lossy());
    }
    let exif = available
        .then(|| source_reads::read(source).ok())
        .flatten()
        .map(|bytes| read_exif_data_from_bytes(&source.to_string_lossy(), &bytes))
        .filter(|exif| !exif.is_empty());
    let lens_db = rawtonic_engine::lens_correction::global_lens_db();
    rawtonic_engine::lens_recipe::resolve_unresolved(recipe, &exif, lens_db.as_deref(), source)
}

/// The recipe as every render uses it: lens parameters saved while the
/// photo could not be read resolved now (`resolve_unresolved_lens`; its
/// error is returned after the defaults are filled in, for the callers that
/// must not render without them), then the camera's defaults for a
/// never-edited photo (`camera_crop::apply_default` for a new recipe,
/// `embedded_lens::apply_default`), and the photo's
/// orientation for Lightroom items imported before imports recorded it
/// (`record_lightroom_orientation`).
pub fn prepare_recipe_lens(recipe: &mut Value, source: &Path) -> Result<(), String> {
    let new = rawtonic_engine::image_processing::is_new_recipe(recipe);
    let resolved = resolve_unresolved_lens(recipe, source);
    // A new recipe takes the camera's crop from the file. Facts the previews
    // registered while the original was disconnected (older than what the
    // file says, e.g. a Fujifilm RAF's aspect ratio before facts version 23)
    // end with its reconnect, even if nothing opened the photo since: the
    // direct export of a never-edited photo never goes through Develop's
    // `prepare_offline`. A cloud file waiting for its download is not back.
    if new && rawtonic_engine::lens_recipe::readable(source) {
        rawtonic_engine::source_facts::forget(&source.to_string_lossy());
    }
    rawtonic_engine::camera_crop::apply_default(recipe, source);
    let defaults = rawtonic_engine::embedded_lens::apply_default_checked(recipe, source, new);
    record_lightroom_orientation(recipe, source);
    resolved.and(defaults)
}

/// Records the photo's orientation in Lightroom spots and red eye
/// corrections imported before imports recorded it
/// (`lightroom_retouch::needs_orientation`), so they render.
pub fn record_lightroom_orientation(recipe: &mut Value, source: &Path) {
    if rawtonic_engine::lightroom_retouch::needs_orientation(recipe)
        && rawtonic_engine::lens_recipe::readable(source)
        && let Ok(bytes) = source_reads::read(source)
    {
        let orientation =
            rawtonic_engine::image_loader::source_orientation(&bytes, &source.to_string_lossy());
        rawtonic_engine::lightroom_retouch::set_orientation(recipe, orientation);
    }
}

#[cfg(test)]
mod iso_tests;

#[cfg(test)]
mod tests {

    /// chrono kept a leap second when it wrote the EXIF form (DEPC1).
    #[test]
    fn a_leap_second_is_written_as_it_was_read() {
        for (kept, written) in [
            ("2016:12:31 23:59:60", "2016:12:31 23:59:60"),
            ("2016-12-31 23:59:60", "2016:12:31 23:59:60"),
            ("2016-12-31T23:59:60.5", "2016:12:31 23:59:60"),
            ("2016:12:31 23:59:59", "2016:12:31 23:59:59"),
        ] {
            assert_eq!(super::exif_datetime(kept), written, "{kept}");
        }
    }

    /// chrono 0.4's readings of local wall times at both daylight-saving
    /// changes of 2026 in Zurich, for each of its backends (DEPC1). Unix
    /// values were measured with chrono on macOS; Windows values follow
    /// chrono's `lookup_with_dst_transitions` (offset/local/mod.rs).
    #[test]
    fn local_wall_times_at_daylight_saving_changes_read_as_chrono_did() {
        use super::{LocalRules, creation_datetime_in};
        let zone = jiff::tz::TimeZone::get("Europe/Zurich").unwrap();
        let read = |text: &str, rules| {
            let dt = jiff::civil::DateTime::strptime("%Y-%m-%d %H:%M:%S%.f", text).unwrap();
            let t = creation_datetime_in(&zone, dt, rules);
            (t.as_second(), t.subsec_nanosecond())
        };
        for (text, unix, windows) in [
            (
                "2026-07-01 12:00:00",
                (1_782_900_000, 0),
                (1_782_900_000, 0),
            ),
            // Spring forward, 02:00 → 03:00.
            (
                "2026-03-29 01:59:59",
                (1_774_745_999, 0),
                (1_774_745_999, 0),
            ),
            (
                "2026-03-29 02:00:00",
                (1_774_746_000, 0),
                (1_774_746_000, 0),
            ),
            (
                "2026-03-29 02:00:00.5",
                (1_774_746_000, 500_000_000),
                (1_774_749_600, 500_000_000),
            ),
            (
                "2026-03-29 02:30:00",
                (1_774_751_400, 0),
                (1_774_751_400, 0),
            ),
            (
                "2026-03-29 02:59:59.5",
                (1_774_753_199, 500_000_000),
                (1_774_753_199, 500_000_000),
            ),
            (
                "2026-03-29 03:00:00",
                (1_774_746_000, 0),
                (1_774_746_000, 0),
            ),
            // Fall back, 03:00 → 02:00.
            (
                "2026-10-25 01:59:59",
                (1_792_886_399, 0),
                (1_792_886_399, 0),
            ),
            (
                "2026-10-25 02:00:00",
                (1_792_890_000, 0),
                (1_792_886_400, 0),
            ),
            (
                "2026-10-25 02:30:00",
                (1_792_891_800, 0),
                (1_792_888_200, 0),
            ),
            (
                "2026-10-25 03:00:00",
                (1_792_893_600, 0),
                (1_792_890_000, 0),
            ),
            (
                "2026-10-25 03:00:00.5",
                (1_792_893_600, 500_000_000),
                (1_792_893_600, 500_000_000),
            ),
        ] {
            assert_eq!(read(text, LocalRules::Unix), unix, "Unix {text}");
            assert_eq!(read(text, LocalRules::Windows), windows, "Windows {text}");
        }
    }

    use super::*;

    #[test]
    fn every_render_resolves_a_recipe_saved_while_its_photo_was_unreadable() {
        use rawtonic_engine::lens_correction::{
            lenses_for_maker, load_lensfun_dir, resolve_lens_params, set_global_lens_db,
        };
        use rawtonic_engine::lens_recipe::{LENS_PROFILE_FOR, LENS_UNRESOLVED, is_unresolved};
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join("lenses.xml"),
            r#"<lensdatabase><lens>
                <maker>Canon</maker><model>Canon RF 24-70mm F2.8L IS USM</model><mount>Canon RF</mount>
                <cropfactor>1.0</cropfactor>
                <calibration>
                    <distortion model="ptlens" focal="24" a="0.03" b="-0.09" c="0.06"/>
                    <distortion model="ptlens" focal="70" a="0.002" b="0.004" c="-0.003"/>
                </calibration>
            </lens></lensdatabase>"#,
        )
        .unwrap();
        let db = load_lensfun_dir(tmp.path());
        let lenses = lenses_for_maker(&db, "Canon");
        let zoom = lenses[0].get_display_name(&lenses);
        let fallback = resolve_lens_params(&db, "Canon", &zoom, 50.0, None, None, None).unwrap();
        set_global_lens_db(std::sync::Arc::new(db));
        // The photo is back (a file without EXIF here); the recipe still
        // carries another lens's parameters from the offline save.
        let photo = tmp.path().join("scan.png");
        std::fs::write(&photo, b"no exif").unwrap();
        // Facts registered while it was offline are stale once it is back.
        let photo_str = photo.to_string_lossy();
        rawtonic_engine::source_facts::register(&photo_str, Default::default());
        let mut recipe = serde_json::json!({
            "lensCorrectionMode": "manual", "lensMaker": "Canon", "lensModel": zoom,
            "lensDistortionParams": {"k1": 0.5},
            LENS_PROFILE_FOR: LENS_UNRESOLVED,
        });
        super::prepare_recipe_lens(&mut recipe, &photo).unwrap();
        assert!(!is_unresolved(&recipe));
        assert!(rawtonic_engine::source_facts::registered(&photo_str).is_none());
        assert_eq!(
            recipe["lensDistortionParams"],
            serde_json::to_value(fallback).unwrap()
        );
        // Still offline: an error for the export, the recipe as it was.
        let mut offline = serde_json::json!({
            "lensCorrectionMode": "manual", "lensMaker": "Canon", "lensModel": "Canon RF 24-70mm F2.8L IS USM",
            LENS_PROFILE_FOR: LENS_UNRESOLVED,
        });
        assert!(
            super::prepare_recipe_lens(&mut offline, std::path::Path::new("/offline/IMG_1.CR3"))
                .is_err()
        );
        assert!(is_unresolved(&offline));
    }

    /// Every render takes a new recipe's camera crop with its versions, in
    /// the frame it asks for: a never-edited photo and a Library Reset's
    /// recipe alike; an edit keeps its own.
    #[test]
    fn every_render_gives_a_new_recipe_the_cameras_crop_and_versions() {
        use rawtonic_engine::source_facts::{SourceFacts, VERSION, register};
        use serde_json::Value;
        let path = "/offline/prepare-camera-crop.CR3";
        register(
            path,
            SourceFacts {
                version: VERSION,
                frames: Some(vec![0, 1]),
                camera_crop: Some(vec![0, 376, 4000, 2248]),
                ..Default::default()
            },
        );
        let prepared = |mut recipe: Value| {
            // The photo is offline: the error is the unresolved lens only.
            let _ = super::prepare_recipe_lens(&mut recipe, std::path::Path::new(path));
            recipe
        };
        for new in [serde_json::json!({}), Value::Null] {
            let recipe = prepared(new);
            assert_eq!(recipe["crop"]["y"], 376);
            assert_eq!(recipe["crop"]["height"], 2248);
            assert_eq!(recipe["aspectRatio"], 4000.0 / 2248.0);
            assert_eq!(
                recipe["sourceFrameVersion"],
                rawtonic_engine::source_frame::VERSION
            );
            assert!(recipe["renderVersion"].is_u64());
        }
        // A Reset of a frame 1 edit crops; one of a frame 0 edit does not
        // (the camera's crop of that frame is not known), versions either way.
        let reset = prepared(serde_json::json!({"sourceFrameVersion": 1}));
        assert_eq!(reset["crop"]["width"], 4000);
        let legacy = prepared(serde_json::json!({"sourceFrameVersion": 0}));
        assert!(legacy.get("crop").is_none());
        assert!(legacy["renderVersion"].is_u64());
        // An edit keeps its own crop.
        let edit = prepared(serde_json::json!({"exposure": 1.0}));
        assert!(edit.get("crop").is_none());
    }

    /// G28 (CCL1 should_fix): the direct export of a never-edited RAW that
    /// was disconnected and is back takes the camera's crop from its file,
    /// not from the facts its previews registered meanwhile (here a crop
    /// the file does not have, as an older RAF's empty crop is the other
    /// way round). A photo still offline keeps its previews' facts.
    #[test]
    fn a_reconnected_raw_takes_its_new_recipes_crop_from_the_file() {
        use rawtonic_engine::source_facts::{SourceFacts, VERSION, forget, register, registered};
        let dir = tempfile::tempdir().unwrap();
        let photo = dir.path().join("reconnected.dng");
        std::fs::write(
            &photo,
            include_bytes!("../../../third_party/rawler/src/decoders/dng_lossy_jpeg_test.dng"),
        )
        .unwrap();
        let key = photo.to_string_lossy().into_owned();
        let prepared = || {
            let mut recipe = serde_json::json!({});
            let _ = super::prepare_recipe_lens(&mut recipe, &photo);
            recipe
        };
        let from_the_file = prepared();
        let stale = SourceFacts {
            version: VERSION,
            frames: Some(vec![0, 1]),
            camera_crop: Some(vec![0, 376, 4000, 2248]),
            ..Default::default()
        };
        register(&key, stale);
        let after_reconnect = prepared();
        let dropped = registered(&key).is_none();
        forget(&key);
        assert_eq!(
            after_reconnect["crop"], from_the_file["crop"],
            "the crop of the file, not of the facts registered while it was away"
        );
        assert_ne!(after_reconnect["crop"]["y"], 376);
        assert!(dropped, "back online: the file again");

        // Still disconnected: what the previews keep stands in for the file.
        let away = dir.path().join("away.dng");
        std::fs::rename(&photo, &away).unwrap();
        register(
            &key,
            SourceFacts {
                version: VERSION,
                frames: Some(vec![0, 1]),
                camera_crop: Some(vec![0, 376, 4000, 2248]),
                ..Default::default()
            },
        );
        let offline = prepared();
        forget(&key);
        assert_eq!(offline["crop"]["y"], 376);
    }

    #[test]
    fn user_comment_shows_its_text_not_hex() {
        use super::user_comment_text;
        let undefined = |bytes: &[u8]| exif::Value::Undefined(bytes.to_vec(), 0);
        assert_eq!(user_comment_text(&undefined(&[0; 72]), true), None);
        assert_eq!(
            user_comment_text(&undefined(b"ASCII\0\0\0Hello  "), true).as_deref(),
            Some("Hello")
        );
        assert_eq!(
            user_comment_text(&undefined(b"\0\0\0\0\0\0\0\0        "), false),
            None
        );
        let mut unicode = b"UNICODE\0".to_vec();
        unicode.extend("Grüße".encode_utf16().flat_map(u16::to_le_bytes));
        assert_eq!(
            user_comment_text(&undefined(&unicode), true).as_deref(),
            Some("Grüße")
        );
    }

    use super::exif_datetime;

    #[test]
    fn what_a_library_registers_for_an_export_is_what_its_xmp_carries() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("photo.jpg");
        std::fs::write(&source, b"no exif").unwrap();
        let library = rawtonic_metadata::Metadata {
            rating: 4,
            label: "Red".into(),
            flag: 1,
            creator: "Photographer".into(),
            copyright: "All rights reserved".into(),
            title: "Private title".into(),
            description: "Private caption".into(),
            keywords: vec!["Private keyword".into()],
            iptc: [
                ("creatorEmail".into(), "photo@example.invalid".into()),
                ("usageTerms".into(), "Licensed use only".into()),
                ("city".into(), "Private city".into()),
                (
                    "digitalSourceType".into(),
                    "http://cv.iptc.org/newscodes/digitalsourcetype/digitalCapture".into(),
                ),
            ]
            .into(),
            ..Default::default()
        };
        for (keep_metadata, contact) in [(true, false), (false, false), (false, true)] {
            let catalog = || Some(library.clone());
            let written = super::export_metadata_with(
                source.to_str().unwrap(),
                "tiff",
                rawtonic_engine::output_color_space::OutputColorSpace::AdobeRgb,
                keep_metadata,
                true,
                contact,
                8,
                8,
                false,
                &|| None,
                &catalog,
            )
            .unwrap();
            let (carried, _) = rawtonic_metadata::read_xmp(&written.xmp.unwrap()).unwrap();
            let registered =
                super::embedded_library_metadata("tiff", keep_metadata, contact, library.clone())
                    .unwrap();
            assert_eq!(
                registered, carried,
                "keep {keep_metadata}, contact {contact}"
            );
        }
        assert_eq!(
            super::embedded_library_metadata("dng", true, true, library),
            None
        );
    }

    #[test]
    fn stripped_export_keeps_rights_and_contacts_but_no_camera_or_location() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("photo.jpg");
        std::fs::write(&source, b"no exif").unwrap();
        let sidecar = || {
            Some(std::collections::HashMap::from([
                ("Artist".into(), "Camera creator".into()),
                ("Copyright".into(), "Camera copyright".into()),
                ("Model".into(), "Secret camera".into()),
            ]))
        };
        for generated in [false, true] {
            let catalog = || {
                Some(rawtonic_metadata::Metadata {
                    creator: "Photographer".into(),
                    copyright: "All rights reserved".into(),
                    title: "Private title".into(),
                    keywords: vec!["Private keyword".into()],
                    iptc: [
                        ("creatorEmail".into(), "photo@example.invalid".into()),
                        ("usageTerms".into(), "Licensed use only".into()),
                        ("city".into(), "Private city".into()),
                    ]
                    .into(),
                    ..Default::default()
                })
            };
            let result = super::export_metadata_with(
                source.to_str().unwrap(),
                "jpeg",
                rawtonic_engine::output_color_space::OutputColorSpace::Srgb,
                false,
                false,
                true,
                8,
                8,
                generated,
                &sidecar,
                &catalog,
            )
            .expect("rights survive stripping");
            let xmp = result.xmp.unwrap();
            let (kept, _) = rawtonic_metadata::read_xmp(&xmp).unwrap();
            assert_eq!(kept.creator, "Photographer");
            assert_eq!(kept.copyright, "All rights reserved");
            assert_eq!(kept.iptc.len(), if generated { 3 } else { 2 });
            assert_eq!(
                kept.iptc.get("digitalSourceType").map(String::as_str),
                generated.then_some(rawtonic_metadata::DIGITAL_SOURCE_COMPOSITE_AI)
            );
            assert_eq!(kept.iptc["creatorEmail"], "photo@example.invalid");
            assert_eq!(kept.iptc["usageTerms"], "Licensed use only");
            assert!(kept.title.is_empty() && kept.keywords.is_empty());
            assert_eq!(
                xmp.contains(rawtonic_metadata::DIGITAL_SOURCE_COMPOSITE_AI),
                generated
            );
            for ifd in result.exif.get_ifds() {
                for tag in ifd.get_tags() {
                    assert!(
                        matches!(
                            tag,
                            little_exif::exif_tag::ExifTag::Artist(_)
                                | little_exif::exif_tag::ExifTag::Copyright(_)
                                | little_exif::exif_tag::ExifTag::Software(_)
                        ),
                        "unexpected tag: {tag:?}"
                    );
                }
            }
        }
        let result = super::export_metadata_with(
            source.to_str().unwrap(),
            "jpeg",
            rawtonic_engine::output_color_space::OutputColorSpace::Srgb,
            false,
            false,
            false,
            8,
            8,
            false,
            &sidecar,
            &|| None,
        )
        .unwrap();
        let (kept, _) = rawtonic_metadata::read_xmp(&result.xmp.unwrap()).unwrap();
        assert_eq!(kept.creator, "Camera creator");
        assert_eq!(kept.copyright, "Camera copyright");
    }
    #[test]
    fn stripped_packet_builder_itself_requires_contact_opt_in() {
        let catalog = || {
            Some(rawtonic_metadata::Metadata {
                creator: "Creator".into(),
                copyright: "Copyright".into(),
                iptc: [
                    ("creatorEmail".into(), "photo@example.invalid".into()),
                    ("usageTerms".into(), "Licensed use".into()),
                ]
                .into(),
                ..Default::default()
            })
        };
        let metadata = super::export_metadata_with(
            "/nonexistent.jpg",
            "jpeg",
            rawtonic_engine::output_color_space::OutputColorSpace::Srgb,
            false,
            false,
            false,
            4,
            4,
            false,
            &|| None,
            &catalog,
        )
        .unwrap();
        let (kept, _) = rawtonic_metadata::read_xmp(&metadata.xmp.unwrap()).unwrap();
        assert_eq!(kept.creator, "Creator");
        assert_eq!(kept.copyright, "Copyright");
        assert_eq!(kept.iptc["usageTerms"], "Licensed use");
        assert!(!kept.iptc.contains_key("creatorEmail"));
    }

    #[test]
    fn generated_areas_are_marked_even_without_metadata() {
        let none = || None;
        let marked = |keep| {
            super::export_metadata_with(
                "/nonexistent/photo.jpg",
                "jpeg",
                rawtonic_engine::output_color_space::OutputColorSpace::Srgb,
                keep,
                false,
                false,
                8,
                8,
                true,
                &none,
                &|| None,
            )
        };
        let stripped = marked(false).expect("marking without metadata");
        assert!(
            stripped
                .xmp
                .unwrap()
                .contains(rawtonic_metadata::DIGITAL_SOURCE_COMPOSITE_AI)
        );
        let plain = super::export_metadata_with(
            "/nonexistent/photo.jpg",
            "jpeg",
            rawtonic_engine::output_color_space::OutputColorSpace::Srgb,
            false,
            false,
            false,
            8,
            8,
            false,
            &none,
            &|| None,
        );
        assert!(
            plain.is_none(),
            "nothing without metadata or generated areas"
        );
    }

    fn described_lens(make: &str, model: &str) -> rawler::lens::LensDescription {
        use rawler::formats::tiff::Rational;
        rawler::lens::LensDescription {
            identifiers: rawler::lens::LensIdentifier {
                name: None,
                id: None,
                nikon_id: None,
                olympus_id: None,
            },
            mount: String::new(),
            lens_make: make.into(),
            lens_model: model.into(),
            focal_range: [Rational::new(24, 1), Rational::new(70, 1)],
            aperture_range: [Rational::new(28, 10), Rational::new(28, 10)],
            lens_name: format!("{make} {model}"),
        }
    }

    /// The maker note's lens where the EXIF tags name none (D800: Nikon's
    /// lens data), the candidates of a shared lens ID where the EXIF name
    /// states no aperture (EOS 650D, "24-70mm"), nothing read for a full
    /// EXIF name.
    #[test]
    fn maker_note_lens_fills_what_exif_lacks() {
        use rawtonic_engine::lens_detect::{LENS_CANDIDATES, MAKER_NOTE_LENS_READ};
        let with_lens = || {
            Some(RawMetadata {
                lens: Some(described_lens(
                    "Nikon",
                    "AF-S Zoom-Nikkor 24-70mm f/2.8G ED",
                )),
                ..Default::default()
            })
        };
        let mut d800 = HashMap::from([("Make".to_string(), "NIKON CORPORATION".to_string())]);
        super::add_maker_note_lens(&mut d800, &with_lens);
        assert_eq!(
            d800[LENS_CANDIDATES],
            "Nikon AF-S Zoom-Nikkor 24-70mm f/2.8G ED"
        );
        // Detection only: the exported LensModel/LensMake stay the file's.
        assert!(!d800.contains_key("LensModel") && !d800.contains_key("LensMake"));
        assert!(!super::needs_maker_note_lens("a.NEF", &d800));

        let shared = || {
            Some(RawMetadata {
                lens_candidates: vec![
                    described_lens("Sigma", "24-70mm f/2.8 IF EX DG HSM"),
                    described_lens("Tamron", "SP 24-70mm f/2.8 Di VC USD"),
                ],
                ..Default::default()
            })
        };
        let mut eos650d = HashMap::from([("LensModel".to_string(), "24-70mm".to_string())]);
        assert!(super::needs_maker_note_lens("a.CR2", &eos650d));
        super::add_maker_note_lens(&mut eos650d, &shared);
        assert_eq!(eos650d["LensModel"], "24-70mm");
        assert_eq!(
            eos650d[LENS_CANDIDATES],
            "Sigma 24-70mm f/2.8 IF EX DG HSM; Tamron SP 24-70mm f/2.8 Di VC USD"
        );
        assert_eq!(eos650d[MAKER_NOTE_LENS_READ], "1");

        let mut named = HashMap::from([(
            "LensModel".to_string(),
            "EF-M 15-45mm f/3.5-6.3 IS STM".to_string(),
        )]);
        super::add_maker_note_lens(&mut named, &|| {
            panic!("a full EXIF name reads no maker note")
        });
        assert_eq!(named.len(), 1);
        assert!(!super::needs_maker_note_lens("a.CR3", &named));
    }

    #[test]
    fn exif_edits_are_the_text_fields_and_capture_time_the_user_changed() {
        let map = |entries: &[(&str, &str)]| -> HashMap<String, String> {
            entries
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect()
        };
        let own = map(&[
            ("Artist", "Camera Owner"),
            ("UserComment", "camera"),
            ("ExposureTime", "1/3 s"),
            ("DateTimeOriginal", "2026-10-30 23:30:00"),
        ]);
        // A copy of the read map changes nothing, quotes or not.
        let mut shown = own.clone();
        shown.insert("Artist".into(), "\"Camera Owner\"".into());
        assert!(super::exif_edits(&shown, &own).is_empty());
        // An edit, a removal, a new field; other fields never count.
        shown.remove("Artist");
        shown.insert("Copyright".into(), "Me".into());
        shown.insert("ExposureTime".into(), "1 s".into());
        shown.insert("UserComment".into(), "0x41534349490000004869".into());
        assert_eq!(
            super::exif_edits(&shown, &own),
            map(&[("Artist", ""), ("Copyright", "Me")]),
            "a legacy hex dump of the comment is no edit"
        );
        // Text a user typed is an edit, also when it starts like a dump.
        shown.insert("UserComment".into(), "0x2026".into());
        assert_eq!(super::exif_edits(&shown, &own)["UserComment"], "0x2026");
        shown.insert("ImageDescription".into(), "0x Studio".into());
        assert_eq!(
            super::exif_edits(&shown, &own)["ImageDescription"],
            "0x Studio"
        );
        shown.insert("DateTimeOriginal".into(), "2026-10-31 00:30:00".into());
        let edits = super::exif_edits(&shown, &own);
        assert_eq!(edits["DateTimeOriginal"], "2026-10-31 00:30:00");
        assert!(edits.contains_key(CAPTURE_CORRECTED));
    }

    #[test]
    fn an_older_copy_of_the_read_exif_is_reduced_to_the_users_overrides() {
        let map = |entries: &[(&str, &str)]| -> HashMap<String, String> {
            entries
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect()
        };
        let own = map(&[
            ("Make", "Maker"),
            ("Artist", "Camera Owner"),
            ("Copyright", "Studio"),
            ("ExposureTime", "1/3 s"),
            ("DateTimeOriginal", "2026-10-30 23:30:00"),
            ("SubSecTimeOriginal", "05"),
        ]);
        // A plain copy holds no override.
        assert!(super::overrides_of_copy(&own, &own).is_empty());
        // A copy with the user's edits keeps just them: a changed and a
        // removed text field, a corrected capture time without a fraction;
        // an older reader's value of a field the file has is not one.
        let mut copied = own.clone();
        copied.insert("Artist".into(), "Ana".into());
        copied.remove("Copyright");
        copied.insert("DateTimeOriginal".into(), "2026-10-31 00:30:00".into());
        copied.remove("SubSecTimeOriginal");
        copied.insert("ExposureTime".into(), "0.4 s".into());
        let overrides = super::overrides_of_copy(&copied, &own);
        assert_eq!(
            overrides,
            map(&[
                ("Artist", "Ana"),
                ("Copyright", ""),
                ("DateTimeOriginal", "2026-10-31 00:30:00"),
                ("SubSecTimeOriginal", ""),
                ("OffsetTimeOriginal", ""),
            ])
        );
        // What they show is the copy's EXIF on the file's other fields, and
        // an export reads the same edits from either.
        let shown = super::with_exif_overrides(&overrides, &own);
        assert_eq!(shown["Artist"], "Ana");
        assert!(!shown.contains_key("Copyright"));
        assert!(!shown.contains_key("SubSecTimeOriginal"));
        assert_eq!(shown["Make"], "Maker");
        assert_eq!(shown["ExposureTime"], "1/3 s", "the file's own");
        assert_eq!(
            super::exif_edits(&shown, &own),
            super::exif_edits(&copied, &own)
        );
        // An empty copy (older builds: every field removed) removes the
        // text fields; a field the file has not (carried over) stays.
        let empty = super::overrides_of_copy(&HashMap::new(), &own);
        assert_eq!(empty, map(&[("Artist", ""), ("Copyright", "")]));
        let carried = map(&[("Make", "Scanner"), ("LensModel", "50mm")]);
        assert_eq!(
            super::overrides_of_copy(&carried, &map(&[("Make", "Scanner")])),
            map(&[("LensModel", "50mm")])
        );
        // Saved text stays as saved: quotes, and an ellipsis where the file
        // has no such field (no reader's placeholder then).
        let saved = map(&[
            ("Make", "Maker"),
            ("Artist", "\"Camera Owner\""),
            ("ImageDescription", r#"The band "Echo""#),
            ("UserComment", "..."),
        ]);
        let overrides = super::overrides_of_copy(&saved, &own);
        assert_eq!(overrides["ImageDescription"], r#"The band "Echo""#);
        assert_eq!(overrides["UserComment"], "...");
        // An export embeds overrides as saved.
        let edits = super::exif_edits_of(None, Some(&overrides), &own);
        assert_eq!(edits["ImageDescription"], r#"The band "Echo""#);
        assert_eq!(edits["UserComment"], "...");
        assert_eq!(edits["Copyright"], "", "the copy removed it");
        assert!(
            !edits.contains_key("Artist"),
            "a reader's quotes are no edit"
        );
        // An older copy alone exports as before.
        assert_eq!(
            super::exif_edits_of(Some(&copied), None, &own),
            super::exif_edits(&copied, &own)
        );
        // Reducing a copy changes no export: a caption whose only change is
        // quotes inside it, quotes an older reader wrapped a value in, an
        // ellipsis or hex dump over the camera's comment, one where it has
        // none, a removal, a capture time.
        let file = map(&[
            ("Make", "Maker"),
            ("Artist", "Camera Owner"),
            ("ImageDescription", "The band Echo tonight"),
            ("UserComment", "camera"),
            ("DateTimeOriginal", "2026-10-30 23:30:00"),
        ]);
        for copy in [
            map(&[
                ("Make", "Maker"),
                ("ImageDescription", r#"The band "Echo" tonight"#),
            ]),
            map(&[
                ("Make", "Maker"),
                ("Artist", "\"Camera Owner\""),
                ("UserComment", "..."),
            ]),
            map(&[
                ("Make", "Maker"),
                ("UserComment", "0x4153434949000000616263"),
            ]),
            map(&[("Make", "Maker"), ("Copyright", "...")]),
            map(&[
                ("Make", "Maker"),
                ("DateTimeOriginal", "2026-10-31 00:30:00"),
            ]),
            HashMap::new(),
        ] {
            let overrides = super::overrides_of_copy(&copy, &file);
            assert_eq!(
                super::exif_edits_of(None, Some(&overrides), &file),
                super::exif_edits_of(Some(&copy), None, &file),
                "{copy:?}"
            );
        }
        let quoted = map(&[("ImageDescription", r#"The band "Echo" tonight"#)]);
        assert_eq!(
            super::overrides_of_copy(&quoted, &file)["ImageDescription"],
            r#"The band "Echo" tonight"#
        );
        // An override leaves every field it has not as the file has it.
        let shown = super::with_exif_overrides(&map(&[("Artist", "Ana")]), &own);
        assert_eq!(shown["Copyright"], "Studio");
        assert_eq!(shown["SubSecTimeOriginal"], "05");
    }

    #[test]
    fn a_user_comment_carries_its_character_code_in_the_exports_byte_order() {
        assert_eq!(super::user_comment_bytes("Hi"), b"ASCII\0\0\0Hi");
        assert_eq!(super::user_comment_bytes("é"), b"UNICODE\0\xe9\0");
        let big = b"UNICODE\0\0\xe9\0A";
        assert_eq!(
            super::user_comment_little_endian(big, false),
            b"UNICODE\0\xe9\0A\0"
        );
        assert_eq!(super::user_comment_little_endian(big, true), big);
        let ascii = b"ASCII\0\0\0Hi";
        assert_eq!(super::user_comment_little_endian(ascii, false), ascii);
    }

    /// EXF1 (round 3): a Keep Metadata export of a TIFF-based RAW carries
    /// each of its times with the fraction and offset the file holds, in
    /// their own tags; a corrected capture time replaces only the original's.
    #[test]
    fn a_raw_export_keeps_each_capture_time_with_its_fraction_and_offset() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("camera.dng");
        let mut file = Metadata::new();
        file.set_tag(ExifTag::Make("Maker".into()));
        file.set_tag(ExifTag::DateTimeOriginal("2026:10:30 23:30:00".into()));
        file.set_tag(ExifTag::CreateDate("2026:10:30 23:30:01".into()));
        file.set_tag(ExifTag::ModifyDate("2026:11:01 10:00:00".into()));
        file.set_tag(ExifTag::SubSecTime("1".into()));
        file.set_tag(ExifTag::SubSecTimeOriginal("05".into()));
        file.set_tag(ExifTag::SubSecTimeDigitized("06".into()));
        file.set_tag(ExifTag::OffsetTime("+01:00".into()));
        file.set_tag(ExifTag::OffsetTimeOriginal("+02:00".into()));
        file.set_tag(ExifTag::OffsetTimeDigitized("+03:00".into()));
        std::fs::write(&source, file.encode().unwrap()).unwrap();
        let path = source.to_str().unwrap();
        let exported = |edits: Option<HashMap<String, String>>| {
            let metadata = super::export_metadata_with(
                path,
                "jpg",
                OutputColorSpace::Srgb,
                true,
                false,
                false,
                32,
                24,
                false,
                &|| edits.clone(),
                &|| None,
            )
            .unwrap();
            let mut jpeg = small_jpeg();
            embed_export_metadata(&mut jpeg, "jpg", &metadata).unwrap();
            let read = jpeg_exif_tags(&jpeg);
            [
                exif::Tag::DateTimeOriginal,
                exif::Tag::DateTimeDigitized,
                exif::Tag::DateTime,
                exif::Tag::SubSecTime,
                exif::Tag::SubSecTimeOriginal,
                exif::Tag::SubSecTimeDigitized,
                exif::Tag::OffsetTime,
                exif::Tag::OffsetTimeOriginal,
                exif::Tag::OffsetTimeDigitized,
            ]
            .map(|tag| {
                read.get_field(tag, exif::In::PRIMARY)
                    .and_then(|f| clean_ascii_value(&f.value))
            })
        };
        let own = [
            "2026:10:30 23:30:00",
            "2026:10:30 23:30:01",
            "2026:11:01 10:00:00",
            "1",
            "05",
            "06",
            "+01:00",
            "+02:00",
            "+03:00",
        ]
        .map(|v| Some(v.to_string()));
        assert_eq!(exported(None), own);
        let mut corrected = HashMap::new();
        mark_corrected_capture(
            &mut corrected,
            &[
                ("DateTimeOriginal", Some("2026-10-31 00:30:00".into())),
                ("SubSecTimeOriginal", Some("07".into())),
                ("OffsetTimeOriginal", None),
            ],
        );
        let mut expected = own.clone();
        expected[0] = Some("2026:10:31 00:30:00".into());
        expected[4] = Some("07".into());
        expected[7] = None;
        assert_eq!(exported(Some(corrected)), expected);
    }

    #[test]
    fn maker_note_lens_candidates_stay_out_of_the_export() {
        use super::OutputColorSpace;
        use rawtonic_engine::lens_detect::LENS_CANDIDATES;

        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("photo.CR3");
        // Exercise the fallback by supplying the fields the RAW decoder
        // returns when the container has no EXIF our generic reader can open.
        let bytes = b"no generic EXIF";
        std::fs::write(&source, bytes).unwrap();
        let path = source.to_str().unwrap();
        let map = super::exif_data_with(path, bytes, &|| {
            let mut metadata = RawMetadata {
                make: "Canon".into(),
                lens_candidates: vec![
                    described_lens("Sigma", "24-70mm f/2.8 IF EX DG HSM"),
                    described_lens("Tamron", "SP 24-70mm f/2.8 Di VC USD"),
                ],
                ..Default::default()
            };
            metadata.exif.lens_model = Some("24-70mm".into());
            metadata.exif.lens_make = Some("Canon".into());
            Some(metadata)
        });
        assert!(map[LENS_CANDIDATES].contains("Sigma"));
        assert!(map[LENS_CANDIDATES].contains("Tamron"));
        let metadata = super::export_metadata_with(
            path,
            "jpg",
            OutputColorSpace::Srgb,
            true,
            false,
            false,
            32,
            24,
            false,
            &|| Some(map.clone()),
            &|| None,
        )
        .unwrap();
        // The shown map is no source of the export's EXIF (EXF1): a lens
        // the maker note names never becomes LensModel or LensMake.
        let mut jpeg = small_jpeg();
        embed_export_metadata(&mut jpeg, "jpg", &metadata).unwrap();
        let read = jpeg_exif_tags(&jpeg);
        for tag in [exif::Tag::LensModel, exif::Tag::LensMake] {
            assert!(read.get_field(tag, exif::In::PRIMARY).is_none(), "{tag}");
        }
    }

    /// A lens name only the catalog infers from the maker note (a Pentax
    /// DNG's LensRec, a Canon CR3's CMT2 name: `stated_lens_name`, LENSID1)
    /// is for the Library: the Keep-Metadata export's decoder fallback
    /// writes the file's own tags (the camera's make and model reach the
    /// JPEG) and never that name as LensModel or LensMake; the file's own
    /// lens tags are written.
    #[test]
    fn catalog_only_lens_name_stays_out_of_the_export() {
        let exported = |lens_model: Option<&str>| {
            let mut metadata = Metadata::new();
            let mut raw = RawMetadata {
                make: "PENTAX".into(),
                model: "K-x".into(),
                stated_lens_name: Some("Pentax smc PENTAX-DA L 18-55mm F3.5-5.6".into()),
                ..Default::default()
            };
            raw.exif.lens_model = lens_model.map(Into::into);
            super::apply_decoder_exif(&mut metadata, raw);
            let mut jpeg = small_jpeg();
            let export = ExportMetadata {
                exif: metadata,
                xmp: None,
                generated: false,
            };
            embed_export_metadata(&mut jpeg, "jpg", &export).unwrap();
            jpeg_exif_tags(&jpeg)
        };
        let read = exported(None);
        let text = |read: &exif::Exif, tag| {
            read.get_field(tag, exif::In::PRIMARY)
                .map(|f| f.display_value().to_string())
        };
        assert!(
            text(&read, exif::Tag::Model)
                .unwrap_or_default()
                .contains("K-x"),
            "the decoder's own tags reach the JPEG"
        );
        for tag in [exif::Tag::LensModel, exif::Tag::LensMake] {
            assert!(read.get_field(tag, exif::In::PRIMARY).is_none(), "{tag}");
        }
        let own = exported(Some("smc PENTAX-DA 50mm F1.8"));
        assert!(
            text(&own, exif::Tag::LensModel)
                .unwrap_or_default()
                .contains("50mm F1.8")
        );
    }

    /// A little-endian TIFF whose EXIF holds FocalLength 50 mm and, when
    /// given, FocalLengthIn35mmFilm.
    fn tiff_with_focal_length(equivalent: Option<u16>) -> Vec<u8> {
        let entries = 1 + u16::from(equivalent.is_some());
        let exif_ifd = 26u32;
        let rational_at = exif_ifd + 2 + 12 * u32::from(entries) + 4;
        let mut tiff = b"II\x2a\x00".to_vec();
        tiff.extend(8u32.to_le_bytes());
        tiff.extend(1u16.to_le_bytes());
        tiff.extend(0x8769u16.to_le_bytes());
        tiff.extend(4u16.to_le_bytes());
        tiff.extend(1u32.to_le_bytes());
        tiff.extend(exif_ifd.to_le_bytes());
        tiff.extend(0u32.to_le_bytes());
        tiff.extend(entries.to_le_bytes());
        tiff.extend(0x920Au16.to_le_bytes());
        tiff.extend(5u16.to_le_bytes());
        tiff.extend(1u32.to_le_bytes());
        tiff.extend(rational_at.to_le_bytes());
        if let Some(equivalent) = equivalent {
            tiff.extend(0xA405u16.to_le_bytes());
            tiff.extend(3u16.to_le_bytes());
            tiff.extend(1u32.to_le_bytes());
            tiff.extend(u32::from(equivalent).to_le_bytes());
        }
        tiff.extend(0u32.to_le_bytes());
        tiff.extend(50u32.to_le_bytes());
        tiff.extend(1u32.to_le_bytes());
        tiff
    }

    /// The 35 mm equivalent is the photo's own, never the focal length again
    /// (which made lens profiles take every body for full frame).
    #[test]
    fn the_35mm_equivalent_is_read_not_copied_from_the_focal_length() {
        let without = super::extract_metadata(&tiff_with_focal_length(None)).unwrap();
        assert_eq!(without.get("FocalLength").map(String::as_str), Some("50"));
        assert_eq!(without.get("FocalLengthIn35mmFilm"), None);
        let with = super::extract_metadata(&tiff_with_focal_length(Some(80))).unwrap();
        assert_eq!(with.get("FocalLength").map(String::as_str), Some("50"));
        let equivalent = with.get("FocalLengthIn35mmFilm").unwrap();
        assert!(equivalent.starts_with("80"), "{equivalent}");
    }

    /// A TIFF's EXIF is read from its IFDs and field values alone: the same
    /// fields as kamadak-exif's whole-file read, image data never copied.
    #[test]
    fn tiff_exif_is_read_without_its_image_data() {
        let mut tiff = tiff_with_focal_length(Some(80));
        let image_data = tiff.len()..tiff.len() + 65536;
        tiff.extend(std::iter::repeat_n(0xAB, image_data.len()));
        let fields = |exif: &Exif| -> Vec<String> {
            exif.fields()
                .map(|f| {
                    format!(
                        "{} {} {}",
                        f.ifd_num,
                        f.tag,
                        f.display_value().with_unit(exif)
                    )
                })
                .collect()
        };
        let whole = exif::Reader::new()
            .read_from_container(&mut Cursor::new(&tiff[..]))
            .unwrap();
        let read = super::read_exif(&tiff).unwrap();
        assert_eq!(fields(&read), fields(&whole));
        assert!(fields(&read).iter().any(|f| f.contains("FocalLength ")));
        let structure = super::tiff_structure(&tiff).unwrap();
        assert_eq!(structure.len(), tiff.len());
        // Copied by whole 4 KB pages: the image data past the tags' page stays zero.
        assert!(structure[4096..image_data.end].iter().all(|b| *b == 0));
        for path in ["photo.dng", "photo.tif"] {
            assert_eq!(
                super::read_exif_data_from_shared(path, std::sync::Arc::new(tiff.clone())),
                super::read_exif_data_from_bytes(path, &tiff),
            );
        }
        assert!(super::tiff_structure(b"FUJIFILMCCD-RAW ").is_none());
    }

    /// A small TIFF whose IFD0 points to an Exif IFD with `pointer`'s type
    /// and count (inline, or an out-of-line array whose first value is the
    /// offset), the Exif IFD holding an out-of-line rational FocalLength;
    /// `next` is IFD0's next-IFD offset.
    fn tiff_with_pointer(big_endian: bool, typ: u16, count: u32, next: u32) -> Vec<u8> {
        let w16 = |v: u16| {
            if big_endian {
                v.to_be_bytes()
            } else {
                v.to_le_bytes()
            }
        };
        let w32 = |v: u32| {
            if big_endian {
                v.to_be_bytes()
            } else {
                v.to_le_bytes()
            }
        };
        let exif_ifd: u32 = 64;
        let mut t = if big_endian {
            b"MM\x00\x2a".to_vec()
        } else {
            b"II\x2a\x00".to_vec()
        };
        t.extend(w32(8));
        t.extend(w16(1));
        t.extend(w16(0x8769));
        t.extend(w16(typ));
        t.extend(w32(count));
        let unit = match typ {
            1 => 1,
            3 => 2,
            _ => 4,
        };
        let array_at: u32 = 40;
        if unit * count <= 4 {
            let mut inline = [0u8; 4];
            match typ {
                1 => inline[0] = exif_ifd as u8,
                3 => inline[..2].copy_from_slice(&w16(exif_ifd as u16)),
                _ => inline.copy_from_slice(&w32(exif_ifd)),
            }
            t.extend(inline);
        } else {
            t.extend(w32(array_at));
        }
        t.extend(w32(next));
        t.resize(array_at as usize, 0);
        match typ {
            1 => t.extend(std::iter::repeat_n(exif_ifd as u8, count as usize)),
            3 => (0..count).for_each(|_| t.extend(w16(exif_ifd as u16))),
            _ => (0..count).for_each(|_| t.extend(w32(exif_ifd))),
        }
        t.resize(exif_ifd as usize, 0);
        t.extend(w16(1));
        t.extend(w16(0x920A));
        t.extend(w16(5));
        t.extend(w32(1));
        // The value on a later page: read only by following the pointer.
        let rational_at: u32 = 3 * 4096;
        t.extend(w32(rational_at));
        t.extend(w32(0));
        t.resize(rational_at as usize, 0xAB);
        t.extend(w32(35));
        t.extend(w32(1));
        t.extend(std::iter::repeat_n(0xAB, 8192));
        t
    }

    /// The TIFF prepass reads what kamadak-exif's parser reads: child IFD
    /// pointers of every type and placement it accepts, malformed files
    /// failing as on the whole file, an IFD chain that loops walked once.
    #[test]
    fn tiff_exif_prepass_reads_what_the_parser_reads() {
        let fields = |exif: Option<Exif>| -> Option<Vec<String>> {
            exif.map(|exif| {
                exif.fields()
                    .map(|f| format!("{} {} {}", f.ifd_num, f.tag, f.display_value()))
                    .collect()
            })
        };
        let whole = |tiff: &[u8]| {
            fields(
                exif::Reader::new()
                    .read_from_container(&mut Cursor::new(tiff))
                    .ok(),
            )
        };
        let mut cases = Vec::new();
        for big_endian in [false, true] {
            for (typ, count) in [(1, 1), (3, 1), (4, 1), (1, 6), (3, 3), (4, 2)] {
                cases.push(tiff_with_pointer(big_endian, typ, count, 0));
            }
            // A next-IFD offset back to IFD0 (a loop) and one past the end.
            cases.push(tiff_with_pointer(big_endian, 4, 1, 8));
            cases.push(tiff_with_pointer(big_endian, 4, 1, 1 << 30));
            // An out-of-line pointer array running past the end of the file
            // (a small array whose declared count is raised).
            let mut long = tiff_with_pointer(big_endian, 4, 2, 0);
            let count = if big_endian {
                (1u32 << 28).to_be_bytes()
            } else {
                (1u32 << 28).to_le_bytes()
            };
            long[14..18].copy_from_slice(&count);
            cases.push(long);
            // IFD0 cut short: its entries run past the end of the file.
            let mut cut = tiff_with_pointer(big_endian, 4, 1, 0);
            let entries = if big_endian {
                400u16.to_be_bytes()
            } else {
                400u16.to_le_bytes()
            };
            cut[8..10].copy_from_slice(&entries);
            cut.truncate(4200);
            cases.push(cut);
            // A valid IFD0 whose next IFD, on a page of its own, declares
            // more entries than the file holds.
            let second: u32 = 6 * 4096;
            let mut tail = tiff_with_pointer(big_endian, 4, 1, second);
            tail.resize(second as usize, 0xAB);
            tail.extend(if big_endian {
                400u16.to_be_bytes()
            } else {
                400u16.to_le_bytes()
            });
            tail.extend([0u8; 30]);
            cases.push(tail);
        }
        for (i, tiff) in cases.iter().enumerate() {
            let expected = whole(tiff);
            assert_eq!(fields(super::read_exif(tiff)), expected, "case {i}");
        }
        for case in &cases[..6] {
            assert!(
                whole(case)
                    .unwrap()
                    .iter()
                    .any(|f| f.contains("FocalLength 35"))
            );
        }
    }

    /// The primary sidecar is the photo's path with `.rrdata` pushed onto
    /// its file name: a name that is not UTF-8 stays byte for byte (a
    /// `PhotoRef` would make it lossy), and every UTF-8 name keeps the one
    /// the written-out form gave.
    #[cfg(unix)]
    #[test]
    fn a_primary_sidecar_keeps_a_non_utf8_name() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        use std::path::Path;
        let photo = Path::new("/p").join(OsStr::from_bytes(b"Gr\xfcn .raf"));
        let sidecar = super::get_primary_sidecar_path(&photo);
        assert_eq!(sidecar.parent(), Some(Path::new("/p")));
        assert_eq!(
            sidecar.file_name().unwrap().as_encoded_bytes(),
            b"Gr\xfcn .raf.rrdata"
        );
        for name in ["a.raf", "a.b.c.jpg", "2019.07.14 DSC_1234.ARW", ".hidden"] {
            assert_eq!(
                super::get_primary_sidecar_path(Path::new("/p").join(name).as_path()),
                Path::new("/p").join(format!("{name}.rrdata"))
            );
        }
    }

    #[test]
    fn exif_dates_use_colons() {
        assert_eq!(exif_datetime("2020-07-10 07:34:38"), "2020:07:10 07:34:38");
        assert_eq!(
            exif_datetime("\"2020:07:10 07:34:38\""),
            "2020:07:10 07:34:38"
        );
        assert_eq!(
            exif_datetime("2020-07-10T07:34:38.25"),
            "2020:07:10 07:34:38"
        );
        assert_eq!(exif_datetime(" unknown "), "unknown");
    }

    fn big_exif_metadata(maker_note: usize, user_comment: usize) -> ExportMetadata {
        let mut exif = Metadata::new();
        exif.set_tag(ExifTag::Make("Synthetic".to_string()));
        exif.set_tag(ExifTag::Model("Camera 1".to_string()));
        exif.set_tag(ExifTag::Copyright("(c) Test Author".to_string()));
        exif.set_tag(ExifTag::Software(SOFTWARE.to_string()));
        exif.set_tag(ExifTag::DateTimeOriginal("2024:05:01 10:20:30".to_string()));
        exif.set_tag(ExifTag::LensModel("Lens 35mm".to_string()));
        exif.set_tag(ExifTag::GPSLatitudeRef("N".to_string()));
        exif.set_tag(ExifTag::MakerNote(vec![7; maker_note]));
        exif.set_tag(ExifTag::UserComment(vec![b'x'; user_comment]));
        ExportMetadata {
            exif,
            xmp: None,
            generated: false,
        }
    }

    fn small_jpeg() -> Vec<u8> {
        let image =
            image::RgbImage::from_fn(32, 24, |x, y| image::Rgb([x as u8 * 7, y as u8 * 9, 90]));
        let mut bytes = Vec::new();
        image::DynamicImage::ImageRgb8(image)
            .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Jpeg)
            .unwrap();
        bytes
    }

    /// A JPEG whose own EXIF holds the camera's Artist and Copyright.
    fn camera_rights_jpeg(dir: &Path) -> String {
        let mut exif = Metadata::new();
        exif.set_tag(ExifTag::Artist("Camera Artist".to_string()));
        exif.set_tag(ExifTag::Copyright("Camera Copyright".to_string()));
        let mut jpeg = small_jpeg();
        embed_export_metadata(
            &mut jpeg,
            "jpg",
            &ExportMetadata {
                exif,
                xmp: None,
                generated: false,
            },
        )
        .unwrap();
        let path = dir.join("camera.jpg");
        std::fs::write(&path, jpeg).unwrap();
        path.to_string_lossy().into_owned()
    }

    /// The Artist and Copyright an export writes into its EXIF.
    fn rights_written(metadata: &ExportMetadata) -> (Option<String>, Option<String>) {
        let (mut artist, mut copyright) = (None, None);
        for ifd in metadata.exif.get_ifds() {
            for tag in ifd.get_tags() {
                match tag {
                    ExifTag::Artist(text) => artist = Some(text.clone()),
                    ExifTag::Copyright(text) => copyright = Some(text.clone()),
                    _ => {}
                }
            }
        }
        (artist, copyright)
    }

    fn library_rights(
        creator: &str,
        copyright: &str,
        cleared: (bool, bool),
    ) -> Option<rawtonic_metadata::Metadata> {
        let mut meta = rawtonic_metadata::Metadata {
            creator: creator.into(),
            copyright: copyright.into(),
            ..Default::default()
        };
        meta.rights_cleared.creator = cleared.0;
        meta.rights_cleared.copyright = cleared.1;
        Some(meta)
    }

    /// G42: a creator or copyright the user cleared in the library stays
    /// empty in both export paths; a field never filled (a library from
    /// before the record) and a photo of no library take the camera's.
    #[test]
    fn a_cleared_creator_or_copyright_is_not_taken_from_the_camera() {
        let temp = tempfile::tempdir().unwrap();
        let path = camera_rights_jpeg(temp.path());
        let no_edits = || None;
        let rights = |catalog: Option<rawtonic_metadata::Metadata>| {
            let kept = super::export_rights(&path, &no_edits, &|| catalog.clone());
            (kept.creator, kept.copyright)
        };
        let camera = ("Camera Artist".to_string(), "Camera Copyright".to_string());
        let none = (String::new(), String::new());
        // Stripped path (and the provenance author): the camera's without a
        // clear, whether the photo is in a library or not.
        assert_eq!(rights(None), camera);
        assert_eq!(rights(library_rights("", "", (false, false))), camera);
        // Cleared: stays empty, field by field.
        assert_eq!(rights(library_rights("", "", (true, true))), none);
        assert_eq!(
            rights(library_rights("", "", (false, true))),
            ("Camera Artist".to_string(), String::new())
        );
        // Text in the library always wins; a cleared record beside text is moot.
        assert_eq!(
            rights(library_rights("Ada", "© Ada", (true, true))),
            ("Ada".to_string(), "© Ada".to_string())
        );
        // An EXIF edit saved before the clear (the photo was edited outside
        // a library, then added) does not bring the text back; with no clear
        // recorded it still applies, as before.
        let edits = || {
            Some(std::collections::HashMap::from([
                ("Artist".to_string(), "Ana".to_string()),
                ("Copyright".to_string(), String::new()),
            ]))
        };
        let kept = super::export_rights(&path, &edits, &|| library_rights("", "", (true, true)));
        assert_eq!((kept.creator.as_str(), kept.copyright.as_str()), ("", ""));
        let kept = super::export_rights(&path, &edits, &|| library_rights("", "", (false, false)));
        assert_eq!(
            (kept.creator.as_str(), kept.copyright.as_str()),
            ("Ana", "")
        );

        // Full metadata path: the camera's tags are copied, then removed for
        // a cleared field; the XMP carries none either.
        let full = |catalog: Option<rawtonic_metadata::Metadata>| {
            super::export_metadata_with(
                &path,
                "jpeg",
                rawtonic_engine::output_color_space::OutputColorSpace::Srgb,
                true,
                false,
                false,
                8,
                8,
                false,
                &no_edits,
                &|| catalog.clone(),
            )
            .unwrap()
        };
        let camera_tags = (
            Some("Camera Artist".to_string()),
            Some("Camera Copyright".to_string()),
        );
        assert_eq!(rights_written(&full(None)), camera_tags);
        assert_eq!(
            rights_written(&full(library_rights("", "", (false, false)))),
            camera_tags
        );
        let cleared = full(library_rights("", "", (true, true)));
        assert_eq!(rights_written(&cleared), (None, None));
        let (xmp, _) = rawtonic_metadata::read_xmp(&cleared.xmp.unwrap()).unwrap();
        assert!(xmp.creator.is_empty() && xmp.copyright.is_empty());
        let one = full(library_rights("", "", (true, false)));
        assert_eq!(
            rights_written(&one),
            (None, Some("Camera Copyright".to_string()))
        );
        let typed = full(library_rights("Ada", "", (true, true)));
        assert_eq!(rights_written(&typed), (Some("Ada".to_string()), None));
        // An EXIF edit saved before the clear does not bring the text back.
        let edited = super::export_metadata_with(
            &path,
            "jpeg",
            rawtonic_engine::output_color_space::OutputColorSpace::Srgb,
            true,
            false,
            false,
            8,
            8,
            false,
            &|| {
                Some(std::collections::HashMap::from([(
                    "Artist".to_string(),
                    "Ana".to_string(),
                )]))
            },
            &|| library_rights("", "", (true, true)),
        )
        .unwrap();
        assert_eq!(rights_written(&edited), (None, None));
    }

    fn jpeg_exif_tags(jpeg: &[u8]) -> exif::Exif {
        exif::Reader::new()
            .read_from_container(&mut Cursor::new(jpeg))
            .expect("the JPEG's EXIF reads back")
    }

    #[test]
    fn jpeg_export_with_more_than_one_segment_of_exif_stays_a_valid_jpeg() {
        let plain = small_jpeg();
        let before = image::load_from_memory(&plain).unwrap();
        // Exercise the upper end of the 70–200 KB maker-note lead.
        let metadata = big_exif_metadata(200_000, 20_000);
        let mut jpeg = plain.clone();
        embed_export_metadata(&mut jpeg, "jpg", &metadata).unwrap();

        let after = image::load_from_memory(&jpeg).expect("a valid JPEG");
        assert_eq!(after.as_bytes(), before.as_bytes());
        let read = jpeg_exif_tags(&jpeg);
        for (tag, want) in [
            (exif::Tag::Make, "Synthetic"),
            (exif::Tag::Model, "Camera 1"),
            (exif::Tag::Copyright, "(c) Test Author"),
            (exif::Tag::LensModel, "Lens 35mm"),
        ] {
            let field = read.get_field(tag, exif::In::PRIMARY).expect("kept");
            assert!(field.display_value().to_string().contains(want), "{tag}");
        }
        assert!(
            read.get_field(exif::Tag::DateTimeOriginal, exif::In::PRIMARY)
                .is_some()
        );
        assert!(
            read.get_field(exif::Tag::GPSLatitudeRef, exif::In::PRIMARY)
                .is_some()
        );
        assert!(
            read.get_field(exif::Tag::MakerNote, exif::In::PRIMARY)
                .is_none()
        );
    }

    #[test]
    fn jpeg_export_keeps_every_exif_value_that_fits_one_segment() {
        let mut jpeg = small_jpeg();
        let metadata = big_exif_metadata(30_000, 20_000);
        embed_export_metadata(&mut jpeg, "jpg", &metadata).unwrap();
        image::load_from_memory(&jpeg).expect("a valid JPEG");
        let read = jpeg_exif_tags(&jpeg);
        assert!(
            read.get_field(exif::Tag::MakerNote, exif::In::PRIMARY)
                .is_some()
        );
        assert!(
            read.get_field(exif::Tag::UserComment, exif::In::PRIMARY)
                .is_some()
        );
    }

    #[test]
    fn jpeg_export_drops_the_largest_capture_values_first() {
        let mut jpeg = small_jpeg();
        let metadata = big_exif_metadata(50_000, 30_000);
        embed_export_metadata(&mut jpeg, "jpg", &metadata).unwrap();
        image::load_from_memory(&jpeg).expect("a valid JPEG");
        let read = jpeg_exif_tags(&jpeg);
        assert!(
            read.get_field(exif::Tag::MakerNote, exif::In::PRIMARY)
                .is_none()
        );
        assert!(
            read.get_field(exif::Tag::UserComment, exif::In::PRIMARY)
                .is_some()
        );
    }

    /// A hierarchical keyword reaches JPEG and TIFF exports as Lightroom
    /// exports one: every level (the parents too) a term of `dc:subject`,
    /// the path in `lr:hierarchicalSubject`, read back as the same keyword.
    #[test]
    fn jpeg_and_tiff_exports_carry_the_keyword_hierarchy() {
        use image::ImageFormat;
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("photo.jpg");
        let pixels = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            8,
            8,
            image::Rgb([40, 50, 60]),
        ));
        pixels.save(&original).unwrap();
        let catalog = || {
            Some(rawtonic_metadata::Metadata {
                keywords: vec!["Animals|Dogs".into(), "holiday".into()],
                ..Default::default()
            })
        };
        for (format, ext) in [(ImageFormat::Jpeg, "jpeg"), (ImageFormat::Tiff, "tiff")] {
            let metadata = super::export_metadata_with(
                original.to_str().unwrap(),
                ext,
                rawtonic_engine::output_color_space::OutputColorSpace::Srgb,
                true,
                false,
                false,
                8,
                8,
                false,
                &|| None,
                &catalog,
            )
            .expect(ext);
            let mut bytes = Vec::new();
            pixels
                .write_to(&mut Cursor::new(&mut bytes), format)
                .unwrap();
            embed_export_metadata(&mut bytes, ext, &metadata).unwrap();
            let text = String::from_utf8_lossy(&bytes);
            let start = text.find("<x:xmpmeta").expect(ext);
            let end = text.find("</x:xmpmeta>").expect(ext) + "</x:xmpmeta>".len();
            let packet = &text[start..end];
            assert!(
                packet.contains(
                    "<dc:subject><rdf:Bag><rdf:li>Animals</rdf:li><rdf:li>Dogs</rdf:li><rdf:li>holiday</rdf:li></rdf:Bag></dc:subject>"
                ),
                "{ext}: {packet}"
            );
            assert!(
                packet.contains(
                    "<lr:hierarchicalSubject><rdf:Bag><rdf:li>Animals|Dogs</rdf:li></rdf:Bag></lr:hierarchicalSubject>"
                ),
                "{ext}"
            );
            let (read, _) = rawtonic_metadata::read_xmp(packet).unwrap();
            assert_eq!(read.keywords, ["Animals|Dogs", "holiday"], "{ext}");
        }
    }

    #[test]
    fn png_webp_and_tiff_exports_keep_exif_beyond_64_kb() {
        use image::ImageFormat;
        let metadata = big_exif_metadata(100_000, 20_000);
        for (format, ext) in [
            (ImageFormat::Png, "png"),
            (ImageFormat::WebP, "webp"),
            (ImageFormat::Tiff, "tif"),
        ] {
            let image = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
                16,
                16,
                image::Rgb([10, 20, 30]),
            ));
            let mut bytes = Vec::new();
            image
                .write_to(&mut Cursor::new(&mut bytes), format)
                .unwrap();
            embed_export_metadata(&mut bytes, ext, &metadata).unwrap();
            let decoded = image::load_from_memory(&bytes).expect(ext);
            assert_eq!(decoded.to_rgb8().get_pixel(3, 3).0, [10, 20, 30], "{ext}");
            let read = jpeg_exif_tags_in(&bytes);
            assert!(
                read.get_field(exif::Tag::MakerNote, exif::In::PRIMARY)
                    .is_some(),
                "{ext}"
            );
        }
    }

    fn jpeg_exif_tags_in(bytes: &[u8]) -> exif::Exif {
        exif::Reader::new()
            .read_from_container(&mut Cursor::new(bytes))
            .expect("EXIF reads back")
    }
}
